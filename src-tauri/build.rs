fn main() {
    // GNU ld 在 cdylib 没有任何显式导出时会自动导出全部全局符号，符号数超过
    // 65535 就以 "export ordinal too large" 失败。桌面端只通过 rlib 链接 exe，
    // 不需要这些自动导出；显式关闭即可保留原有的 staticlib/cdylib 配置。
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,--exclude-all-symbols");
    }
    tauri_build::build()
}
