//! 本地持久化资产库。
//!
//! 每个资产占一个目录：`<root>/<32 位小写十六进制 id>/`。目录里一次性写入
//! `meta.json`、`image.png|jpg` 和 `workflow.json`，最后用一次目录 rename 发布。
//! 因此读者只会看到“不存在”或“完整”的资产，不会看到写了一半的记录。
//!
//! 安全边界：
//! - id 只允许 32 位小写十六进制，路径永远由合法 id 拼出，不接受任意路径；
//! - 读取时再 canonicalize 一次并确认仍在资产根目录内；
//! - 列表只读很小的 meta，不读取图片；只有 `get` 才按 id 读取单张图片；
//! - 工作流和图片都有大小上限，损坏/未知版本的记录在列表中静默跳过。
//!
//! 历史图片范围：本模块只管理 0.2.0 起由本应用生成的资产。旧 ComfyUI 输出
//! 目录没有记录在配置里，且旧 PNG 元数据不含任务发起人；从启动脚本父目录
//! 猜 `output` 并全目录扫描既不可靠也不符合“勿默认扫描大目录”，因此不做
//! 自动导入，也不猜测任务发起人。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bridge::Requester;
use crate::security::{detect_image_mime, MAX_UPLOAD_BYTES};

pub const ASSET_DIR_NAME: &str = "assets-v1";
pub const ASSET_SCHEMA_VERSION: u32 = 1;

/// 资产放在本机 LocalAppData，避免把图片写进漫游配置目录。
pub fn asset_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("无法确定资产目录：{error}"))?;
    Ok(dir.join(ASSET_DIR_NAME))
}

const META_FILE_NAME: &str = "meta.json";
const WORKFLOW_FILE_NAME: &str = "workflow.json";
const TEMP_PREFIX: &str = ".tmp-";
const META_MAX_BYTES: u64 = 64 * 1024;
const WORKFLOW_MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PAGE_SIZE: u32 = 100;
const MAX_MODEL_CHARS: usize = 200;
const MAX_PROFILE_CHARS: usize = 64;
const MAX_REQUESTER_ID_BYTES: usize = 128;
const MAX_REQUESTER_NAME_BYTES: usize = 128;

/// 资产列表里展示的发起人。`name` 缺失时序列化为 null，由 UI 显示“未知”。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRequester {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSummary {
    pub id: String,
    pub created_at: String,
    pub model: Option<String>,
    pub profile: Option<String>,
    pub requester: Option<AssetRequester>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetPage {
    pub items: Vec<AssetSummary>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetDetail {
    pub image_data_url: String,
    pub workflow: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssetMeta {
    schema_version: u32,
    id: String,
    created_at: String,
    created_at_ms: u64,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    requester: Option<AssetRequester>,
    mime: String,
    #[serde(default)]
    has_workflow: bool,
    #[serde(default)]
    image_bytes: u64,
}

/// 一次新资产写入需要的全部数据；图片和实际提交给 ComfyUI 的 workflow 都由
/// 工作器原样传入，这里不做任何内容替换。
pub struct NewAsset<'a> {
    pub id: &'a str,
    pub task_id: Option<&'a str>,
    pub created_at_ms: u64,
    pub model: Option<&'a str>,
    pub profile: Option<&'a str>,
    pub requester: Option<&'a Requester>,
    pub mime: &'a str,
    pub image: &'a [u8],
    pub workflow: &'a Value,
}

#[derive(Debug, Clone)]
pub struct AssetStore {
    root: PathBuf,
}

impl AssetStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// 原子写入一张图片、它的完整工作流和元数据。
    ///
    /// 所有内容先写进同卷的临时目录并 `sync_all`，最后 rename 到最终 id 目录。
    /// 任一步失败都会清理临时目录，最终目录不会出现。
    pub fn save(&self, asset: &NewAsset<'_>) -> Result<AssetSummary, String> {
        validate_asset_id(asset.id)?;
        if asset.image.is_empty() {
            return Err("资产图片不能为空。".to_string());
        }
        if asset.image.len() > MAX_UPLOAD_BYTES {
            return Err(format!(
                "资产图片过大（{} 字节，上限 {MAX_UPLOAD_BYTES}）。",
                asset.image.len()
            ));
        }
        let detected = detect_image_mime(asset.image)
            .ok_or_else(|| "资产图片不是 PNG/JPEG。".to_string())?;
        if detected != asset.mime {
            return Err("资产图片内容与 MIME 类型不一致。".to_string());
        }
        if !asset.workflow.is_object() {
            return Err("资产工作流必须是 JSON 对象。".to_string());
        }
        let model = clean_optional_text(asset.model, MAX_MODEL_CHARS, "模型")?;
        let profile = clean_optional_text(asset.profile, MAX_PROFILE_CHARS, "档位")?;
        let requester = asset.requester.and_then(sanitize_requester);
        let workflow_text = serde_json::to_string(asset.workflow)
            .map_err(|error| format!("序列化资产工作流失败：{error}"))?;
        if workflow_text.len() as u64 > WORKFLOW_MAX_BYTES {
            return Err(format!(
                "资产工作流过大（{} 字节，上限 {WORKFLOW_MAX_BYTES}）。",
                workflow_text.len()
            ));
        }

        let created_at = iso8601_utc(asset.created_at_ms);
        let meta = AssetMeta {
            schema_version: ASSET_SCHEMA_VERSION,
            id: asset.id.to_string(),
            created_at,
            created_at_ms: asset.created_at_ms,
            task_id: asset.task_id.map(str::to_string),
            model: model.clone(),
            profile: profile.clone(),
            requester: requester.clone(),
            mime: detected.to_string(),
            has_workflow: true,
            image_bytes: asset.image.len() as u64,
        };
        let meta_bytes =
            serde_json::to_vec(&meta).map_err(|error| format!("序列化资产元数据失败：{error}"))?;
        if meta_bytes.len() as u64 > META_MAX_BYTES {
            return Err("资产元数据过大。".to_string());
        }

        fs::create_dir_all(&self.root)
            .map_err(|error| format!("创建资产目录失败：{error}"))?;
        let root = fs::canonicalize(&self.root)
            .map_err(|error| format!("解析资产目录失败：{error}"))?;
        let final_dir = root.join(asset.id);
        if final_dir.exists() {
            return Err(format!("资产 id 已存在：{}", asset.id));
        }

        let temp_dir = root.join(format!(
            "{TEMP_PREFIX}{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir(&temp_dir)
            .map_err(|error| format!("创建资产临时目录失败：{error}"))?;

        let image_name = image_file_name(detected);
        let result = (|| -> Result<(), String> {
            write_synced(&temp_dir.join(image_name), asset.image)?;
            write_synced(&temp_dir.join(WORKFLOW_FILE_NAME), workflow_text.as_bytes())?;
            write_synced(&temp_dir.join(META_FILE_NAME), &meta_bytes)?;
            fs::rename(&temp_dir, &final_dir)
                .map_err(|error| format!("发布资产目录失败：{error}"))?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_dir_all(&temp_dir);
        }
        result?;

        Ok(AssetSummary {
            id: meta.id,
            created_at: meta.created_at,
            model,
            profile,
            requester,
        })
    }

    /// 按创建时间倒序分页；只读取 meta，绝不读取图片内容。
    pub fn list(&self, page: u32, page_size: u32) -> Result<AssetPage, String> {
        let page = page.max(1) as usize;
        let page_size = page_size.clamp(1, MAX_PAGE_SIZE) as usize;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(AssetPage {
                    items: Vec::new(),
                    total: 0,
                });
            }
            Err(error) => return Err(format!("读取资产目录失败：{error}")),
        };

        let mut metas = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // 不跟随目录符号链接；临时目录和未知文件自然被 id 校验挡掉。
            if !file_type.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !is_asset_id(&name) {
                continue;
            }
            let Ok(meta) = read_meta(&entry.path(), &name) else {
                continue;
            };
            metas.push(meta);
        }

        metas.sort_by(|left, right| {
            right
                .created_at_ms
                .cmp(&left.created_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        });
        let total = metas.len();
        let start = page.saturating_sub(1).saturating_mul(page_size);
        let items = metas
            .into_iter()
            .skip(start)
            .take(page_size)
            .map(summary_from_meta)
            .collect();
        Ok(AssetPage { items, total })
    }

    /// 按合法 id 读取本机资产；返回单张图片的 data URL 和工作流 JSON 字符串。
    pub fn get(&self, id: &str) -> Result<AssetDetail, String> {
        validate_asset_id(id)?;
        let root = fs::canonicalize(&self.root)
            .map_err(|_| "资产库尚未创建。".to_string())?;
        let dir = fs::canonicalize(root.join(id))
            .map_err(|_| format!("资产不存在：{id}"))?;
        if !dir.starts_with(&root) {
            return Err("资产路径越界。".to_string());
        }

        let meta = read_meta(&dir, id)?;
        let image_path = fs::canonicalize(dir.join(image_file_name(&meta.mime)))
            .map_err(|error| format!("读取资产图片信息失败：{error}"))?;
        if !image_path.starts_with(&dir) {
            return Err("资产图片路径越界。".to_string());
        }
        let image_len = fs::metadata(&image_path)
            .map_err(|error| format!("读取资产图片信息失败：{error}"))?
            .len();
        if image_len > MAX_UPLOAD_BYTES as u64 {
            return Err(format!(
                "资产图片过大（{image_len} 字节，上限 {MAX_UPLOAD_BYTES}）。"
            ));
        }
        if meta.image_bytes != 0 && meta.image_bytes != image_len {
            return Err("资产图片长度与元数据不一致。".to_string());
        }
        let image = fs::read(&image_path)
            .map_err(|error| format!("读取资产图片失败：{error}"))?;
        if image.len() > MAX_UPLOAD_BYTES {
            return Err("资产图片超过内存上限。".to_string());
        }
        let detected = detect_image_mime(&image)
            .ok_or_else(|| "资产图片不是 PNG/JPEG。".to_string())?;
        if detected != meta.mime {
            return Err("资产图片内容与 MIME 类型不一致。".to_string());
        }
        let image_data_url = format!(
            "data:{};base64,{}",
            meta.mime,
            base64_encode(&image)
        );

        let workflow = if meta.has_workflow {
            read_workflow(&dir)?
        } else {
            None
        };

        Ok(AssetDetail {
            image_data_url,
            workflow,
        })
    }
}

fn validate_asset_id(id: &str) -> Result<(), String> {
    if is_asset_id(id) {
        Ok(())
    } else {
        Err("资产 id 不合法。".to_string())
    }
}

/// 资产 id 固定为 32 位小写十六进制（UUID simple 形式），因此不可能包含
/// 路径分隔符、`..`、盘符或控制字符。
pub fn is_asset_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn image_file_name(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "image.jpg",
        _ => "image.png",
    }
}

fn clean_optional_text(
    value: Option<&str>,
    max_chars: usize,
    label: &str,
) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().any(char::is_control) {
        return Err(format!("资产{label}包含控制字符。"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("资产{label}超过 {max_chars} 字符。"));
    }
    Ok(Some(value.to_string()))
}

fn sanitize_requester(requester: &Requester) -> Option<AssetRequester> {
    sanitize_requester_parts(&requester.id, requester.name.as_deref())
}

fn sanitize_asset_requester(requester: &AssetRequester) -> Option<AssetRequester> {
    sanitize_requester_parts(&requester.id, requester.name.as_deref())
}

fn sanitize_requester_parts(id: &str, name: Option<&str>) -> Option<AssetRequester> {
    let id = id.trim();
    if id.is_empty()
        || id.len() > MAX_REQUESTER_ID_BYTES
        || id.chars().any(char::is_control)
    {
        return None;
    }
    let name = name
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.len() <= MAX_REQUESTER_NAME_BYTES
                && !name.chars().any(char::is_control)
        })
        .map(str::to_string);
    Some(AssetRequester {
        id: id.to_string(),
        name,
    })
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("创建资产文件失败：{error}"))?;
    file.write_all(bytes)
        .map_err(|error| format!("写入资产文件失败：{error}"))?;
    file.sync_all()
        .map_err(|error| format!("同步资产文件失败：{error}"))?;
    Ok(())
}

fn read_meta(dir: &Path, expected_id: &str) -> Result<AssetMeta, String> {
    let dir = fs::canonicalize(dir)
        .map_err(|error| format!("解析资产目录失败：{error}"))?;
    let path = fs::canonicalize(dir.join(META_FILE_NAME))
        .map_err(|error| format!("读取资产元数据信息失败：{error}"))?;
    if !path.starts_with(&dir) {
        return Err("资产元数据路径越界。".to_string());
    }
    let metadata = fs::metadata(&path)
        .map_err(|error| format!("读取资产元数据信息失败：{error}"))?;
    if !metadata.is_file() || metadata.len() > META_MAX_BYTES {
        return Err("资产元数据缺失或过大。".to_string());
    }
    let bytes = fs::read(&path)
        .map_err(|error| format!("读取资产元数据失败：{error}"))?;
    let meta: AssetMeta = serde_json::from_slice(&bytes)
        .map_err(|error| format!("解析资产元数据失败：{error}"))?;
    if meta.schema_version != ASSET_SCHEMA_VERSION {
        return Err("不支持的资产元数据版本。".to_string());
    }
    if meta.id != expected_id || !is_asset_id(&meta.id) {
        return Err("资产元数据 id 不一致。".to_string());
    }
    if !matches!(meta.mime.as_str(), "image/png" | "image/jpeg") {
        return Err("资产元数据 MIME 不合法。".to_string());
    }
    if meta.created_at.is_empty()
        || meta.created_at.len() > 40
        || meta.created_at.chars().any(char::is_control)
    {
        return Err("资产创建时间不合法。".to_string());
    }
    Ok(meta)
}

fn read_workflow(dir: &Path) -> Result<Option<String>, String> {
    let path = match fs::canonicalize(dir.join(WORKFLOW_FILE_NAME)) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取资产工作流信息失败：{error}")),
    };
    if !path.starts_with(dir) {
        return Err("资产工作流路径越界。".to_string());
    }
    let metadata = fs::metadata(&path)
        .map_err(|error| format!("读取资产工作流信息失败：{error}"))?;
    if !metadata.is_file() || metadata.len() > WORKFLOW_MAX_BYTES {
        return Err("资产工作流缺失或过大。".to_string());
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("读取资产工作流失败：{error}"))?;
    serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("资产工作流不是合法 JSON：{error}"))?;
    Ok(Some(text))
}

fn summary_from_meta(meta: AssetMeta) -> AssetSummary {
    AssetSummary {
        id: meta.id,
        created_at: meta.created_at,
        model: clean_optional_text(meta.model.as_deref(), MAX_MODEL_CHARS, "模型")
            .ok()
            .flatten(),
        profile: clean_optional_text(meta.profile.as_deref(), MAX_PROFILE_CHARS, "档位")
            .ok()
            .flatten(),
        requester: meta
            .requester
            .as_ref()
            .and_then(sanitize_asset_requester),
    }
}

/// Unix 毫秒 -> `YYYY-MM-DDTHH:MM:SS.sssZ`，固定 UTC，不依赖本地时区。
pub fn iso8601_utc(millis: u64) -> String {
    let seconds = millis / 1000;
    let sub_millis = millis % 1000;
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = day_seconds / 3_600;
    let minute = (day_seconds % 3_600) / 60;
    let second = day_seconds % 60;
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{sub_millis:03}Z"
    )
}

/// Howard Hinnant 的 civil_from_days：把 1970-01-01 起的天数转成年月日。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (mp + if mp < 10 { 3 } else { -9 }) as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        out.push(ALPHABET[(first >> 2) as usize] as char);
        out.push(
            ALPHABET[(((first & 0b11) << 4) | (second.unwrap_or(0) >> 4)) as usize] as char,
        );
        if let Some(second) = second {
            out.push(
                ALPHABET[(((second & 0b1111) << 2) | (third.unwrap_or(0) >> 6)) as usize]
                    as char,
            );
        } else {
            out.push('=');
        }
        if let Some(third) = third {
            out.push(ALPHABET[(third & 0b11_1111) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot-a-real-image";
    const JPEG: &[u8] = b"\xff\xd8\xffnot-a-real-image";

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "comfy-bridge-asset-test-{}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn store(&self) -> AssetStore {
            AssetStore::new(self.path.join("assets-v1"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn id(value: u32) -> String {
        format!("{value:032x}")
    }

    fn workflow() -> Value {
        serde_json::json!({
            "1": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "x.safetensors"}},
            "2": {"class_type": "SaveImage", "inputs": {"filename_prefix": "ComfyBridge", "images": ["1", 0]}}
        })
    }

    fn new_asset<'a>(
        id: &'a str,
        created_at_ms: u64,
        image: &'a [u8],
        workflow: &'a Value,
        requester: Option<&'a Requester>,
    ) -> NewAsset<'a> {
        NewAsset {
            id,
            task_id: Some("task-1"),
            created_at_ms,
            model: Some("animagine_v4"),
            profile: Some("fast_hands"),
            requester,
            mime: "image/png",
            image,
            workflow,
        }
    }

    #[test]
    fn asset_ids_are_strict_lower_hex() {
        assert!(is_asset_id(&id(1)));
        assert!(!is_asset_id("../escape"));
        assert!(!is_asset_id(&"A".repeat(32)));
        assert!(!is_asset_id(&"a".repeat(31)));
        assert!(!is_asset_id(&"a".repeat(33)));
        assert!(!is_asset_id(""));
    }

    #[test]
    fn base64_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0, 255, 1, 2]), "AP8BAg==");
    }

    #[test]
    fn iso_timestamps_are_utc() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601_utc(1_000), "1970-01-01T00:00:01.000Z");
        assert_eq!(iso8601_utc(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso8601_utc(1_767_225_600_000), "2026-01-01T00:00:00.000Z");
        assert_eq!(iso8601_utc(1_767_225_600_123), "2026-01-01T00:00:00.123Z");
    }

    #[test]
    fn save_list_and_get_round_trip() {
        let temp = TempDir::new();
        let store = temp.store();
        let id = id(7);
        let workflow = workflow();
        let requester = Requester {
            id: "qq:10001".to_string(),
            name: Some("小明".to_string()),
        };
        let saved = store
            .save(&new_asset(
                &id,
                1_767_225_600_000,
                PNG,
                &workflow,
                Some(&requester),
            ))
            .unwrap();
        assert_eq!(saved.id, id);
        assert_eq!(saved.model.as_deref(), Some("animagine_v4"));
        assert_eq!(saved.profile.as_deref(), Some("fast_hands"));
        assert_eq!(
            saved.requester.as_ref().and_then(|value| value.name.as_deref()),
            Some("小明")
        );

        let page = store.list(1, 20).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, id);
        assert_eq!(page.items[0].created_at, "2026-01-01T00:00:00.000Z");

        let detail = store.get(&id).unwrap();
        assert!(detail
            .image_data_url
            .starts_with("data:image/png;base64,"));
        assert_eq!(
            detail.workflow.as_deref(),
            Some(serde_json::to_string(&workflow).unwrap().as_str())
        );
    }

    #[test]
    fn list_serializes_fixed_camel_case_contract() {
        let temp = TempDir::new();
        let store = temp.store();
        let id = id(8);
        let workflow = workflow();
        store
            .save(&new_asset(&id, 1_767_225_600_000, PNG, &workflow, None))
            .unwrap();

        let page = store.list(1, 20).unwrap();
        let value = serde_json::to_value(page).unwrap();
        assert_eq!(value["total"], 1);
        assert!(value["items"][0].get("createdAt").is_some());
        assert!(value["items"][0].get("created_at").is_none());
        assert!(value["items"][0]["requester"].is_null());

        let detail = serde_json::to_value(store.get(&id).unwrap()).unwrap();
        assert!(detail.get("imageDataUrl").is_some());
        assert!(detail.get("image_data_url").is_none());
        assert!(detail["workflow"].is_string());
    }

    #[test]
    fn list_is_newest_first_and_paginated() {
        let temp = TempDir::new();
        let store = temp.store();
        let workflow = workflow();
        for (index, created_at) in [(1u32, 100u64), (2, 300), (3, 200)] {
            let asset_id = id(index);
            store
                .save(&new_asset(
                    &asset_id,
                    created_at,
                    PNG,
                    &workflow,
                    None,
                ))
                .unwrap();
        }

        let first = store.list(1, 2).unwrap();
        assert_eq!(first.total, 3);
        let expected = vec![id(2), id(3)];
        assert_eq!(
            first
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            expected.iter().map(String::as_str).collect::<Vec<_>>()
        );

        let second = store.list(2, 2).unwrap();
        assert_eq!(second.total, 3);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].id, id(1));

        let beyond = store.list(99, 2).unwrap();
        assert_eq!(beyond.total, 3);
        assert!(beyond.items.is_empty());

        // 输入控制：0 页按 1 页处理，0/超限 pageSize 收敛到 1..=100。
        assert_eq!(store.list(0, 0).unwrap().items.len(), 1);
        assert_eq!(store.list(1, 10_000).unwrap().total, 3);
    }

    #[test]
    fn invalid_ids_and_arbitrary_paths_are_rejected() {
        let temp = TempDir::new();
        let store = temp.store();
        let uppercase = "A".repeat(32);
        for bad in ["../escape", "..", uppercase.as_str(), "C:\\x", ""] {
            assert!(store.get(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn duplicate_id_does_not_overwrite_and_leaves_no_temp_dir() {
        let temp = TempDir::new();
        let store = temp.store();
        let id = id(9);
        let first = workflow();
        store
            .save(&new_asset(&id, 100, PNG, &first, None))
            .unwrap();

        let second = serde_json::json!({"1": {"class_type": "KSampler", "inputs": {}}});
        assert!(store
            .save(&new_asset(&id, 200, PNG, &second, None))
            .is_err());
        assert_eq!(
            store.get(&id).unwrap().workflow,
            Some(serde_json::to_string(&first).unwrap())
        );

        let leftovers = fs::read_dir(&store.root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(TEMP_PREFIX))
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn list_ignores_partial_and_corrupt_records_and_does_not_read_images() {
        let temp = TempDir::new();
        let store = temp.store();
        let root = &store.root;
        fs::create_dir_all(root.join(format!("{TEMP_PREFIX}partial"))).unwrap();
        fs::create_dir_all(root.join(id(10))).unwrap();
        fs::write(root.join(id(10)).join(META_FILE_NAME), b"{not json").unwrap();

        let workflow = workflow();
        let good = id(11);
        store
            .save(&new_asset(&good, 100, PNG, &workflow, None))
            .unwrap();
        fs::remove_file(root.join(&good).join(image_file_name("image/png"))).unwrap();

        // 列表只依赖 meta，图片被删仍能列出；get 才会发现图片缺失。
        let page = store.list(1, 20).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, good);
        assert!(store.get(&good).is_err());
    }

    #[test]
    fn rejects_mismatched_mime_and_missing_root_lists_empty() {
        let temp = TempDir::new();
        let store = temp.store();
        assert_eq!(store.list(1, 10).unwrap().total, 0);

        let workflow = workflow();
        let asset_id = id(12);
        let mut asset = new_asset(&asset_id, 100, JPEG, &workflow, None);
        asset.mime = "image/png";
        assert!(store.save(&asset).is_err());
        assert_eq!(store.list(1, 10).unwrap().total, 0);
    }

    #[test]
    fn missing_workflow_returns_null_but_image_remains_available() {
        let temp = TempDir::new();
        let store = temp.store();
        let id = id(14);
        let workflow = workflow();
        store
            .save(&new_asset(&id, 100, PNG, &workflow, None))
            .unwrap();

        let dir = store.root.join(&id);
        let meta_path = dir.join(META_FILE_NAME);
        let mut meta: Value =
            serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        meta["hasWorkflow"] = Value::Bool(false);
        fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
        fs::remove_file(dir.join(WORKFLOW_FILE_NAME)).unwrap();

        let detail = store.get(&id).unwrap();
        assert!(detail
            .image_data_url
            .starts_with("data:image/png;base64,"));
        assert!(detail.workflow.is_none());
    }

    #[test]
    fn requester_with_blank_name_serializes_name_null() {
        let temp = TempDir::new();
        let store = temp.store();
        let id = id(13);
        let workflow = workflow();
        let requester = Requester {
            id: " qq:42 ".to_string(),
            name: Some("  ".to_string()),
        };
        store
            .save(&new_asset(
                &id,
                100,
                PNG,
                &workflow,
                Some(&requester),
            ))
            .unwrap();
        let page = store.list(1, 10).unwrap();
        let requester = page.items[0].requester.as_ref().unwrap();
        assert_eq!(requester.id, "qq:42");
        assert!(requester.name.is_none());
        let value = serde_json::to_value(requester).unwrap();
        assert!(value["name"].is_null());
    }
}
