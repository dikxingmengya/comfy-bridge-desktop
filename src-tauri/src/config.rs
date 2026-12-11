use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::security;

pub const CONFIG_FILE_NAME: &str = "config.json";
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub schema_version: u32,
    pub bridge: BridgeConfig,
    pub comfy: ComfyConfig,
    pub generation: GenerationConfig,
    /// 前端显式清除已保存审核密钥时使用；不写入最终配置文件。
    #[serde(default)]
    pub clear_desktop_review_key: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            bridge: BridgeConfig::default(),
            comfy: ComfyConfig::default(),
            generation: GenerationConfig::default(),
            clear_desktop_review_key: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BridgeConfig {
    pub base_url: String,
    pub bearer_token: String,
    /// 独立桌面审核密钥；旧配置缺省为空，桌面审核 API 保持禁用。
    pub desktop_review_key: String,
    pub ca_cert_path: String,
    pub auto_connect: bool,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            base_url: "https://bot.example.com/comfy-bridge".to_string(),
            bearer_token: String::new(),
            desktop_review_key: String::new(),
            ca_cert_path: String::new(),
            auto_connect: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ComfyConfig {
    pub base_url: String,
    pub launch_script: String,
    pub auto_start: bool,
    pub startup_timeout_seconds: u64,
    pub generation_timeout_seconds: u64,
    pub model: String,
}

impl Default for ComfyConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8188".to_string(),
            launch_script: r"D:\Software\ComfyUI\启动ComfyUI.bat".to_string(),
            auto_start: true,
            startup_timeout_seconds: 180,
            generation_timeout_seconds: 240,
            model: "RealVisXL_V4.0.safetensors".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GenerationConfig {
    pub positive_node_id: String,
    pub workflow_json: String,
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub cfg: f64,
    pub sampler_name: String,
    pub scheduler: String,
    pub random_seed: bool,
    pub seed: u32,
}

impl Default for GenerationConfig {
    fn default() -> Self {
        Self {
            positive_node_id: "4".to_string(),
            workflow_json: String::new(),
            negative_prompt: "lowres, bad anatomy, bad hands, text, error, missing fingers, extra digit, fewer digits, cropped, worst quality, low quality, normal quality, jpeg artifacts, signature, watermark, username, blurry, deformed, disfigured, mutated, extra limbs, ugly".to_string(),
            width: 1024,
            height: 1024,
            steps: 24,
            cfg: 4.5,
            sampler_name: "dpmpp_2m".to_string(),
            scheduler: "karras".to_string(),
            random_seed: true,
            seed: 0,
        }
    }
}

impl Config {
    /// 清理用户输入中的边界空白；不修改令牌内部内容。
    pub fn normalized(mut self) -> Self {
        self.bridge.base_url = self.bridge.base_url.trim().trim_end_matches('/').to_string();
        self.bridge.ca_cert_path = self.bridge.ca_cert_path.trim().to_string();
        self.bridge.bearer_token = self.bridge.bearer_token.trim().to_string();
        self.bridge.desktop_review_key =
            self.bridge.desktop_review_key.trim().to_string();
        self.comfy.base_url = self.comfy.base_url.trim().trim_end_matches('/').to_string();
        self.comfy.launch_script = self.comfy.launch_script.trim().to_string();
        self.comfy.model = self.comfy.model.trim().to_string();
        self.generation.positive_node_id = self.generation.positive_node_id.trim().to_string();
        self.generation.sampler_name = self.generation.sampler_name.trim().to_string();
        self.generation.scheduler = self.generation.scheduler.trim().to_string();
        self.schema_version = SCHEMA_VERSION;
        self
    }

    /// 保存前可执行的静态校验；不依赖目标文件或网络是否存在。
    pub fn validate(&self) -> Result<(), String> {
        security::validate_bridge_base_url(&self.bridge.base_url)?;
        if !self.bridge.bearer_token.is_empty() {
            security::validate_token(&self.bridge.bearer_token)?;
        }
        if !self.bridge.desktop_review_key.is_empty() {
            security::validate_review_key(&self.bridge.desktop_review_key)?;
            if self.bridge.desktop_review_key == self.bridge.bearer_token {
                return Err("桌面审核密钥不能与 Bearer Token 相同。".to_string());
            }
        }
        security::validate_comfy_base_url(&self.comfy.base_url)?;
        if self.comfy.model.is_empty() || self.comfy.model.len() > 200 {
            return Err("模型文件名不能为空且不能超过 200 字符。".to_string());
        }
        if self.comfy.model.chars().any(char::is_control) {
            return Err("模型文件名包含控制字符。".to_string());
        }
        if !(30..=600).contains(&self.comfy.startup_timeout_seconds) {
            return Err("ComfyUI 启动等待上限必须在 30..600 秒之间。".to_string());
        }
        if !(30..=280).contains(&self.comfy.generation_timeout_seconds) {
            return Err("单任务生成上限必须在 30..280 秒之间（服务端任务超时 300 秒）。".to_string());
        }
        if !(256..=4096).contains(&self.generation.width)
            || !(256..=4096).contains(&self.generation.height)
        {
            return Err("生成宽高必须在 256..4096 之间。".to_string());
        }
        if !(1..=150).contains(&self.generation.steps) {
            return Err("步数必须在 1..150 之间。".to_string());
        }
        if !(0.0..=30.0).contains(&self.generation.cfg) {
            return Err("CFG 必须在 0..30 之间。".to_string());
        }
        if self.generation.sampler_name.is_empty() || self.generation.scheduler.is_empty() {
            return Err("采样器和调度器不能为空。".to_string());
        }
        if self.generation.positive_node_id.is_empty()
            || self.generation.positive_node_id.len() > 64
            || self.generation.positive_node_id.chars().any(char::is_control)
        {
            return Err("正向节点 ID 不合法。".to_string());
        }
        if self.generation.workflow_json.trim().is_empty() {
            if self.generation.positive_node_id != "4" {
                return Err(
                    "内置工作流的正向节点固定为 4；请恢复默认或导入 API JSON。".to_string(),
                );
            }
        } else {
            crate::workflow::validate_imported_workflow(
                &self.generation.workflow_json,
                &self.generation.positive_node_id,
            )?;
        }
        if !self.bridge.ca_cert_path.is_empty()
            && self.bridge.ca_cert_path.len() > 32_767
        {
            return Err("CA 证书路径过长。".to_string());
        }
        if self.bridge.auto_connect && self.bridge.bearer_token.is_empty() {
            // 允许保存未填令牌的配置，但会自动连接失败；状态区会给出明确错误。
        }
        Ok(())
    }

    /// 启动工作器前的校验，额外要求令牌、CA 文件和启动脚本。
    pub fn validate_for_start(&self) -> Result<(), String> {
        self.validate()?;
        security::validate_token(&self.bridge.bearer_token)?;
        if !self.bridge.ca_cert_path.is_empty()
            && !Path::new(&self.bridge.ca_cert_path).is_file()
        {
            return Err(format!(
                "CA 证书文件不存在：{}",
                self.bridge.ca_cert_path
            ));
        }
        // 脚本是否存在只在实际需要启动且没有可复用实例时检查；
        // 这样外部 ComfyUI 已运行时，缺失的脚本不会阻止连接。
        Ok(())
    }

    /// 前端读取时永远不返回已保存令牌，仅返回“是否已设置”。
    pub fn view(&self) -> ConfigView {
        ConfigView {
            schema_version: self.schema_version,
            bridge: BridgeConfigView {
                base_url: self.bridge.base_url.clone(),
                bearer_token: String::new(),
                bearer_token_set: !self.bridge.bearer_token.is_empty(),
                desktop_review_key: String::new(),
                desktop_review_key_set: !self.bridge.desktop_review_key.is_empty(),
                ca_cert_path: self.bridge.ca_cert_path.clone(),
                auto_connect: self.bridge.auto_connect,
            },
            comfy: self.comfy.clone(),
            generation: self.generation.clone(),
        }
    }

    /// 前端留空密钥表示沿用旧值；显式填写则替换。
    ///
    /// 审核密钥与工作器 token 分开合并：只改连接/生成参数时，前端回传空
    /// 审核密钥不会覆盖已保存值。只有显式 clear 才清除。
    pub fn merge_secret(&mut self, existing: &Config) {
        if self.bridge.bearer_token.is_empty() {
            self.bridge.bearer_token = existing.bridge.bearer_token.clone();
        }
        if self.clear_desktop_review_key {
            self.bridge.desktop_review_key.clear();
        } else if self.bridge.desktop_review_key.is_empty() {
            self.bridge.desktop_review_key =
                existing.bridge.desktop_review_key.clone();
        }
        // 这是请求动作，不是持久化字段。
        self.clear_desktop_review_key = false;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigView {
    pub schema_version: u32,
    pub bridge: BridgeConfigView,
    pub comfy: ComfyConfig,
    pub generation: GenerationConfig,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeConfigView {
    pub base_url: String,
    pub bearer_token: String,
    pub bearer_token_set: bool,
    pub desktop_review_key: String,
    pub desktop_review_key_set: bool,
    pub ca_cert_path: String,
    pub auto_connect: bool,
}

pub fn config_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|error| format!("无法确定配置目录：{error}"))?;
    Ok(dir.join(CONFIG_FILE_NAME))
}

/// 返回配置和加载告警；文件不存在时创建默认配置。
pub fn load_or_create(path: &Path) -> (Config, Option<String>) {
    if !path.exists() {
        let config = Config::default();
        let warning = save(path, &config).err().map(|error| {
            format!("默认配置写入失败（{error}），本次仅在内存中使用默认值。")
        });
        return (config, warning);
    }

    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(config) => {
                let config = config.normalized();
                if let Err(error) = config.validate() {
                    return (
                        config,
                        Some(format!("配置校验失败：{error}；请修正后保存。")),
                    );
                }
                (config, None)
            }
            Err(error) => (
                Config::default(),
                Some(format!(
                    "配置文件解析失败：{error}；已使用默认值，原文件未被覆盖。"
                )),
            ),
        },
        Err(error) => (
            Config::default(),
            Some(format!(
                "配置文件读取失败：{error}；已使用默认值，原文件未被修改。"
            )),
        ),
    }
}

pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建配置目录失败：{error}"))?;
    }
    let bytes = serde_json::to_vec_pretty(config)
        .map_err(|error| format!("序列化配置失败：{error}"))?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, &bytes)
        .map_err(|error| format!("写入临时配置失败：{error}"))?;
    if fs::rename(&temporary, path).is_err() {
        // Windows 上极少数情况下目标被占用；退化为直接覆盖。
        let _ = fs::remove_file(path);
        fs::rename(&temporary, path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            format!("保存配置失败：{error}")
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_does_not_expose_token() {
        let mut config = Config::default();
        config.bridge.bearer_token = "a".repeat(32);
        assert!(config.validate().is_ok());
        let view = config.view();
        assert!(view.bridge.bearer_token.is_empty());
        assert!(view.bridge.bearer_token_set);
    }

    #[test]
    fn empty_token_keeps_existing_secret() {
        let mut existing = Config::default();
        existing.bridge.bearer_token = "x".repeat(32);
        let mut incoming = Config::default();
        incoming.bridge.bearer_token = String::new();
        incoming.merge_secret(&existing);
        assert_eq!(incoming.bridge.bearer_token, existing.bridge.bearer_token);
    }

    #[test]
    fn rejects_remote_http_bridge() {
        let mut config = Config::default();
        config.bridge.base_url = "http://example.com/comfy-bridge".to_string();
        assert!(config.validate().is_err());
    }

    #[test]
    fn legacy_config_without_review_key_still_loads() {
        let legacy = r#"{
            "schemaVersion": 1,
            "bridge": {
                "baseUrl": "https://example.com/comfy-bridge",
                "bearerToken": "0123456789abcdef0123456789abcdef",
                "caCertPath": "",
                "autoConnect": true
            },
            "comfy": {},
            "generation": {}
        }"#;
        let config: Config = serde_json::from_str(legacy).expect("legacy config");
        assert!(config.bridge.desktop_review_key.is_empty());
        assert!(!config.view().bridge.desktop_review_key_set);
        assert!(config.view().bridge.desktop_review_key.is_empty());
        assert!(config.validate().is_ok());
    }

    #[test]
    fn review_key_is_redacted_and_preserved_unless_cleared() {
        let mut existing = Config::default();
        existing.bridge.bearer_token = "b".repeat(32);
        existing.bridge.desktop_review_key = "review-secret-value-0123456789".to_string();

        let view = existing.view();
        assert!(view.bridge.desktop_review_key.is_empty());
        assert!(view.bridge.desktop_review_key_set);

        // 只改其它设置时，空审核密钥沿用旧值。
        let mut incoming = Config::default();
        incoming.merge_secret(&existing);
        assert_eq!(
            incoming.bridge.desktop_review_key,
            existing.bridge.desktop_review_key
        );

        // 显式清除才删除；clear 标记不写入最终配置。
        let mut clearing = Config::default();
        clearing.clear_desktop_review_key = true;
        clearing.merge_secret(&existing);
        assert!(clearing.bridge.desktop_review_key.is_empty());
        assert!(!clearing.clear_desktop_review_key);

        // 显式填写新密钥则替换。
        let mut replacing = Config::default();
        replacing.bridge.desktop_review_key = "new-review-key-0123456789".to_string();
        replacing.merge_secret(&existing);
        assert_eq!(
            replacing.bridge.desktop_review_key,
            "new-review-key-0123456789"
        );
    }

    #[test]
    fn review_key_must_differ_from_worker_token() {
        let mut config = Config::default();
        config.bridge.bearer_token = "same-value-0123456789abcdef".to_string();
        config.bridge.desktop_review_key = config.bridge.bearer_token.clone();
        assert!(config.validate().is_err());

        config.bridge.desktop_review_key = "different-review-key-0123456789".to_string();
        assert!(config.validate().is_ok());
    }
}
