// Windows 下 debug 与 release 都必须使用 GUI 子系统。
// 如果只在 release 设置，debug 包会分配控制台，便携启动/安装后出现终端窗口；
// 之前的 v0.2.0 安装包正是用 debug bundle 构建，导致 PE Subsystem=3。
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    comfy_bridge_desktop_lib::run();
}
