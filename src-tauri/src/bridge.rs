use base64::Engine as _;
use futures_util::StreamExt;
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::anime_workflow::PresetRequest;
use crate::progress::ProgressUpdate;
use crate::security::{
    clean_error_text, detect_image_mime, is_task_id, is_worker_id, join_api_url,
    validate_review_key, validate_token, MAX_UPLOAD_BYTES,
};

/// 桌面端在领取任务时声明的能力；服务端据此决定是否下发 `generation`。
pub const CAPABILITY_ANIME_PRESETS_V1: &str = "anime_presets_v1";
/// 声明本机拥有按 task 保存历史资产的能力；旧服务端会忽略未知能力。
pub const CAPABILITY_ASSET_HISTORY_V1: &str = "asset_history_v1";
/// 声明本机接受 `generation.width/height`；未声明的旧版本不会收到带尺寸的任务。
pub const CAPABILITY_SIZES_V1: &str = "sizes_v1";

/// 单个提示词字段（正向或负面）与结构化任务总文本的字节上限，和旧协议一致。
const MAX_CLAIM_TEXT_BYTES: usize = 8000;
const MAX_REQUESTER_ID_BYTES: usize = 128;
const MAX_REQUESTER_NAME_BYTES: usize = 128;

/// claim 中可选的发起人信息。旧服务端不发送时保持 `None`，不影响领取任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requester {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

fn sanitize_requester(requester: Option<Requester>) -> Option<Requester> {
    let requester = requester?;
    let id = requester.id.trim();
    if id.is_empty()
        || id.len() > MAX_REQUESTER_ID_BYTES
        || id.chars().any(char::is_control)
    {
        // 可选展示信息不合法时丢弃，而不是让整个任务领取失败。
        return None;
    }
    let name = requester
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.len() <= MAX_REQUESTER_NAME_BYTES
                && !name.chars().any(char::is_control)
        })
        .map(str::to_string);
    Some(Requester {
        id: id.to_string(),
        name,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("连接桥接服务失败：{0}")]
    Network(String),
    #[error("桥接服务鉴权失败（HTTP {status}），请检查 Bearer Token")]
    Auth { status: u16 },
    #[error("审核密钥无效或已变更（HTTP {status}），请检查独立审核密钥")]
    ReviewAuth { status: u16 },
    #[error("桥接服务 HTTP {status}：{code} {message}")]
    Http {
        status: u16,
        code: String,
        message: String,
    },
    #[error("桥接协议错误：{0}")]
    Protocol(String),
    #[error("任务已取消")]
    Cancelled,
}

impl BridgeError {
    pub fn retryable(&self) -> bool {
        match self {
            BridgeError::Network(_)
            | BridgeError::Auth { .. }
            | BridgeError::ReviewAuth { .. } => true,
            BridgeError::Http { status, .. } => {
                *status == 408 || *status == 425 || *status == 429 || *status >= 500
            }
            BridgeError::Protocol(_) | BridgeError::Cancelled => false,
        }
    }

    pub fn is_auth(&self) -> bool {
        matches!(
            self,
            BridgeError::Auth { .. } | BridgeError::ReviewAuth { .. }
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Claim {
    pub task_id: String,
    pub lease_id: String,
    pub prompt: String,
    pub task_expires_in: f64,
    pub lease_expires_in: f64,
    /// 服务端下发的 Anime 预设参数；缺省时继续使用本地配置/导入工作流。
    #[serde(default)]
    pub generation: Option<PresetRequest>,
    /// 可选的任务发起人；旧服务端完全不发送该字段也能正常领取。
    #[serde(default)]
    pub requester: Option<Requester>,
}

#[derive(Debug, Clone)]
pub enum HeartbeatStatus {
    Renewed {
        lease_expires_in: f64,
        task_expires_in: f64,
    },
    Invalid(String),
}

#[derive(Debug, Clone)]
pub struct UploadOutcome {
    pub duplicate: bool,
    pub bytes: u64,
}

#[derive(Clone)]
pub struct BridgeClient {
    http: Client,
    base_url: String,
    token: String,
    worker_id: String,
}

fn network_error(error: reqwest::Error, secret: &str) -> BridgeError {
    BridgeError::Network(clean_error_text(&error.to_string(), secret, 300))
}

fn validate_text_field(label: &str, text: &str, allow_empty: bool) -> Result<(), BridgeError> {
    if text.contains('\0') {
        return Err(BridgeError::Protocol(format!(
            "claim 返回的{label}包含空字符"
        )));
    }
    if !allow_empty && text.trim().is_empty() {
        return Err(BridgeError::Protocol(format!(
            "claim 返回的{label}不能为空"
        )));
    }
    if text.len() > MAX_CLAIM_TEXT_BYTES {
        return Err(BridgeError::Protocol(format!(
            "claim 返回的{label}超过 {MAX_CLAIM_TEXT_BYTES} 字节"
        )));
    }
    Ok(())
}

fn validate_claim(mut claim: Claim, secret: &str) -> Result<Claim, BridgeError> {
    // 发起人是可选展示字段：缺省或格式不可靠时一律置 None，绝不猜测身份，
    // 也不能因为这一步让旧格式任务领取失败。
    claim.requester = sanitize_requester(claim.requester.take());

    if !is_task_id(&claim.task_id) {
        return Err(BridgeError::Protocol("claim 返回的 task_id 不合法".to_string()));
    }
    if claim.lease_id.is_empty()
        || claim.lease_id.len() > 512
        || claim.lease_id.chars().any(char::is_control)
    {
        return Err(BridgeError::Protocol("claim 返回的 lease_id 不合法".to_string()));
    }

    if let Some(generation) = claim.generation.as_ref() {
        // 结构化任务允许空正向，但必须至少有一段非空文本；负面词单独限长，
        // 且正负合计不超过旧协议的单任务文本上限。
        validate_text_field("提示词", &claim.prompt, true)?;
        validate_text_field("负面提示词", &generation.negative, true)?;
        if claim.prompt.trim().is_empty() && generation.negative.trim().is_empty() {
            return Err(BridgeError::Protocol(
                "claim 返回的结构化任务正向与负面提示词都为空".to_string(),
            ));
        }
        if claim.prompt.len().saturating_add(generation.negative.len())
            > MAX_CLAIM_TEXT_BYTES
        {
            return Err(BridgeError::Protocol(format!(
                "claim 返回的结构化任务正负提示词合计超过 {MAX_CLAIM_TEXT_BYTES} 字节"
            )));
        }
        // 尺寸也在这里先挡住明显非法的值；具体的建图校验在 anime_workflow 里，
        // 那里会给出「哪条边不合法」的明确原因。
        if let Err(reason) = generation.base_size() {
            return Err(BridgeError::Protocol(format!("claim 返回的尺寸不合法：{reason}")));
        }
    } else {
        validate_text_field("提示词", &claim.prompt, false)?;
    }

    if !claim.task_expires_in.is_finite()
        || !claim.lease_expires_in.is_finite()
        || claim.task_expires_in <= 0.0
        || claim.lease_expires_in <= 0.0
    {
        return Err(BridgeError::Protocol("claim 返回的过期时间不合法".to_string()));
    }
    let _ = secret;
    Ok(claim)
}

fn parse_claim(value: Value) -> Result<Claim, BridgeError> {
    serde_json::from_value(value)
        .map_err(|error| BridgeError::Protocol(format!("claim 响应解析失败：{error}")))
}

/// 领取请求声明能力；旧服务端会忽略这个字段，新服务端据此下发 `generation`。
fn claim_body(worker_id: &str, wait_seconds: u64) -> Value {
    json!({
        "worker_id": worker_id,
        "wait_seconds": wait_seconds,
        "capabilities": [
            CAPABILITY_ANIME_PRESETS_V1,
            CAPABILITY_ASSET_HISTORY_V1,
            CAPABILITY_SIZES_V1,
            "prompt_options_v1",
        ],
    })
}

/// 心跳体保持向后兼容：progress 只在有真实、合法的采样事件时出现。
fn heartbeat_body(
    worker_id: &str,
    task_id: Option<&str>,
    lease_id: Option<&str>,
    progress: Option<&ProgressUpdate>,
) -> Value {
    let mut body = json!({ "worker_id": worker_id });
    if let Some(task_id) = task_id {
        body["task_id"] = json!(task_id);
    }
    if let Some(lease_id) = lease_id {
        body["lease_id"] = json!(lease_id);
    }
    if let Some(progress) = progress {
        if progress.is_valid() {
            body["progress"] = json!(progress);
        }
    }
    body
}

impl BridgeClient {
    pub fn new(
        http: Client,
        base_url: &str,
        token: &str,
        worker_id: &str,
    ) -> Result<Self, String> {
        validate_token(token)?;
        if !is_worker_id(worker_id) {
            return Err("内部 worker_id 不合法。".to_string());
        }
        Ok(Self {
            http,
            base_url: base_url.to_string(),
            token: token.to_string(),
            worker_id: worker_id.to_string(),
        })
    }

    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }

    fn url(&self, relative: &str) -> Result<Url, BridgeError> {
        join_api_url(&self.base_url, relative).map_err(BridgeError::Protocol)
    }

    fn clean(&self, text: &str, limit: usize) -> String {
        clean_error_text(text, &self.token, limit)
    }

    async fn error_from_response(&self, response: Response) -> BridgeError {
        let status = response.status().as_u16();
        if status == 401 || status == 403 {
            return BridgeError::Auth { status };
        }
        let text = response.text().await.unwrap_or_default();
        let parsed = serde_json::from_str::<Value>(&text).ok();
        let code = parsed
            .as_ref()
            .and_then(|value| value.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("http_error");
        let message = parsed
            .as_ref()
            .and_then(|value| value.get("detail"))
            .and_then(Value::as_str)
            .or_else(|| {
                parsed
                    .as_ref()
                    .and_then(|value| value.get("error"))
                    .and_then(Value::as_str)
            })
            .map(str::to_string)
            .unwrap_or_else(|| self.clean(&text, 300));
        BridgeError::Http {
            status,
            code: self.clean(code, 80),
            message: self.clean(&message, 300),
        }
    }

    async fn ensure_success(&self, response: Response) -> Result<Response, BridgeError> {
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(self.error_from_response(response).await)
        }
    }

    /// 不需要令牌的健康检查，先验证 TLS、前缀路径与反向代理。
    pub async fn health(&self) -> Result<(), BridgeError> {
        let url = self.url("v1/health")?;
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|error| network_error(error, &self.token))?;
        let response = self.ensure_success(response).await?;
        let value: Value = response
            .json()
            .await
            .map_err(|error| BridgeError::Protocol(format!("/v1/health 响应解析失败：{error}")))?;
        if value.get("ok").and_then(Value::as_bool) != Some(true)
            || value.get("service").and_then(Value::as_str) != Some("comfy-bridge")
        {
            return Err(BridgeError::Protocol(
                "/v1/health 返回的目标不是 comfy-bridge 服务".to_string(),
            ));
        }
        if let Some(protocol) = value.get("protocol").and_then(Value::as_u64) {
            if protocol != 1 {
                return Err(BridgeError::Protocol(format!(
                    "不支持的桥接协议版本：{protocol}"
                )));
            }
        }
        Ok(())
    }

    async fn heartbeat_value(&self, body: Value) -> Result<Value, BridgeError> {
        let url = self.url("v1/worker/heartbeat")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(|error| network_error(error, &self.token))?;
        let response = self.ensure_success(response).await?;
        response
            .json()
            .await
            .map_err(|error| BridgeError::Protocol(format!("heartbeat 响应解析失败：{error}")))
    }

    /// 用一次无任务心跳验证令牌，避免启动后才在 claim 阶段发现 401。
    pub async fn verify_auth(&self) -> Result<(), BridgeError> {
        let value = self
            .heartbeat_value(heartbeat_body(&self.worker_id, None, None, None))
            .await?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(BridgeError::Protocol(
                "认证心跳响应不是 ok=true".to_string(),
            ));
        }
        Ok(())
    }

    pub async fn claim(&self, wait_seconds: u64) -> Result<Option<Claim>, BridgeError> {
        let url = self.url("v1/worker/claim")?;
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.token)
            .json(&claim_body(&self.worker_id, wait_seconds))
            .send()
            .await
            .map_err(|error| network_error(error, &self.token))?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let response = self.ensure_success(response).await?;
        let value: Value = response
            .json()
            .await
            .map_err(|error| BridgeError::Protocol(format!("claim 响应解析失败：{error}")))?;
        let claim = parse_claim(value)?;
        Ok(Some(validate_claim(claim, &self.token)?))
    }

    pub async fn heartbeat(
        &self,
        task_id: &str,
        lease_id: &str,
        progress: Option<&ProgressUpdate>,
    ) -> Result<HeartbeatStatus, BridgeError> {
        if !is_task_id(task_id) {
            return Err(BridgeError::Protocol("心跳 task_id 不合法".to_string()));
        }
        let value = self
            .heartbeat_value(heartbeat_body(
                &self.worker_id,
                Some(task_id),
                Some(lease_id),
                progress,
            ))
            .await?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(BridgeError::Protocol(
                "heartbeat 包装响应不是 ok=true".to_string(),
            ));
        }
        let heartbeat = value
            .get("heartbeat")
            .and_then(Value::as_object)
            .ok_or_else(|| BridgeError::Protocol("heartbeat 缺少结果对象".to_string()))?;
        if heartbeat.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(HeartbeatStatus::Renewed {
                lease_expires_in: heartbeat
                    .get("lease_expires_in")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                task_expires_in: heartbeat
                    .get("task_expires_in")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            });
        }
        let reason = heartbeat
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        Ok(HeartbeatStatus::Invalid(self.clean(reason, 120)))
    }

    pub async fn upload_result(
        &self,
        task_id: &str,
        lease_id: &str,
        mime: &str,
        seed: u32,
        preset: Option<&PresetRequest>,
        bytes: Vec<u8>,
    ) -> Result<UploadOutcome, BridgeError> {
        if !is_task_id(task_id) {
            return Err(BridgeError::Protocol("上传 task_id 不合法".to_string()));
        }
        if !matches!(mime, "image/png" | "image/jpeg") {
            return Err(BridgeError::Protocol("只允许上传 PNG/JPEG".to_string()));
        }
        let url = self.url(&format!("v1/tasks/{task_id}/result"))?;
        let mut request = self
            .http
            .post(url)
            .bearer_auth(&self.token)
            .header("X-Lease-Id", lease_id)
            .header("X-Generation-Seed", seed.to_string())
            .header("X-Worker-Id", &self.worker_id)
            .header(reqwest::header::CONTENT_TYPE, mime);
        if let Some(g) = preset {
            let (positive, negative) = g.system_tags();
            request = request.header("X-Preset-Positive", positive)
                .header("X-Preset-Negative", negative);
        }
        let response = request
            .body(bytes)
            .send()
            .await
            .map_err(|error| network_error(error, &self.token))?;
        let response = self.ensure_success(response).await?;
        let value: Value = response
            .json()
            .await
            .map_err(|error| BridgeError::Protocol(format!("结果上传响应解析失败：{error}")))?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(BridgeError::Protocol("结果上传响应不是 ok=true".to_string()));
        }
        Ok(UploadOutcome {
            duplicate: value
                .get("duplicate")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            bytes: value.get("bytes").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    pub async fn fail_task(
        &self,
        task_id: &str,
        lease_id: &str,
        error: &str,
    ) -> Result<(), BridgeError> {
        if !is_task_id(task_id) {
            return Err(BridgeError::Protocol("失败 task_id 不合法".to_string()));
        }
        let url = self.url(&format!("v1/tasks/{task_id}/fail"))?;
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.token)
            .json(&json!({
                "worker_id": self.worker_id,
                "lease_id": lease_id,
                "error": self.clean(error, 500),
            }))
            .send()
            .await
            .map_err(|error| network_error(error, &self.token))?;
        self.ensure_success(response).await?;
        Ok(())
    }
}

/// 桌面审核列表项：审核所需元数据 + 生成人/会话展示信息，不含提示词、
/// 原始消息或文件路径。昵称/群名最多 64 字符、各类 ID 最多 128 字符。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingReview {
    pub task_id: String,
    pub wait_seconds: f64,
    pub image_available: bool,
    pub platform: String,
    pub requester_id: String,
    pub requester_name: String,
    pub chat_type: String,
    pub group_id: String,
    pub group_name: String,
}

/// 桌面审核图片：使用 data URL，避免公网链接与本地绝对路径进入前端。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewImage {
    pub image_data_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDecision {
    pub task_id: String,
    pub changed: bool,
    pub review_state: String,
    pub message: String,
}

const MAX_REVIEW_JSON_BYTES: usize = 1024 * 1024;
const MAX_REVIEW_ITEMS: usize = 500;
const MAX_REVIEW_MESSAGE_CHARS: usize = 300;
const MAX_REVIEW_NAME_CHARS: usize = 64;
const MAX_REVIEW_ID_CHARS: usize = 128;

/// 审核展示字段：单行化 + 截断，避免平台昵称/群名把前端撑爆或带控制字符。
fn clean_review_field(value: Option<&Value>, limit: usize) -> String {
    let text = value.and_then(Value::as_str).unwrap_or_default();
    let mut cleaned = String::with_capacity(text.len().min(limit));
    let mut last_space = false;
    for ch in text.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if ch.is_whitespace() {
            if last_space {
                continue;
            }
            last_space = true;
            cleaned.push(' ');
            continue;
        }
        last_space = false;
        cleaned.push(ch);
        if cleaned.chars().count() >= limit {
            break;
        }
    }
    cleaned.trim().chars().take(limit).collect()
}

fn parse_pending_reviews(value: Value) -> Result<Vec<PendingReview>, BridgeError> {
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(BridgeError::Protocol(
            "待审列表响应不是 ok=true".to_string(),
        ));
    }
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| BridgeError::Protocol("待审列表缺少 items".to_string()))?;
    let mut result = Vec::with_capacity(items.len().min(MAX_REVIEW_ITEMS));
    for item in items.iter().take(MAX_REVIEW_ITEMS) {
        let task_id = item
            .get("task_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !is_task_id(task_id) {
            return Err(BridgeError::Protocol(
                "待审列表包含非法 task_id".to_string(),
            ));
        }
        let wait_seconds = item
            .get("wait_seconds")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .unwrap_or(0.0);
        result.push(PendingReview {
            task_id: task_id.to_string(),
            wait_seconds,
            image_available: item
                .get("image_available")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            requester_id: clean_review_field(item.get("requester_id"), MAX_REVIEW_ID_CHARS),
            requester_name: clean_review_field(
                item.get("requester_name"),
                MAX_REVIEW_NAME_CHARS,
            ),
            platform: clean_review_field(item.get("platform"), 32),
            chat_type: clean_review_field(item.get("chat_type"), 16),
            group_id: clean_review_field(item.get("group_id"), MAX_REVIEW_ID_CHARS),
            group_name: clean_review_field(item.get("group_name"), MAX_REVIEW_NAME_CHARS),
        });
    }
    Ok(result)
}

fn parse_review_decision(
    value: Value,
    secret: &str,
) -> Result<ReviewDecision, BridgeError> {
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(BridgeError::Protocol(
            "审核决定响应不是 ok=true".to_string(),
        ));
    }
    let task_id = value
        .get("task_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !is_task_id(task_id) {
        return Err(BridgeError::Protocol(
            "审核决定响应 task_id 不合法".to_string(),
        ));
    }
    let review_state = value
        .get("review_state")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !matches!(review_state, "pending" | "approved" | "rejected") {
        return Err(BridgeError::Protocol(
            "审核决定响应 review_state 不合法".to_string(),
        ));
    }
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .map(|text| clean_error_text(text, secret, MAX_REVIEW_MESSAGE_CHARS))
        .unwrap_or_default();
    Ok(ReviewDecision {
        task_id: task_id.to_string(),
        changed: value
            .get("changed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        review_state: review_state.to_string(),
        message,
    })
}

/// 桌面审核客户端：复用工作器的 HTTPS/CA/base URL，只用独立审核密钥。
#[derive(Clone)]
pub struct ReviewClient {
    http: Client,
    base_url: String,
    key: String,
}

impl ReviewClient {
    pub fn new(http: Client, base_url: &str, key: &str) -> Result<Self, String> {
        if key.trim().is_empty() {
            return Err("未配置独立审核密钥。".to_string());
        }
        validate_review_key(key)?;
        Ok(Self {
            http,
            base_url: base_url.to_string(),
            key: key.to_string(),
        })
    }

    fn url(&self, relative: &str) -> Result<Url, BridgeError> {
        join_api_url(&self.base_url, relative).map_err(BridgeError::Protocol)
    }

    fn clean(&self, text: &str, limit: usize) -> String {
        clean_error_text(text, &self.key, limit)
    }

    async fn error_from_response(&self, response: Response) -> BridgeError {
        let status = response.status().as_u16();
        if status == 401 || status == 403 {
            return BridgeError::ReviewAuth { status };
        }
        let text = response.text().await.unwrap_or_default();
        let parsed = serde_json::from_str::<Value>(&text).ok();
        let code = parsed
            .as_ref()
            .and_then(|value| value.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("http_error");
        let message = parsed
            .as_ref()
            .and_then(|value| value.get("detail"))
            .and_then(Value::as_str)
            .or_else(|| {
                parsed
                    .as_ref()
                    .and_then(|value| value.get("error"))
                    .and_then(Value::as_str)
            })
            .map(str::to_string)
            .unwrap_or_else(|| self.clean(&text, 300));
        BridgeError::Http {
            status,
            code: self.clean(code, 80),
            message: self.clean(&message, 300),
        }
    }

    async fn ensure_success(&self, response: Response) -> Result<Response, BridgeError> {
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(self.error_from_response(response).await)
        }
    }

    async fn read_json(&self, response: Response) -> Result<Value, BridgeError> {
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                BridgeError::Network(self.clean(&error.to_string(), 300))
            })?;
            if bytes.len().saturating_add(chunk.len()) > MAX_REVIEW_JSON_BYTES {
                return Err(BridgeError::Protocol(
                    "审核响应超过大小上限".to_string(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice::<Value>(&bytes)
            .map_err(|error| BridgeError::Protocol(format!("审核响应解析失败：{error}")))
    }

    pub async fn list_pending(&self) -> Result<Vec<PendingReview>, BridgeError> {
        let url = self.url("v1/review/pending")?;
        let response = self
            .http
            .get(url)
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(|error| network_error(error, &self.key))?;
        let response = self.ensure_success(response).await?;
        parse_pending_reviews(self.read_json(response).await?)
    }

    pub async fn pending_image(&self, task_id: &str) -> Result<ReviewImage, BridgeError> {
        if !is_task_id(task_id) {
            return Err(BridgeError::Protocol("审核 task_id 不合法".to_string()));
        }
        let url = self.url(&format!("v1/review/pending/{task_id}/image"))?;
        let response = self
            .http
            .get(url)
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(|error| network_error(error, &self.key))?;
        let response = self.ensure_success(response).await?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_UPLOAD_BYTES as u64)
        {
            return Err(BridgeError::Protocol(
                "审核图片超过大小上限".to_string(),
            ));
        }
        let declared = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or("").trim().to_string())
            .unwrap_or_default();
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                BridgeError::Network(self.clean(&error.to_string(), 300))
            })?;
            if bytes.len().saturating_add(chunk.len()) > MAX_UPLOAD_BYTES {
                return Err(BridgeError::Protocol(
                    "审核图片超过大小上限".to_string(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() {
            return Err(BridgeError::Protocol("审核图片为空".to_string()));
        }
        let mime = detect_image_mime(&bytes).ok_or_else(|| {
            BridgeError::Protocol("审核图片不是 PNG/JPEG".to_string())
        })?;
        if !declared.is_empty() && declared != mime {
            return Err(BridgeError::Protocol(
                "审核图片 Content-Type 与内容不一致".to_string(),
            ));
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(ReviewImage {
            image_data_url: format!("data:{mime};base64,{encoded}"),
        })
    }

    pub async fn decide(
        &self,
        task_id: &str,
        decision: &str,
    ) -> Result<ReviewDecision, BridgeError> {
        if !is_task_id(task_id) {
            return Err(BridgeError::Protocol("审核 task_id 不合法".to_string()));
        }
        let decision = decision.trim().to_ascii_lowercase();
        if !matches!(decision.as_str(), "approve" | "reject") {
            return Err(BridgeError::Protocol(
                "审核决定只支持 approve 或 reject".to_string(),
            ));
        }
        let url = self.url(&format!("v1/review/pending/{task_id}/decision"))?;
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.key)
            .json(&json!({ "decision": decision }))
            .send()
            .await
            .map_err(|error| network_error(error, &self.key))?;
        let response = self.ensure_success(response).await?;
        parse_review_decision(self.read_json(response).await?, &self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_validation_rejects_bad_ids() {
        let claim = Claim {
            task_id: "../bad".to_string(),
            lease_id: "x".to_string(),
            prompt: "hello".to_string(),
            task_expires_in: 100.0,
            lease_expires_in: 90.0,
            generation: None,
            requester: None,
        };
        assert!(validate_claim(claim, "secret").is_err());
    }

    #[test]
    fn claim_validation_accepts_protocol_shape() {
        let claim = Claim {
            task_id: "a".repeat(32),
            lease_id: "lease-value".to_string(),
            prompt: "一只猫".to_string(),
            task_expires_in: 100.0,
            lease_expires_in: 90.0,
            generation: None,
            requester: None,
        };
        assert!(validate_claim(claim, "secret").is_ok());
    }

    #[test]
    fn claim_body_declares_anime_presets_and_asset_history_capabilities() {
        let body = claim_body("desktop-1", 20);
        assert_eq!(body["worker_id"], "desktop-1");
        assert_eq!(body["wait_seconds"], 20);
        assert_eq!(
            body["capabilities"],
            serde_json::json!([
                "anime_presets_v1",
                "asset_history_v1",
                "sizes_v1",
                "prompt_options_v1"
            ])
        );
    }

    #[test]
    fn structured_claim_parses_and_validates_size() {
        let raw = serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "1girl",
            "task_expires_in": 300.0,
            "lease_expires_in": 90.0,
            "generation": {"model": "animagine_v4", "width": 832, "height": 1216}
        });
        let claim: Claim = serde_json::from_value(raw).expect("claim");
        let generation = claim.generation.as_ref().expect("generation");
        assert_eq!(generation.base_size().expect("size"), (832, 1216));
        assert!(validate_claim(claim, "secret").is_ok());

        // 只给一边、非 64 倍数、越界都在 claim 层被挡住。
        for (bad, reason) in [
            (serde_json::json!({"width": 832}), "尺寸不合法"),
            (serde_json::json!({"width": 1000, "height": 1000}), "64 的倍数"),
            (serde_json::json!({"width": 64, "height": 1024}), "128..4096"),
            (serde_json::json!({"width": 8192, "height": 1024}), "128..4096"),
        ] {
            let mut generation = serde_json::json!({"model": "animagine_v4"});
            if let Some(object) = bad.as_object() {
                for (key, value) in object {
                    generation[key] = value.clone();
                }
            }
            let claim: Claim = serde_json::from_value(serde_json::json!({
                "task_id": "a".repeat(32),
                "lease_id": "lease-value",
                "prompt": "1girl",
                "task_expires_in": 300.0,
                "lease_expires_in": 90.0,
                "generation": generation
            }))
            .expect("claim");
            let error = validate_claim(claim, "secret").expect_err("should reject");
            assert!(
                format!("{error:?}").contains(reason),
                "expected {reason} in {error:?}"
            );
        }
    }

    #[test]
    fn structured_claim_allows_negative_only_and_parses_generation() {
        let claim: Claim = serde_json::from_value(serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0,
            "generation": {
                "model": "animagine_v4",
                "profile": "fast_hands",
                "negative": "bad hands, low quality",
                "system_prompt": false
            }
        }))
        .unwrap();
        let generation = claim.generation.as_ref().expect("generation");
        assert_eq!(generation.model.as_str(), "animagine_v4");
        assert_eq!(generation.profile.as_str(), "fast_hands");
        assert!(validate_claim(claim, "secret").is_ok());
    }

    #[test]
    fn legacy_claim_without_requester_is_accepted() {
        let claim: Claim = serde_json::from_value(serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "一只猫",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0
        }))
        .unwrap();
        assert!(claim.requester.is_none());
        assert!(validate_claim(claim, "secret").is_ok());
    }

    #[test]
    fn optional_requester_parses_and_sanitizes_without_failing_claim() {
        let claim: Claim = serde_json::from_value(serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "一只猫",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0,
            "requester": {"id": " qq:10001 ", "name": " 小明 "}
        }))
        .unwrap();
        let claim = validate_claim(claim, "secret").unwrap();
        assert_eq!(
            claim.requester,
            Some(Requester {
                id: "qq:10001".to_string(),
                name: Some("小明".to_string()),
            })
        );

        // name 缺省/null 都允许，保留 id 供 UI 显示“未知”。
        for requester in [
            serde_json::json!({"id": "qq:10001"}),
            serde_json::json!({"id": "qq:10001", "name": null}),
        ] {
            let claim: Claim = serde_json::from_value(serde_json::json!({
                "task_id": "a".repeat(32),
                "lease_id": "lease-value",
                "prompt": "一只猫",
                "task_expires_in": 100.0,
                "lease_expires_in": 90.0,
                "requester": requester
            }))
            .unwrap();
            let claim = validate_claim(claim, "secret").unwrap();
            assert_eq!(
                claim.requester,
                Some(Requester {
                    id: "qq:10001".to_string(),
                    name: None,
                })
            );
        }

        // 不完整对象按“无信息”处理，不能阻断任务。
        let claim: Claim = serde_json::from_value(serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "一只猫",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0,
            "requester": {}
        }))
        .unwrap();
        assert!(validate_claim(claim, "secret").unwrap().requester.is_none());

        // 非法 id 整个丢弃；非法 name 只丢 name，不能猜测或阻断任务。
        let claim: Claim = serde_json::from_value(serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "一只猫",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0,
            "requester": {"id": "bad\nid", "name": "小明"}
        }))
        .unwrap();
        assert!(validate_claim(claim, "secret").unwrap().requester.is_none());

        let claim: Claim = serde_json::from_value(serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "一只猫",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0,
            "requester": {"id": "qq:1", "name": "x".repeat(200)}
        }))
        .unwrap();
        let claim = validate_claim(claim, "secret").unwrap();
        assert_eq!(
            claim.requester,
            Some(Requester {
                id: "qq:1".to_string(),
                name: None,
            })
        );
    }

    #[test]
    fn structured_claim_rejects_empty_texts_and_oversized_negative() {
        let base = serde_json::json!({
            "task_id": "a".repeat(32),
            "lease_id": "lease-value",
            "prompt": "",
            "task_expires_in": 100.0,
            "lease_expires_in": 90.0,
            "generation": {"negative": ""}
        });
        let claim: Claim = serde_json::from_value(base.clone()).unwrap();
        assert!(validate_claim(claim, "secret").is_err());

        let mut oversized = base;
        oversized["generation"]["negative"] = serde_json::json!("x".repeat(8001));
        let claim: Claim = serde_json::from_value(oversized).unwrap();
        assert!(validate_claim(claim, "secret").is_err());
    }

    #[test]
    fn review_client_rejects_missing_or_short_key() {
        let http = Client::new();
        assert!(ReviewClient::new(
            http.clone(),
            "https://example.com/comfy-bridge",
            ""
        )
        .is_err());
        assert!(ReviewClient::new(
            http.clone(),
            "https://example.com/comfy-bridge",
            "short"
        )
        .is_err());
        assert!(ReviewClient::new(
            http,
            "https://example.com/comfy-bridge",
            &"r".repeat(32)
        )
        .is_ok());
    }

    #[test]
    fn review_api_paths_are_exact_and_preserve_base_prefix() {
        let base = "https://example.com/comfy-bridge";
        assert_eq!(
            join_api_url(base, "v1/review/pending").unwrap().as_str(),
            "https://example.com/comfy-bridge/v1/review/pending"
        );
        let task = "a".repeat(32);
        assert_eq!(
            join_api_url(base, &format!("v1/review/pending/{task}/image"))
                .unwrap()
                .as_str(),
            format!("https://example.com/comfy-bridge/v1/review/pending/{task}/image")
        );
        assert_eq!(
            join_api_url(base, &format!("v1/review/pending/{task}/decision"))
                .unwrap()
                .as_str(),
            format!("https://example.com/comfy-bridge/v1/review/pending/{task}/decision")
        );
    }

    #[test]
    fn pending_list_parsing_rejects_bad_ids_and_keeps_minimal_fields() {
        let task = "b".repeat(32);
        let parsed = parse_pending_reviews(serde_json::json!({
            "ok": true,
            "items": [
                {
                    "task_id": task,
                    "wait_seconds": 12.5,
                    "image_available": true,
                    "requester_id": "10001",
                    "requester_name": "小明",
                    "chat_type": "group",
                    "group_id": "778899",
                    "group_name": "测试群"
                }
            ]
        }))
        .unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].task_id, task);
        assert!((parsed[0].wait_seconds - 12.5).abs() < f64::EPSILON);
        assert!(parsed[0].image_available);
        assert_eq!(parsed[0].requester_id, "10001");
        assert_eq!(parsed[0].requester_name, "小明");
        assert_eq!(parsed[0].chat_type, "group");
        assert_eq!(parsed[0].group_id, "778899");
        assert_eq!(parsed[0].group_name, "测试群");

        assert!(parse_pending_reviews(serde_json::json!({
            "ok": true,
            "items": [{"task_id": "../bad"}]
        }))
        .is_err());
    }

    #[test]
    fn pending_list_missing_context_fields_defaults_to_empty() {
        let task = "e".repeat(32);
        let parsed = parse_pending_reviews(serde_json::json!({
            "ok": true,
            "items": [{"task_id": task, "wait_seconds": 1.0, "image_available": false}]
        }))
        .unwrap();
        assert_eq!(parsed[0].requester_id, "");
        assert_eq!(parsed[0].requester_name, "");
        assert_eq!(parsed[0].chat_type, "");
        assert_eq!(parsed[0].group_id, "");
        assert_eq!(parsed[0].group_name, "");
    }

    #[test]
    fn review_fields_are_single_line_and_bounded() {
        let task = "f".repeat(32);
        let long_name = format!("{}{}", "名\n".repeat(80), "x".repeat(200));
        let parsed = parse_pending_reviews(serde_json::json!({
            "ok": true,
            "items": [{
                "task_id": task,
                "requester_name": long_name,
                "group_id": "9".repeat(400),
                "group_name": "群\r\n名"
            }]
        }))
        .unwrap();
        assert!(parsed[0].requester_name.chars().count() <= 64);
        assert!(!parsed[0].requester_name.contains('\n'));
        assert!(parsed[0].group_id.chars().count() <= 128);
        assert_eq!(parsed[0].group_name, "群 名");
    }

    #[test]
    fn decision_parsing_redacts_secret_and_validates_state() {
        let task = "c".repeat(32);
        let key = "review-secret-value-0123456789";
        let parsed = parse_review_decision(
            serde_json::json!({
                "ok": true,
                "task_id": task,
                "changed": true,
                "review_state": "approved",
                "message": format!("已通过，key={key}")
            }),
            key,
        )
        .unwrap();
        assert!(parsed.changed);
        assert_eq!(parsed.review_state, "approved");
        assert!(!parsed.message.contains(key));
        assert!(parsed.message.contains("[redacted]"));

        assert!(parse_review_decision(
            serde_json::json!({
                "ok": true,
                "task_id": task,
                "review_state": "unknown"
            }),
            key,
        )
        .is_err());
    }

    #[test]
    fn heartbeat_progress_is_optional_and_serialized_when_present() {
        let without = heartbeat_body("worker-1", None, None, None);
        assert!(without.get("progress").is_none());

        let progress = ProgressUpdate {
            value: 11,
            max: 24,
            node: "3".to_string(),
        };
        let with = heartbeat_body(
            "worker-1",
            Some(&"a".repeat(32)),
            Some("lease"),
            Some(&progress),
        );
        assert_eq!(with["progress"]["value"], 11);
        assert_eq!(with["progress"]["max"], 24);
        assert_eq!(with["progress"]["node"], "3");

        let invalid = ProgressUpdate {
            value: 25,
            max: 24,
            node: "3".to_string(),
        };
        let dropped = heartbeat_body("worker-1", None, None, Some(&invalid));
        assert!(dropped.get("progress").is_none());
    }
}
