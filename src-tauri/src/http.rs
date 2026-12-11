use std::fs;
use std::io::Cursor;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Certificate, Client};

use crate::config::BridgeConfig;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);

fn load_trusted_roots(path: &str) -> Result<Vec<Certificate>, String> {
    let bytes = fs::read(path).map_err(|error| format!("读取 CA 证书失败：{error}"))?;
    let mut cursor = Cursor::new(bytes.as_slice());
    let parsed = rustls_pemfile::certs(&mut cursor)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("解析 PEM CA 证书失败：{error}"))?;

    let mut certificates = Vec::new();
    if parsed.is_empty() {
        let certificate = Certificate::from_der(&bytes)
            .map_err(|error| format!("CA 证书既不是 PEM 也不是 DER：{error}"))?;
        certificates.push(certificate);
    } else {
        for der in parsed {
            let certificate = Certificate::from_der(&der)
                .map_err(|error| format!("CA 证书条目无效：{error}"))?;
            certificates.push(certificate);
        }
    }
    Ok(certificates)
}

/// 桥接客户端固定：不跟随重定向、不读取系统代理、保持证书与主机名校验。
pub fn build_bridge_client(config: &BridgeConfig) -> Result<Client, String> {
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(concat!("comfy-bridge-desktop/", env!("CARGO_PKG_VERSION")));

    if !config.ca_cert_path.is_empty() {
        for certificate in load_trusted_roots(&config.ca_cert_path)? {
            builder = builder.add_root_certificate(certificate);
        }
    }

    builder
        .build()
        .map_err(|error| format!("构建 HTTPS 客户端失败：{error}"))
}

/// 本机 ComfyUI 客户端同样禁用代理与重定向，且只访问回环地址。
pub fn build_local_client() -> Result<Client, String> {
    Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("comfy-bridge-desktop/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("构建本机 HTTP 客户端失败：{error}"))
}
