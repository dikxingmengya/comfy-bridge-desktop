mod anime_workflow;
mod assets;
mod bridge;
mod comfy;
mod commands;
mod config;
mod http;
mod process;
mod progress;
mod security;
mod state;
mod tray;
mod worker;
mod workflow;

use tauri::{Manager, WindowEvent};

use crate::state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main(app);
        }))
        .setup(|app| {
            let path = config::config_path(app.handle()).map_err(std::io::Error::other)?;
            let (loaded, warning) = config::load_or_create(&path);
            let should_auto_start =
                loaded.bridge.auto_connect && !loaded.bridge.bearer_token.is_empty();
            let asset_root = assets::asset_root(app.handle())?;
            let auto_config = loaded.clone();
            app.manage(AppState::new(loaded, path, warning, asset_root));
            tray::setup(app.handle())?;

            if should_auto_start {
                if let Err(error) = worker::start(app.handle().clone(), auto_config) {
                    app.state::<AppState>().update_status(|status| {
                        status.phase = "error".to_string();
                        status.last_error =
                            format!("自动连接未启动：{error}");
                    });
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // 只拦截主窗口的关闭并隐藏到托盘；不要拦其他窗口，也不要
            // 在 RunEvent::ExitRequested 里 prevent_exit，否则托盘“退出”会被挡住。
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::start_worker,
            commands::stop_worker,
            commands::get_status,
            commands::list_assets,
            commands::get_asset,
            commands::list_review_pending,
            commands::get_review_image,
            commands::decide_review,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Comfy Bridge Desktop");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event {
            // 托盘退出已经同步清理过；这里幂等兜底，且绝不 prevent_exit。
            let _ = app_handle.state::<AppState>().shutdown_sync();
        }
    });
}
