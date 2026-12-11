use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::time::{sleep, Instant};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

use crate::config::ComfyConfig;
use crate::progress::{parse_progress_message, ProgressUpdate};
use crate::security::{
    clean_error_text, detect_image_mime, is_loopback_ws_url, join_api_url, MAX_UPLOAD_BYTES,
};

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub type ProgressSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Debug, thiserror::Error)]
pub enum ComfyError {
    #[error("ComfyUI 网络请求失败：{0}")]
    Network(String),
    #[error("ComfyUI 返回 HTTP {status}：{body}")]
    Http { status: u16, body: String },
    #[error("ComfyUI 协议错误：{0}")]
    Protocol(String),
    #[error("ComfyUI 生成失败：{0}")]
    Generation(String),
    #[error("ComfyUI 生成超时")]
    Timeout,
    #[error("任务已取消")]
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub filename: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ImageRef {
    filename: String,
    #[serde(default)]
    subfolder: String,
    #[serde(rename = "type", default = "default_image_type")]
    kind: String,
}

fn default_image_type() -> String {
    "output".to_string()
}

fn response_body(body: &str) -> String {
    clean_error_text(body, "", 500)
}

fn network_error(error: reqwest::Error) -> ComfyError {
    ComfyError::Network(clean_error_text(&error.to_string(), "", 300))
}

fn ensure_prompt_id(value: &str) -> Result<(), ComfyError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(ComfyError::Protocol("ComfyUI prompt_id 不合法".to_string()));
    }
    Ok(())
}

fn ensure_client_id(value: &str) -> Result<(), ComfyError> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(ComfyError::Protocol("ComfyUI client_id 不合法".to_string()));
    }
    Ok(())
}

/// 构造 ComfyUI `/ws?clientId=...`；只接受回环 http/https 基础地址，
/// 并保留反向代理前缀路径（但本机 ComfyUI 通常没有前缀）。
fn progress_ws_url(base_url: &str, client_id: &str) -> Result<url::Url, ComfyError> {
    ensure_client_id(client_id)?;
    let mut url = url::Url::parse(base_url)
        .map_err(|_| ComfyError::Protocol("ComfyUI 地址不是合法 URL".to_string()))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ComfyError::Protocol(
            "ComfyUI WebSocket 基础地址包含不允许的成分".to_string(),
        ));
    }
    let scheme = match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => {
            return Err(ComfyError::Protocol(
                "ComfyUI WebSocket 只支持 http/https 基础地址".to_string(),
            ));
        }
    };
    let base_path = url.path().trim_end_matches('/');
    let path = format!("{base_path}/ws");
    url.set_scheme(scheme)
        .map_err(|_| ComfyError::Protocol("无法构造 ComfyUI WebSocket 地址".to_string()))?;
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut().append_pair("clientId", client_id);
    if !is_loopback_ws_url(url.as_str()) {
        return Err(ComfyError::Protocol(
            "ComfyUI WebSocket 必须是本机回环地址".to_string(),
        ));
    }
    Ok(url)
}

/// 已建立的 ComfyUI 进度 WebSocket。读取失败只表示没有实时进度，
/// 调用方必须继续通过 /history 获取结果。
pub struct ProgressReader {
    socket: ProgressSocket,
}

impl ProgressReader {
    fn new(socket: ProgressSocket) -> Self {
        Self { socket }
    }

    /// 返回下一条已匹配 `prompt_id` 的 progress；其它类型（包括二进制预览）
    /// 或其它 prompt 的事件会被跳过。连接关闭/协议错误返回 `None`。
    pub async fn next_update(&mut self, prompt_id: &str) -> Option<ProgressUpdate> {
        loop {
            match self.socket.next().await? {
                Ok(Message::Text(text)) => {
                    if let Some(update) = parse_progress_message(&text, prompt_id) {
                        return Some(update);
                    }
                }
                Ok(Message::Binary(_)) => {
                    // ComfyUI 的旧式预览图走二进制帧；进度功能完全忽略。
                }
                Ok(Message::Ping(payload)) => {
                    let _ = self.socket.send(Message::Pong(payload)).await;
                }
                Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => {}
                Ok(Message::Close(_)) => return None,
                Err(_) => return None,
            }
        }
    }
}

fn execution_error(entry: &Value) -> Option<String> {
    let messages = entry.pointer("/status/messages")?.as_array()?;
    for message in messages {
        let pair = message.as_array()?;
        let kind = pair.first()?.as_str()?;
        if kind != "execution_error" && kind != "execution_interrupted" {
            continue;
        }
        let detail = pair.get(1).unwrap_or(&Value::Null);
        let text = detail
            .get("exception_message")
            .and_then(Value::as_str)
            .or_else(|| detail.get("exception_type").and_then(Value::as_str))
            .unwrap_or("ComfyUI 执行出错");
        let node = detail
            .get("node_type")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        return Some(format!("{node}: {text}"));
    }
    None
}

fn find_image(entry: &Value) -> Result<Option<ImageRef>, ComfyError> {
    if let Some(outputs) = entry.get("outputs").and_then(Value::as_object) {
        let mut fallback = None;
        for output in outputs.values() {
            let Some(images) = output.get("images").and_then(Value::as_array) else {
                continue;
            };
            for image in images {
                let Ok(image) = serde_json::from_value::<ImageRef>(image.clone()) else {
                    continue;
                };
                if image.filename.is_empty() {
                    continue;
                }
                let lower = image.filename.to_ascii_lowercase();
                if !(lower.ends_with(".png")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg"))
                {
                    continue;
                }
                if image.kind == "output" {
                    return Ok(Some(image));
                }
                if fallback.is_none() {
                    fallback = Some(image);
                }
            }
        }
        if fallback.is_some() {
            return Ok(fallback);
        }
    }

    if let Some(message) = execution_error(entry) {
        return Err(ComfyError::Generation(clean_error_text(&message, "", 300)));
    }
    let completed = entry
        .pointer("/status/completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if completed {
        return Err(ComfyError::Generation(
            "ComfyUI 报告完成，但结果中没有 PNG/JPEG 图片输出（需要 SaveImage 节点）。".to_string(),
        ));
    }
    Ok(None)
}

pub struct ComfyClient {
    http: Client,
    base_url: String,
}

impl ComfyClient {
    pub fn new(config: &ComfyConfig, http: Client) -> Self {
        Self {
            http,
            base_url: config.base_url.clone(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn api_url(&self, relative: &str) -> Result<url::Url, ComfyError> {
        join_api_url(&self.base_url, relative).map_err(ComfyError::Protocol)
    }

    async fn ensure_success(
        &self,
        response: reqwest::Response,
    ) -> Result<reqwest::Response, ComfyError> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        Err(ComfyError::Http {
            status,
            body: response_body(&body),
        })
    }

    /// 用于启动探测；只调用 ComfyUI 官方 /system_stats。
    pub async fn is_ready(&self) -> bool {
        let Ok(url) = self.api_url("system_stats") else {
            return false;
        };
        match self.http.get(url).send().await {
            Ok(response) => response.status().is_success(),
            Err(_) => false,
        }
    }

    /// 在 POST /prompt 之前连接到 ComfyUI 的 `/ws?clientId=...`。
    ///
    /// 只连回环地址；tungstenite 的客户端握手不跟随 HTTP 重定向，
    /// 也没有代理设置。连接失败或超时返回 `None`，不影响生成流程。
    pub async fn open_progress_socket(&self, client_id: &str) -> Option<ProgressReader> {
        let url = progress_ws_url(&self.base_url, client_id).ok()?;
        if !is_loopback_ws_url(url.as_str()) {
            return None;
        }
        match tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async(url.as_str())).await {
            Ok(Ok((socket, _response))) => Some(ProgressReader::new(socket)),
            _ => None,
        }
    }

    pub async fn queue_prompt(
        &self,
        workflow: &Value,
        client_id: &str,
    ) -> Result<String, ComfyError> {
        ensure_client_id(client_id)?;
        let url = self.api_url("prompt")?;
        let payload = json!({
            "prompt": workflow,
            "client_id": client_id,
        });
        let response = self
            .http
            .post(url)
            .json(&payload)
            .send()
            .await
            .map_err(network_error)?;
        let response = self.ensure_success(response).await?;
        let value: Value = response.json().await.map_err(|error| {
            ComfyError::Protocol(format!("解析 /prompt 响应失败：{error}"))
        })?;

        if let Some(errors) = value.get("node_errors").and_then(Value::as_object) {
            if !errors.is_empty() {
                return Err(ComfyError::Generation(format!(
                    "ComfyUI 节点校验失败：{}",
                    serde_json::to_string(errors)
                        .unwrap_or_else(|_| "未知节点错误".to_string())
                        .chars()
                        .take(300)
                        .collect::<String>()
                )));
            }
        }
        let prompt_id = value
            .get("prompt_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ComfyError::Protocol("响应缺少 prompt_id".to_string()))?
            .to_string();
        ensure_prompt_id(&prompt_id)?;
        Ok(prompt_id)
    }

    async fn history(&self, prompt_id: &str) -> Result<Option<Value>, ComfyError> {
        ensure_prompt_id(prompt_id)?;
        let url = self.api_url(&format!("history/{prompt_id}"))?;
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(network_error)?;
        let response = self.ensure_success(response).await?;
        let value: Value = response
            .json()
            .await
            .map_err(|error| ComfyError::Protocol(format!("解析 /history 响应失败：{error}")))?;
        let Some(object) = value.as_object() else {
            return Err(ComfyError::Protocol("/history 响应不是对象".to_string()));
        };
        if object.is_empty() {
            return Ok(None);
        }
        Ok(object.get(prompt_id).cloned())
    }

    async fn view_image(&self, image: &ImageRef) -> Result<DecodedImage, ComfyError> {
        let url = self.api_url("view")?;
        let response = self
            .http
            .get(url)
            .query(&[
                ("filename", image.filename.as_str()),
                ("subfolder", image.subfolder.as_str()),
                ("type", image.kind.as_str()),
            ])
            .send()
            .await
            .map_err(network_error)?;
        let response = self.ensure_success(response).await?;
        if let Some(length) = response.content_length() {
            if length > MAX_UPLOAD_BYTES as u64 {
                return Err(ComfyError::Generation(format!(
                    "ComfyUI 结果图片过大（{length} 字节，上限 {MAX_UPLOAD_BYTES}）。"
                )));
            }
        }
        let bytes = response
            .bytes()
            .await
            .map_err(network_error)?
            .to_vec();
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(ComfyError::Generation(format!(
                "ComfyUI 结果图片过大（{} 字节，上限 {MAX_UPLOAD_BYTES}）。",
                bytes.len()
            )));
        }
        let mime = detect_image_mime(&bytes).ok_or_else(|| {
            ComfyError::Generation("ComfyUI /view 返回的不是 PNG/JPEG 图片。".to_string())
        })?;
        Ok(DecodedImage {
            bytes,
            mime,
            filename: image.filename.clone(),
        })
    }

    /// 轮询 /history/{id}，完成后通过 /view 取回第一个 PNG/JPEG 输出。
    pub async fn wait_for_image(
        &self,
        prompt_id: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<DecodedImage, ComfyError> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_cancelled() {
                return Err(ComfyError::Cancelled);
            }
            match self.history(prompt_id).await? {
                Some(entry) => {
                    if let Some(image) = find_image(&entry)? {
                        return self.view_image(&image).await;
                    }
                }
                None => {}
            }
            if Instant::now() >= deadline {
                return Err(ComfyError::Timeout);
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(ComfyError::Cancelled),
                _ = sleep(Duration::from_secs(1)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_output_image_and_ignores_preview() {
        let entry = json!({
            "outputs": {
                "9": {
                    "images": [
                        {"filename": "ComfyBridge_00001_.png", "subfolder": "", "type": "output"}
                    ]
                }
            },
            "status": {"completed": true, "status_str": "success", "messages": []}
        });
        let image = find_image(&entry).unwrap().unwrap();
        assert_eq!(image.filename, "ComfyBridge_00001_.png");
        assert_eq!(image.kind, "output");
    }

    #[test]
    fn completed_without_image_is_an_error() {
        let entry = json!({
            "outputs": {},
            "status": {"completed": true, "status_str": "success", "messages": []}
        });
        assert!(find_image(&entry).is_err());
    }

    #[test]
    fn execution_error_is_reported() {
        let entry = json!({
            "outputs": {},
            "status": {
                "completed": false,
                "messages": [["execution_error", {"node_type": "KSampler", "exception_message": "CUDA out of memory"}]]
            }
        });
        let error = find_image(&entry).unwrap_err().to_string();
        assert!(error.contains("CUDA out of memory"));
    }

    #[test]
    fn progress_ws_url_is_loopback_and_preserves_prefix() {
        let root = progress_ws_url("http://127.0.0.1:8188", "client-1").unwrap();
        assert_eq!(
            root.as_str(),
            "ws://127.0.0.1:8188/ws?clientId=client-1"
        );

        let prefixed = progress_ws_url("https://localhost:8188/comfy/", "abc").unwrap();
        assert_eq!(
            prefixed.as_str(),
            "wss://localhost:8188/comfy/ws?clientId=abc"
        );

        assert!(progress_ws_url("http://10.0.0.2:8188", "abc").is_err());
        assert!(progress_ws_url("http://127.0.0.1:8188", "bad client id").is_err());
        assert!(progress_ws_url("ftp://127.0.0.1:8188", "abc").is_err());
    }

    fn test_client(base_url: String) -> ComfyClient {
        ComfyClient::new(
            &ComfyConfig {
                base_url,
                ..ComfyConfig::default()
            },
            Client::new(),
        )
    }

    #[tokio::test]
    async fn unavailable_progress_socket_is_optional() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let client = test_client(format!("http://127.0.0.1:{port}"));
        assert!(client.open_progress_socket("probe-client").await.is_none());
    }

    #[tokio::test]
    async fn progress_socket_does_not_follow_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut request).await;
            let _ = tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                b"HTTP/1.1 302 Found\r\nLocation: ws://127.0.0.1:9/ws\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        });

        let client = test_client(format!("http://127.0.0.1:{}", addr.port()));
        assert!(
            client.open_progress_socket("probe-client").await.is_none(),
            "a redirected WebSocket handshake must be rejected"
        );
        let _ = server.await;
    }

    #[tokio::test]
    async fn progress_reader_ignores_binary_preview_and_other_prompts() {
        use tokio_tungstenite::accept_async;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let prompt_id = "0f0e0d0c0b0a09080706050403020100";
        let expected = prompt_id.to_string();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            SinkExt::send(
                &mut socket,
                Message::Binary(vec![0x89, 0x50, 0x4e, 0x47, 0x00]),
            )
            .await
            .unwrap();
            SinkExt::send(
                &mut socket,
                Message::Text(
                    json!({
                        "type": "progress",
                        "data": {"value": 1, "max": 9, "prompt_id": "ffffffffffffffffffffffffffffffff", "node": "1"}
                    })
                    .to_string(),
                ),
            )
            .await
            .unwrap();
            SinkExt::send(
                &mut socket,
                Message::Text(
                    json!({
                        "type": "progress",
                        "data": {"value": 3, "max": 9, "prompt_id": expected, "node": "4"}
                    })
                    .to_string(),
                ),
            )
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let client = test_client(format!("http://127.0.0.1:{}", addr.port()));
        let mut reader = client
            .open_progress_socket("probe-client")
            .await
            .expect("local websocket should connect");
        let update = reader
            .next_update(prompt_id)
            .await
            .expect("matching progress after ignored frames");
        assert_eq!(
            update,
            ProgressUpdate {
                value: 3,
                max: 9,
                node: "4".to_string(),
            }
        );
        let _ = server.await;
    }
}
