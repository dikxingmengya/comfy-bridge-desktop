use tauri::{AppHandle, Manager, State};

use crate::assets::{AssetDetail, AssetPage};
use crate::bridge::{PendingReview, ReviewClient, ReviewDecision, ReviewImage};
use crate::config::{self, Config, ConfigView};
use crate::http;
use crate::state::{AppState, RuntimeStatus};
use crate::worker;

#[tauri::command]
pub fn get_config(state: State<'_, AppState>) -> ConfigView {
    state.config().view()
}

#[tauri::command]
pub fn save_config(
    config: Config,
    state: State<'_, AppState>,
) -> Result<ConfigView, String> {
    let existing = state.config();
    let mut config = config.normalized();
    config.merge_secret(&existing);
    config.validate()?;

    let path = state.config_path().clone();
    config::save(&path, &config)?;
    state.replace_config(config.clone());
    state.update_status(|status| {
        status.config_path = path.display().to_string();
        status.comfy_base_url = config.comfy.base_url.clone();
    });
    Ok(config.view())
}

#[tauri::command]
pub async fn start_worker(app: AppHandle) -> Result<RuntimeStatus, String> {
    let config = app.state::<AppState>().config();
    worker::start(app, config)
}

#[tauri::command]
pub async fn stop_worker(app: AppHandle) -> Result<RuntimeStatus, String> {
    let state = app.state::<AppState>();
    state.request_cancel();
    state.kill_owned_comfy();
    if let Some(handle) = state.take_worker() {
        handle.cancel.cancel();
        handle.task.abort();
    }
    state.update_status(|status| {
        status.running = false;
        status.phase = "stopped".to_string();
        status.bridge_connected = false;
        status.current_task_id.clear();
        status.task_model.clear();
        status.task_profile.clear();
        status.progress = None;
        status.comfy_state = "stopped".to_string();
        status.comfy_owned = false;
    });
    Ok(state.status())
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> RuntimeStatus {
    state.status()
}

/// 固定 UI 契约：`invoke("list_assets", { page, pageSize })`。
/// `page` 为 1-based；列表只返回元数据，不包含图片字节。
///
/// 资产枚举、meta 读取和排序都是同步磁盘 I/O，不能占用窗口消息循环；
/// 克隆出轻量的 AssetStore 后放进 spawn_blocking。
#[tauri::command(rename_all = "camelCase")]
pub async fn list_assets(
    page: u32,
    page_size: u32,
    app: AppHandle,
) -> Result<AssetPage, String> {
    let store = app.state::<AppState>().asset_store().clone();
    tauri::async_runtime::spawn_blocking(move || store.list(page, page_size))
        .await
        .map_err(|error| format!("资产列表任务失败：{error}"))?
}

/// 固定 UI 契约：`invoke("get_asset", { id })`。
/// id 必须是本机资产库中的 32 位小写十六进制 id，不接受路径。
///
/// 读取最大 15 MiB 图片、base64 编码以及最大 8 MiB 工作流都不在消息循环里执行。
#[tauri::command]
pub async fn get_asset(id: String, app: AppHandle) -> Result<AssetDetail, String> {
    let store = app.state::<AppState>().asset_store().clone();
    tauri::async_runtime::spawn_blocking(move || store.get(&id))
        .await
        .map_err(|error| format!("资产读取任务失败：{error}"))?
}

/// 每次按当前配置构造审核客户端；复用同一 HTTPS/CA/base URL，不额外访问
/// 其它服务器路径。密钥只留在 Rust 侧，不会随返回值回传前端。
fn review_client(app: &AppHandle) -> Result<ReviewClient, String> {
    let config = app.state::<AppState>().config();
    let http = http::build_bridge_client(&config.bridge)?;
    ReviewClient::new(
        http,
        &config.bridge.base_url,
        &config.bridge.desktop_review_key,
    )
}

#[tauri::command]
pub async fn list_review_pending(app: AppHandle) -> Result<Vec<PendingReview>, String> {
    let client = review_client(&app)?;
    client.list_pending().await.map_err(|error| error.to_string())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_review_image(
    task_id: String,
    app: AppHandle,
) -> Result<ReviewImage, String> {
    let client = review_client(&app)?;
    client
        .pending_image(&task_id)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn decide_review(
    task_id: String,
    decision: String,
    app: AppHandle,
) -> Result<ReviewDecision, String> {
    let client = review_client(&app)?;
    client
        .decide(&task_id, &decision)
        .await
        .map_err(|error| error.to_string())
}
