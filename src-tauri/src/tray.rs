use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};

use crate::state::AppState;

/// 随包托盘图标。`include_image!` 在编译期把 PNG 解码成 RGBA 并嵌入 exe，
/// 不依赖运行时的 `image-png` feature，也不依赖 `app.default_window_icon()`
/// 是否被 tauri context 注入；因此托盘一定拿得到图标。
const TRAY_ICON: Image<'static> = tauri::include_image!("icons/32x32.png");

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 托盘菜单的退出与 `RunEvent::ExitRequested` 共用同一清理入口。
/// `shutdown_sync` 自身幂等，重复调用不会二次 abort 工作器或重复杀进程。
pub fn quit(app: &AppHandle) {
    let _ = app.state::<AppState>().shutdown_sync();
    app.exit(0);
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit_item])?;

    TrayIconBuilder::new()
        .menu(&menu)
        .show_menu_on_left_click(true)
        .icon(TRAY_ICON.clone())
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "quit" => quit(app),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_is_embedded_as_32px_rgba() {
        assert_eq!(TRAY_ICON.width(), 32);
        assert_eq!(TRAY_ICON.height(), 32);
        assert_eq!(TRAY_ICON.rgba().len(), 32 * 32 * 4);
        assert!(
            TRAY_ICON.rgba().chunks_exact(4).any(|pixel| pixel[3] != 0),
            "embedded tray icon is fully transparent"
        );
    }
}
