use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tokio::time::{sleep, Instant};
use tokio_util::sync::CancellationToken;

use crate::anime_workflow;
use crate::assets::NewAsset;
use crate::bridge::{BridgeClient, BridgeError, Claim, HeartbeatStatus};
use crate::comfy::{ComfyClient, ComfyError, DecodedImage, ProgressReader};
use crate::config::Config;
use crate::http;
use crate::process::OwnedComfy;
use crate::progress::ProgressUpdate;
use crate::security::clean_error_text;
use crate::state::{now_millis, AppState, RuntimeStatus, WorkerHandle};
use crate::workflow;

const HEARTBEAT_SECONDS: u64 = 10;
const PROGRESS_TICK_SECONDS: u64 = 1;
const PROGRESS_RETRY_SECONDS: u64 = 5;
const CLAIM_WAIT_SECONDS: u64 = 20;
const RECONNECT_MIN_SECONDS: u64 = 2;
const RECONNECT_MAX_SECONDS: u64 = 30;
const COMFY_RETRY_SECONDS: u64 = 5;

struct TaskOutcome {
    comfy_lost: bool,
}

/// 让进度 WebSocket 读取任务随 process_claim 的所有退出路径一起结束。
struct AbortOnDrop(tauri::async_runtime::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn set_phase(app: &AppHandle, phase: &str) {
    app.state::<AppState>()
        .update_status(|status| status.phase = phase.to_string());
}

fn set_error(app: &AppHandle, message: String) {
    let state = app.state::<AppState>();
    state.update_status(|status| {
        status.last_error = message;
    });
}

fn set_comfy_state(app: &AppHandle, state_name: &str, owned: bool) {
    let state = app.state::<AppState>();
    state.update_status(|status| {
        status.comfy_state = state_name.to_string();
        status.comfy_owned = owned;
    });
}

async fn sleep_or_cancel(cancel: &CancellationToken, duration: Duration) -> bool {
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = sleep(duration) => true,
    }
}

pub fn start(app: AppHandle, config: Config) -> Result<RuntimeStatus, String> {
    config.validate_for_start()?;
    let state = app.state::<AppState>();
    if state.worker_active() {
        return Err("工作器已在运行。".to_string());
    }

    let bridge_http = http::build_bridge_client(&config.bridge)?;
    let local_http = http::build_local_client()?;
    let worker_id = format!("desktop-{}", uuid::Uuid::new_v4().simple());

    if let Some(old) = state.take_worker() {
        old.cancel.cancel();
        old.task.abort();
    }
    state.kill_owned_comfy();

    let cancel = CancellationToken::new();
    state.update_status(|status| {
        status.running = true;
        status.phase = "starting_comfy".to_string();
        status.bridge_connected = false;
        status.worker_id = worker_id.clone();
        status.comfy_state = "checking".to_string();
        status.comfy_owned = false;
        status.comfy_base_url = config.comfy.base_url.clone();
        status.current_task_id.clear();
        status.task_model.clear();
        status.task_profile.clear();
        status.progress = None;
        status.completed_tasks = 0;
        status.failed_tasks = 0;
        status.reconnect_attempts = 0;
        status.last_error.clear();
        status.started_at_ms = Some(now_millis());
    });

    let task = tauri::async_runtime::spawn(run_worker(
        app.clone(),
        config,
        bridge_http,
        local_http,
        worker_id,
        cancel.clone(),
    ));
    state.set_worker(WorkerHandle { cancel, task });
    Ok(state.status())
}

async fn run_worker(
    app: AppHandle,
    config: Config,
    bridge_http: reqwest::Client,
    local_http: reqwest::Client,
    worker_id: String,
    cancel: CancellationToken,
) {
    let bridge = match BridgeClient::new(
        bridge_http,
        &config.bridge.base_url,
        &config.bridge.bearer_token,
        &worker_id,
    ) {
        Ok(bridge) => bridge,
        Err(error) => {
            let state = app.state::<AppState>();
            state.update_status(|status| {
                status.running = false;
                status.phase = "error".to_string();
                status.last_error = clean_error_text(&error, "", 500);
            });
            return;
        }
    };
    let comfy = ComfyClient::new(&config.comfy, local_http);
    let token = config.bridge.bearer_token.clone();

    service_loop(&app, &config, &bridge, &comfy, &cancel).await;

    let state = app.state::<AppState>();
    state.kill_owned_comfy();
    state.update_status(|status| {
        status.running = false;
        status.phase = "stopped".to_string();
        status.bridge_connected = false;
        status.current_task_id.clear();
        status.task_model.clear();
        status.task_profile.clear();
        status.progress = None;
        if !status.last_error.is_empty() {
            status.last_error = clean_error_text(&status.last_error, &token, 500);
        }
    });
}

async fn service_loop(
    app: &AppHandle,
    config: &Config,
    bridge: &BridgeClient,
    comfy: &ComfyClient,
    cancel: &CancellationToken,
) {
    let mut comfy_ready = false;
    let mut bridge_connected = false;
    let mut backoff = RECONNECT_MIN_SECONDS;

    loop {
        if cancel.is_cancelled() {
            break;
        }

        if !comfy_ready {
            set_phase(app, "starting_comfy");
            let state = app.state::<AppState>();
            state.update_status(|status| {
                status.bridge_connected = false;
                status.comfy_state = "checking".to_string();
            });
            if let Err(error) = ensure_comfy(app, config, comfy, cancel).await {
                let state = app.state::<AppState>();
                state.update_status(|status| {
                    status.phase = "error".to_string();
                    status.comfy_state = "error".to_string();
                    status.last_error = error;
                });
                if !sleep_or_cancel(cancel, Duration::from_secs(COMFY_RETRY_SECONDS)).await {
                    break;
                }
                continue;
            }
            comfy_ready = true;
            let state = app.state::<AppState>();
            state.update_status(|status| status.last_error.clear());
            backoff = RECONNECT_MIN_SECONDS;
        }

        // 领取任务前快速确认 ComfyUI 仍在线；离线则回到 ensure 流程。
        if !comfy.is_ready().await {
            comfy_ready = false;
            let state = app.state::<AppState>();
            state.update_status(|status| {
                status.comfy_state = "error".to_string();
                status.last_error = "ComfyUI 已离线，准备重启或复用现有实例。".to_string();
            });
            continue;
        }

        if !bridge_connected {
            set_phase(app, "connecting");
            let connect_result = tokio::select! {
                _ = cancel.cancelled() => break,
                result = async {
                    bridge.health().await?;
                    bridge.verify_auth().await
                } => result,
            };
            match connect_result {
                Ok(()) => {
                    bridge_connected = true;
                    backoff = RECONNECT_MIN_SECONDS;
                    let state = app.state::<AppState>();
                    state.update_status(|status| {
                        status.bridge_connected = true;
                        status.phase = "idle".to_string();
                        status.last_error.clear();
                    });
                }
                Err(error) => {
                    if !handle_bridge_error(app, error, &mut backoff, cancel).await {
                        break;
                    }
                    continue;
                }
            }
        }

        let claim = tokio::select! {
            _ = cancel.cancelled() => break,
            result = bridge.claim(CLAIM_WAIT_SECONDS) => result,
        };
        match claim {
            Ok(None) => {
                backoff = RECONNECT_MIN_SECONDS;
                let state = app.state::<AppState>();
                state.update_status(|status| {
                    status.phase = "idle".to_string();
                    status.bridge_connected = true;
                });
            }
            Ok(Some(claim)) => {
                backoff = RECONNECT_MIN_SECONDS;
                let outcome = process_claim(app, config, bridge, comfy, claim, cancel).await;
                comfy_ready = !outcome.comfy_lost;
                if outcome.comfy_lost {
                    let state = app.state::<AppState>();
                    state.update_status(|status| {
                        status.comfy_state = "error".to_string();
                        status.comfy_owned = false;
                    });
                }
                if cancel.is_cancelled() {
                    break;
                }
                let state = app.state::<AppState>();
                state.update_status(|status| {
                    status.current_task_id.clear();
                    status.task_model.clear();
                    status.task_profile.clear();
                    status.progress = None;
                    if status.bridge_connected {
                        status.phase = "idle".to_string();
                    }
                });
            }
            Err(error) => {
                bridge_connected = false;
                if !handle_bridge_error(app, error, &mut backoff, cancel).await {
                    break;
                }
            }
        }
    }
}

async fn handle_bridge_error(
    app: &AppHandle,
    error: BridgeError,
    backoff: &mut u64,
    cancel: &CancellationToken,
) -> bool {
    if matches!(error, BridgeError::Cancelled) {
        return false;
    }
    let message = clean_error_text(&error.to_string(), "", 500);
    let state = app.state::<AppState>();
    state.update_status(|status| {
        status.bridge_connected = false;
        status.phase = "reconnecting".to_string();
        status.last_error = message;
        status.reconnect_attempts = status.reconnect_attempts.saturating_add(1);
    });
    if !sleep_or_cancel(cancel, Duration::from_secs(*backoff)).await {
        return false;
    }
    *backoff = (*backoff * 2).min(RECONNECT_MAX_SECONDS);
    true
}

async fn ensure_comfy(
    app: &AppHandle,
    config: &Config,
    comfy: &ComfyClient,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let owned_live = state.has_live_owned_comfy();

    if comfy.is_ready().await {
        if state.has_live_owned_comfy() {
            set_comfy_state(app, "ready_managed", true);
        } else {
            state.set_owned_comfy(None);
            set_comfy_state(app, "ready_external", false);
        }
        return Ok(());
    }

    if owned_live {
        return wait_for_comfy(app, config, comfy, cancel, true).await;
    }

    state.set_owned_comfy(None);
    if !config.comfy.auto_start {
        return Err(
            "ComfyUI 未在线，且配置中关闭了自动启动；请手动启动或启用自动启动。".to_string(),
        );
    }
    if config.comfy.launch_script.trim().is_empty() {
        return Err("ComfyUI 未在线，且未配置启动脚本。".to_string());
    }

    set_phase(app, "starting_comfy");
    set_comfy_state(app, "starting", false);
    let process = OwnedComfy::launch(&config.comfy.launch_script)?;
    state.set_owned_comfy(Some(process));
    set_comfy_state(app, "starting", true);
    wait_for_comfy(app, config, comfy, cancel, true).await
}

async fn wait_for_comfy(
    app: &AppHandle,
    config: &Config,
    comfy: &ComfyClient,
    cancel: &CancellationToken,
    managed: bool,
) -> Result<(), String> {
    let timeout = Duration::from_secs(config.comfy.startup_timeout_seconds);
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_cancelled() {
            let state = app.state::<AppState>();
            state.kill_owned_comfy();
            return Err("启动过程已取消。".to_string());
        }
        if comfy.is_ready().await {
            set_comfy_state(
                app,
                if managed { "ready_managed" } else { "ready_external" },
                managed,
            );
            return Ok(());
        }
        let state = app.state::<AppState>();
        if managed && !state.has_live_owned_comfy() {
            state.set_owned_comfy(None);
            return Err(
                "ComfyUI 启动脚本已退出，但在配置的回环地址上仍未检测到服务。".to_string(),
            );
        }
        if Instant::now() >= deadline {
            if managed {
                state.kill_owned_comfy();
            }
            return Err(format!(
                "等待 ComfyUI 就绪超时（{} 秒）。",
                config.comfy.startup_timeout_seconds
            ));
        }
        if !sleep_or_cancel(cancel, Duration::from_secs(1)).await {
            if managed {
                state.kill_owned_comfy();
            }
            return Err("启动过程已取消。".to_string());
        }
    }
}

fn task_timeout(config: &Config, claim: &Claim) -> f64 {
    let remaining_task = (claim.task_expires_in - 3.0).max(1.0);
    (config.comfy.generation_timeout_seconds as f64).min(remaining_task)
}

async fn process_claim(
    app: &AppHandle,
    config: &Config,
    bridge: &BridgeClient,
    comfy: &ComfyClient,
    claim: Claim,
    cancel: &CancellationToken,
) -> TaskOutcome {
    let state = app.state::<AppState>();
    state.update_status(|status| {
        status.phase = "generating".to_string();
        status.current_task_id = claim.task_id.clone();
        status.task_model.clear();
        status.task_profile.clear();
        match claim.generation.as_ref() {
            Some(generation) => {
                status.task_model = generation.model.as_str().to_string();
                status.task_profile = generation.profile.as_str().to_string();
            }
            None => {
                status.task_model = config.comfy.model.clone();
                status.task_profile = "local".to_string();
            }
        }
        status.progress = None;
        status.bridge_connected = true;
        status.last_error.clear();
    });

    let timeout_seconds = task_timeout(config, &claim);
    if timeout_seconds < 5.0 {
        let message = "任务剩余时间不足，未开始生成。";
        fail_task(app, bridge, &claim, message).await;
        mark_failed(app, message);
        return TaskOutcome { comfy_lost: false };
    }

    let seed = if let Some(seed) = claim.generation.as_ref().and_then(|g| g.seed) {
        seed
    } else if config.generation.random_seed {
        rand::random::<u32>()
    } else {
        config.generation.seed
    };
    let built_workflow = match claim.generation.as_ref() {
        Some(generation) => {
            anime_workflow::build_preset(generation, &claim.prompt, u64::from(seed))
        }
        None => workflow::build_workflow(
            &config.generation,
            &config.comfy.model,
            &claim.prompt,
            seed,
        ),
    };
    let workflow = match built_workflow {
        Ok(workflow) => workflow,
        Err(error) => {
            fail_task(app, bridge, &claim, &error).await;
            mark_failed(app, &error);
            return TaskOutcome { comfy_lost: false };
        }
    };

    // 与 ComfyUI 的约定：先连 /ws?clientId=...，再用同一个 clientId POST /prompt。
    // 进度连接失败只是没有实时百分比，不能阻止任务提交或 /history 回退。
    let client_id = uuid::Uuid::new_v4().to_string();
    let progress_socket = comfy.open_progress_socket(&client_id).await;

    let prompt_id = match comfy.queue_prompt(&workflow, &client_id).await {
        Ok(prompt_id) => prompt_id,
        Err(error) => {
            let lost = matches!(error, ComfyError::Network(_));
            let message = format!("提交 ComfyUI 工作流失败：{error}");
            fail_task(app, bridge, &claim, &message).await;
            mark_failed(app, &message);
            return TaskOutcome { comfy_lost: lost };
        }
    };

    let latest_progress: Arc<Mutex<Option<ProgressUpdate>>> = Arc::new(Mutex::new(None));
    let _progress_task = progress_socket.map(|reader| {
        AbortOnDrop(tauri::async_runtime::spawn(progress_loop(
            app.clone(),
            reader,
            prompt_id.clone(),
            claim.task_id.clone(),
            latest_progress.clone(),
        )))
    });

    let lease_valid = Arc::new(AtomicBool::new(true));
    let heartbeat_stop = CancellationToken::new();
    let heartbeat = tauri::async_runtime::spawn(heartbeat_loop(
        app.clone(),
        bridge.clone(),
        claim.task_id.clone(),
        claim.lease_id.clone(),
        heartbeat_stop.clone(),
        lease_valid.clone(),
        latest_progress.clone(),
    ));

    let image = comfy
        .wait_for_image(
            &prompt_id,
            Duration::from_secs_f64(timeout_seconds),
            cancel,
        )
        .await;

    let (image, comfy_lost) = match image {
        Ok(image) => (image, false),
        Err(error) => {
            heartbeat_stop.cancel();
            let _ = heartbeat.await;
            if !lease_valid.load(Ordering::SeqCst) {
                mark_failed(app, "租约已失效，放弃本次结果。");
                return TaskOutcome { comfy_lost: false };
            }
            let comfy_lost = matches!(&error, ComfyError::Network(_));
            let message = match &error {
                ComfyError::Timeout => {
                    format!("ComfyUI 生成超时（{timeout_seconds:.0} 秒）。")
                }
                ComfyError::Cancelled => "工作器已停止，任务未完成。".to_string(),
                other => format!("ComfyUI 生成失败：{other}"),
            };
            fail_task(app, bridge, &claim, &message).await;
            mark_failed(app, &message);
            return TaskOutcome { comfy_lost };
        }
    };

    // 图片一旦生成成功就先落盘，再检查租约和上传；上传失败、租约失效或网络
    // 中断都不能抹掉这次已完成的生成。持久化失败不改变任务结果，只写入状态。
    let asset_error = persist_completed_asset(app, config, &claim, &workflow, &image).err();
    if let Some(error) = asset_error.as_deref() {
        set_error(app, clean_error_text(&format!("资产保存失败：{error}"), "", 500));
    }

    if !lease_valid.load(Ordering::SeqCst) {
        heartbeat_stop.cancel();
        let _ = heartbeat.await;
        mark_failed(app, "租约已失效，放弃上传结果。");
        return TaskOutcome { comfy_lost: false };
    }

    state.update_status(|status| {
        status.phase = "uploading".to_string();
        status.bridge_connected = true;
    });

    let upload = upload_with_retry(bridge, &claim, &image, seed, cancel).await;
    heartbeat_stop.cancel();
    let _ = heartbeat.await;

    match upload {
        Ok(()) => {
            let asset_warning = asset_error
                .as_deref()
                .map(|error| clean_error_text(&format!("资产保存失败：{error}"), "", 500));
            state.update_status(|status| {
                status.completed_tasks = status.completed_tasks.saturating_add(1);
                match asset_warning {
                    Some(warning) => status.last_error = warning,
                    None => status.last_error.clear(),
                }
            });
            TaskOutcome { comfy_lost }
        }
        Err(error) => {
            let mut message = format!("上传结果失败：{error}");
            if let Some(asset_error) = asset_error.as_deref() {
                message.push_str(&format!("；资产保存失败：{asset_error}"));
            }
            fail_task(app, bridge, &claim, &message).await;
            mark_failed(app, &message);
            TaskOutcome { comfy_lost }
        }
    }
}

/// 把本次实际提交给 ComfyUI 的 workflow 与结果图片一起写入本地资产库。
/// 结构化任务记录协议中的模型/档位；旧自定义工作流记录 checkpoint 文件名与
/// "local" 档位，和运行状态栏的语义保持一致。发起人缺失时保存为 null。
fn persist_completed_asset(
    app: &AppHandle,
    config: &Config,
    claim: &Claim,
    workflow: &serde_json::Value,
    image: &DecodedImage,
) -> Result<(), String> {
    let (model, profile) = match claim.generation.as_ref() {
        Some(generation) => (
            Some(generation.model.as_str().to_string()),
            Some(generation.profile.as_str().to_string()),
        ),
        None => (
            Some(config.comfy.model.clone()),
            Some("local".to_string()),
        ),
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let state = app.state::<AppState>();
    state.asset_store().save(&NewAsset {
        id: &id,
        task_id: Some(&claim.task_id),
        created_at_ms: now_millis(),
        model: model.as_deref(),
        profile: profile.as_deref(),
        requester: claim.requester.as_ref(),
        mime: image.mime,
        image: &image.bytes,
        workflow,
    })?;
    Ok(())
}

async fn upload_with_retry(
    bridge: &BridgeClient,
    claim: &Claim,
    image: &DecodedImage,
    seed: u32,
    cancel: &CancellationToken,
) -> Result<(), BridgeError> {
    let mut last_error = None;
    for attempt in 0..3 {
        if cancel.is_cancelled() {
            return Err(BridgeError::Cancelled);
        }
        match bridge
            .upload_result(
                &claim.task_id,
                &claim.lease_id,
                image.mime,
                seed,
                claim.generation.as_ref(),
                image.bytes.clone(),
            )
            .await
        {
            Ok(_) => return Ok(()),
            Err(error) if error.retryable() && attempt < 2 => {
                last_error = Some(error);
                if !sleep_or_cancel(cancel, Duration::from_secs(2)).await {
                    return Err(BridgeError::Cancelled);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| BridgeError::Protocol("结果上传未完成".to_string())))
}

async fn fail_task(app: &AppHandle, bridge: &BridgeClient, claim: &Claim, message: &str) {
    let _ = app;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        bridge.fail_task(&claim.task_id, &claim.lease_id, message),
    )
    .await;
    if let Ok(Err(error)) = result {
        if !matches!(error, BridgeError::Cancelled) {
            set_error(app, clean_error_text(&error.to_string(), "", 300));
        }
    }
}

fn mark_failed(app: &AppHandle, message: &str) {
    let state = app.state::<AppState>();
    state.update_status(|status| {
        status.failed_tasks = status.failed_tasks.saturating_add(1);
        status.last_error = clean_error_text(message, "", 500);
    });
}

/// 持续读取已匹配当前 prompt 的进度；WS 断开时安静退出，任务继续走 /history。
async fn progress_loop(
    app: AppHandle,
    mut reader: ProgressReader,
    prompt_id: String,
    task_id: String,
    latest: Arc<Mutex<Option<ProgressUpdate>>>,
) {
    while let Some(update) = reader.next_update(&prompt_id).await {
        let state = app.state::<AppState>();
        let visible = update.clone();
        state.update_status(|status| {
            if status.current_task_id == task_id {
                status.progress = Some(visible);
            }
        });
        *latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(update);
    }
}

async fn heartbeat_loop(
    app: AppHandle,
    bridge: BridgeClient,
    task_id: String,
    lease_id: String,
    stop: CancellationToken,
    lease_valid: Arc<AtomicBool>,
    latest_progress: Arc<Mutex<Option<ProgressUpdate>>>,
) {
    let mut ticks = tokio::time::interval(Duration::from_secs(PROGRESS_TICK_SECONDS));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_lease = Instant::now() + Duration::from_secs(HEARTBEAT_SECONDS);
    let mut progress_retry_at = Instant::now();

    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = ticks.tick() => {}
        }

        let now = Instant::now();
        let lease_due = now >= next_lease;
        // 每秒最多一次；只发送最新值，连续事件自然合并。
        let progress = latest_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .filter(|_| now >= progress_retry_at);
        if progress.is_none() && !lease_due {
            continue;
        }

        match bridge
            .heartbeat(&task_id, &lease_id, progress.as_ref())
            .await
        {
            Ok(HeartbeatStatus::Renewed { .. }) => {
                lease_valid.store(true, Ordering::SeqCst);
                if lease_due {
                    next_lease = Instant::now() + Duration::from_secs(HEARTBEAT_SECONDS);
                }
                let state = app.state::<AppState>();
                state.update_status(|status| {
                    status.bridge_connected = true;
                    status.last_error.clear();
                });
            }
            Ok(HeartbeatStatus::Invalid(reason)) => {
                lease_valid.store(false, Ordering::SeqCst);
                let state = app.state::<AppState>();
                state.update_status(|status| {
                    status.last_error =
                        format!("任务租约已失效（{reason}），将停止上传结果。");
                });
                break;
            }
            Err(BridgeError::Cancelled) => break,
            Err(error) => {
                if lease_due {
                    next_lease = Instant::now() + Duration::from_secs(HEARTBEAT_SECONDS);
                }
                // 进度发送失败时短暂退避，避免每一秒都打同一个失败请求；
                // 普通租约仍按 10 秒节奏继续。
                progress_retry_at = Instant::now() + Duration::from_secs(PROGRESS_RETRY_SECONDS);
                let state = app.state::<AppState>();
                state.update_status(|status| {
                    status.bridge_connected = false;
                    status.last_error =
                        clean_error_text(&format!("心跳失败：{error}"), "", 500);
                    status.reconnect_attempts = status.reconnect_attempts.saturating_add(1);
                });
            }
        }
    }
}
