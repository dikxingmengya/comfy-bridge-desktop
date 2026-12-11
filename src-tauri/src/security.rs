use url::{Host, Url};

pub const MIN_TOKEN_LENGTH: usize = 24;
pub const MAX_TOKEN_LENGTH: usize = 512;
pub const MAX_UPLOAD_BYTES: usize = 15 * 1024 * 1024;

/// 与 AstrBot 插件相同的 token 约束：24..512，无空白/控制字符。
pub fn validate_token(token: &str) -> Result<(), String> {
    if !(MIN_TOKEN_LENGTH..=MAX_TOKEN_LENGTH).contains(&token.len()) {
        return Err(format!(
            "Bearer Token 长度必须在 {MIN_TOKEN_LENGTH}..{MAX_TOKEN_LENGTH} 之间。"
        ));
    }
    if token
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("Bearer Token 不能包含空白或控制字符。".to_string());
    }
    Ok(())
}

/// 独立审核密钥沿用同一长度/字符边界，但错误文案不暴露工作器 token 名称。
pub fn validate_review_key(key: &str) -> Result<(), String> {
    if !(MIN_TOKEN_LENGTH..=MAX_TOKEN_LENGTH).contains(&key.len()) {
        return Err(format!(
            "审核密钥长度必须在 {MIN_TOKEN_LENGTH}..{MAX_TOKEN_LENGTH} 之间。"
        ));
    }
    if key
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("审核密钥不能包含空白或控制字符。".to_string());
    }
    Ok(())
}

fn is_loopback_host(host: Option<Host<&str>>) -> bool {
    match host {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

pub fn is_loopback_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && is_loopback_host(url.host())
}

/// 进度 WebSocket 只允许回环 ws:// 或 wss://，且不接受用户信息。
pub fn is_loopback_ws_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "ws" | "wss")
        && is_loopback_host(url.host())
        && url.username().is_empty()
        && url.password().is_none()
}

fn reject_base_url_extras(url: &Url, label: &str) -> Result<(), String> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{label} 不能包含用户名或密码。"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(format!("{label} 不能包含查询参数或片段。"));
    }
    if url.host().is_none() {
        return Err(format!("{label} 缺少主机名。"));
    }
    Ok(())
}

/// 桥接服务：必须 HTTPS；只有回环地址允许明文 HTTP。
pub fn validate_bridge_base_url(value: &str) -> Result<(), String> {
    let url = Url::parse(value).map_err(|_| "AstrBot 服务 Base URL 不是合法 URL。".to_string())?;
    reject_base_url_extras(&url, "AstrBot 服务 Base URL")?;
    match url.scheme() {
        "https" => Ok(()),
        "http" if is_loopback_host(url.host()) => Ok(()),
        "http" => Err("远端 AstrBot 服务必须使用 HTTPS；明文 HTTP 只允许回环地址。".to_string()),
        _ => Err("AstrBot 服务 Base URL 只支持 https://；本机调试可用 http://回环地址。".to_string()),
    }
}

/// ComfyUI：只允许本机回环，避免把本机工作器变成任意网络代理。
pub fn validate_comfy_base_url(value: &str) -> Result<(), String> {
    let url = Url::parse(value).map_err(|_| "ComfyUI 地址不是合法 URL。".to_string())?;
    reject_base_url_extras(&url, "ComfyUI 地址")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("ComfyUI 地址只支持 http:// 或 https://。".to_string());
    }
    if !is_loopback_host(url.host()) {
        return Err("ComfyUI 地址必须是本机回环地址（127.0.0.1、::1 或 localhost）。".to_string());
    }
    Ok(())
}

/// 在保留 base URL 前缀路径的前提下追加 API 相对路径。
/// 例如 https://host/comfy-bridge + v1/claim => https://host/comfy-bridge/v1/claim。
pub fn join_api_url(base: &str, relative: &str) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|_| "Base URL 不是合法 URL。".to_string())?;
    let base_path = url.path().trim_end_matches('/');
    let relative = relative.trim_start_matches('/');
    let mut path = String::with_capacity(base_path.len() + relative.len() + 2);
    if base_path.is_empty() {
        path.push('/');
    } else {
        path.push_str(base_path);
        path.push('/');
    }
    path.push_str(relative);
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

pub fn detect_image_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if data.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    None
}

pub fn is_task_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn is_worker_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:@-".contains(&byte))
}

/// 出错信息进入状态栏前去掉控制字符并裁剪；同时防御性移除令牌。
pub fn clean_error_text(value: &str, secret: &str, limit: usize) -> String {
    let mut text = value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>();
    if !secret.is_empty() {
        text = text.replace(secret, "[redacted]");
    }
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > limit {
        collapsed.chars().take(limit).collect::<String>() + "…"
    } else {
        collapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_path_is_preserved() {
        let url = join_api_url("https://bot.example.com/comfy-bridge", "v1/claim").unwrap();
        assert_eq!(
            url.as_str(),
            "https://bot.example.com/comfy-bridge/v1/claim"
        );

        let root = join_api_url("https://example.com/", "/v1/health").unwrap();
        assert_eq!(root.as_str(), "https://example.com/v1/health");

        let trailing = join_api_url("https://example.com/comfy-bridge/", "v1/health").unwrap();
        assert_eq!(
            trailing.as_str(),
            "https://example.com/comfy-bridge/v1/health"
        );
    }

    #[test]
    fn bridge_http_is_loopback_only() {
        assert!(validate_bridge_base_url("http://127.0.0.1:8765").is_ok());
        assert!(validate_bridge_base_url("http://localhost:8765/comfy").is_ok());
        assert!(validate_bridge_base_url("http://example.com").is_err());
        assert!(validate_bridge_base_url("https://example.com/comfy").is_ok());
    }

    #[test]
    fn comfy_must_be_loopback() {
        assert!(validate_comfy_base_url("http://127.0.0.1:8188").is_ok());
        assert!(validate_comfy_base_url("http://[::1]:8188").is_ok());
        assert!(validate_comfy_base_url("http://localhost:8188").is_ok());
        assert!(validate_comfy_base_url("http://10.0.0.2:8188").is_err());
        assert!(validate_comfy_base_url("https://example.com").is_err());
    }

    #[test]
    fn progress_websocket_is_loopback_only() {
        assert!(is_loopback_ws_url(
            "ws://127.0.0.1:8188/ws?clientId=abc"
        ));
        assert!(is_loopback_ws_url("wss://[::1]:8188/ws?clientId=abc"));
        assert!(is_loopback_ws_url(
            "ws://localhost:8188/comfy/ws?clientId=abc"
        ));
        assert!(!is_loopback_ws_url("ws://example.com/ws?clientId=abc"));
        assert!(!is_loopback_ws_url("wss://10.0.0.2/ws?clientId=abc"));
        assert!(!is_loopback_ws_url("http://127.0.0.1:8188/ws"));
        assert!(!is_loopback_ws_url(
            "ws://user:pass@127.0.0.1:8188/ws"
        ));
    }

    #[test]
    fn token_validation_matches_protocol() {
        assert!(validate_token("short").is_err());
        assert!(validate_token(&"a".repeat(24)).is_ok());
        assert!(validate_token(&format!("{} {}", "a".repeat(24), "b")).is_err());
    }

    #[test]
    fn review_key_validation_uses_independent_messages() {
        assert!(validate_review_key("short").is_err());
        assert!(validate_review_key(&"r".repeat(32)).is_ok());
        let error = validate_review_key("short").unwrap_err();
        assert!(error.contains("审核密钥"));
        assert!(!error.contains("Bearer"));
    }

    #[test]
    fn image_magic_is_strict() {
        assert_eq!(
            detect_image_mime(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(detect_image_mime(b"\xff\xd8\xffrest"), Some("image/jpeg"));
        assert_eq!(detect_image_mime(b"GIF89a"), None);
    }

    #[test]
    fn errors_are_redacted_and_single_line() {
        let token = "secret-token-value-123456";
        let cleaned = clean_error_text(&format!("bad\n{token}\u{0}tail"), token, 200);
        assert!(!cleaned.contains(token));
        assert!(!cleaned.contains('\n'));
        assert!(cleaned.contains("[redacted]"));
    }
}
