use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::assets::AssetStore;
use crate::config::Config;
use crate::process::OwnedComfy;
use crate::progress::ProgressUpdate;

pub struct WorkerHandle {
    pub cancel: CancellationToken,
    pub task: JoinHandle<()>,
}

pub struct AppState {
    config_path: PathBuf,
    config: RwLock<Config>,
    status: Mutex<RuntimeStatus>,
    worker: Mutex<Option<WorkerHandle>>,
    owned_comfy: Mutex<Option<OwnedComfy>>,
    assets: AssetStore,
    /// 托盘退出与 Tauri 退出事件可能先后触发清理；只让第一次真正执行。
    shutdown_started: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub config_path: String,
    pub running: bool,
    pub phase: String,
    pub bridge_connected: bool,
    pub worker_id: String,
    pub comfy_state: String,
    pub comfy_owned: bool,
    pub comfy_base_url: String,
    pub current_task_id: String,
    /// 当前任务采用的模型/档位：结构化任务为协议枚举值，本地工作流为 checkpoint
    /// 文件名与 "local"；空闲时为空。
    pub task_model: String,
    pub task_profile: String,
    /// 只保存已匹配当前 prompt 的 ComfyUI progress 事件；没有事件时为 None。
    pub progress: Option<ProgressUpdate>,
    pub completed_tasks: u64,
    pub failed_tasks: u64,
    pub reconnect_attempts: u64,
    pub last_error: String,
    pub started_at_ms: Option<u64>,
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        Self {
            config_path: String::new(),
            running: false,
            phase: "stopped".to_string(),
            bridge_connected: false,
            worker_id: String::new(),
            comfy_state: "stopped".to_string(),
            comfy_owned: false,
            comfy_base_url: String::new(),
            current_task_id: String::new(),
            task_model: String::new(),
            task_profile: String::new(),
            progress: None,
            completed_tasks: 0,
            failed_tasks: 0,
            reconnect_attempts: 0,
            last_error: String::new(),
            started_at_ms: None,
        }
    }
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

impl AppState {
    pub fn new(
        config: Config,
        config_path: PathBuf,
        warning: Option<String>,
        asset_root: PathBuf,
    ) -> Self {
        let mut status = RuntimeStatus {
            config_path: config_path.display().to_string(),
            comfy_base_url: config.comfy.base_url.clone(),
            last_error: warning.unwrap_or_default(),
            ..RuntimeStatus::default()
        };
        if !status.last_error.is_empty() {
            status.phase = "error".to_string();
        }
        Self {
            config_path,
            config: RwLock::new(config),
            status: Mutex::new(status),
            worker: Mutex::new(None),
            owned_comfy: Mutex::new(None),
            assets: AssetStore::new(asset_root),
            shutdown_started: AtomicBool::new(false),
        }
    }

    pub fn asset_store(&self) -> &AssetStore {
        &self.assets
    }

    pub fn config(&self) -> Config {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn replace_config(&self, config: Config) {
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
    }

    pub fn status(&self) -> RuntimeStatus {
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn update_status<F>(&self, update: F)
    where
        F: FnOnce(&mut RuntimeStatus),
    {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        update(&mut status);
    }

    pub fn set_worker(&self, handle: WorkerHandle) {
        *self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
    }

    pub fn worker_active(&self) -> bool {
        self.worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(|handle| !handle.task.inner().is_finished())
    }

    pub fn take_worker(&self) -> Option<WorkerHandle> {
        self.worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub fn request_cancel(&self) -> bool {
        if let Some(handle) = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            handle.cancel.cancel();
            true
        } else {
            false
        }
    }

    pub fn set_owned_comfy(&self, process: Option<OwnedComfy>) {
        let replaced = {
            let mut guard = self
                .owned_comfy
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::replace(&mut *guard, process)
        };
        if let Some(mut old) = replaced {
            old.terminate();
        }
    }

    pub fn has_live_owned_comfy(&self) -> bool {
        self.owned_comfy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_mut()
            .is_some_and(|process| !process.has_exited())
    }

    pub fn kill_owned_comfy(&self) {
        let process = self
            .owned_comfy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(mut process) = process {
            process.terminate();
        }
        self.update_status(|status| {
            status.comfy_owned = false;
            if status.comfy_state.starts_with("ready") {
                status.comfy_state = "stopped".to_string();
            }
        });
    }

    /// 托盘退出或 Tauri 退出事件里的同步清理；Job Object 在进程结束时还会兜底。
    ///
    /// 返回本次是否真正执行了清理。托盘菜单先调用一次，`RunEvent::ExitRequested`
    /// 还会再调用一次作为兜底；第二次直接返回，避免重复 abort/杀进程。
    pub fn shutdown_sync(&self) -> bool {
        if self
            .shutdown_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        if let Some(handle) = self.take_worker() {
            handle.cancel.cancel();
            handle.task.abort();
        }
        self.kill_owned_comfy();
        self.update_status(|status| {
            status.running = false;
            status.phase = "stopped".to_string();
            status.bridge_connected = false;
            status.current_task_id.clear();
            status.task_model.clear();
            status.task_profile.clear();
            status.progress = None;
        });
        true
    }

    pub fn config_path(&self) -> &PathBuf {
        &self.config_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state(name: &str) -> AppState {
        let root = std::env::temp_dir().join(format!(
            "comfy-bridge-state-{name}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        AppState::new(Config::default(), root.join("config.json"), None, root)
    }

    #[test]
    fn shutdown_sync_is_idempotent_and_cancels_worker() {
        let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
        let state = test_state("shutdown");
        let cancel = CancellationToken::new();
        let observed = cancel.clone();
        let task = runtime.spawn(async move {
            observed.cancelled().await;
        });
        state.set_worker(WorkerHandle {
            cancel: cancel.clone(),
            task: tauri::async_runtime::JoinHandle::Tokio(task),
        });

        assert!(state.shutdown_sync(), "first shutdown must do the work");
        assert!(
            cancel.is_cancelled(),
            "worker cancellation must be requested"
        );
        assert!(
            !state.shutdown_sync(),
            "second shutdown must be a no-op (tray quit + ExitRequested)"
        );
        assert_eq!(state.status().phase, "stopped");

        runtime.shutdown_timeout(std::time::Duration::from_secs(1));
    }
}
