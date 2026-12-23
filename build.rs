//! 构建脚本：在 Windows 目标上把图标与版本信息嵌入可执行文件。
//!
//! 其它平台（macOS / Linux）此处不做任何事——macOS 使用 `.icns`、Linux 使用
//! `.desktop` + PNG，均由各自的打包脚本处理。资源编译失败不会中断构建，
//! 只会打印一条告警（缺少 rc.exe 等工具时仍可产出可运行的程序）。

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("FileDescription", "ClipMate — clipboard history manager");
        res.set("ProductName", "ClipMate");
        res.set("OriginalFilename", "clipmate.exe");
        res.set("LegalCopyright", "MIT License");
        if !version.is_empty() {
            res.set("FileVersion", &version);
            res.set("ProductVersion", &version);
        }
        if let Err(err) = res.compile() {
            println!("cargo:warning=嵌入 Windows 图标/版本信息失败（可忽略）: {err}");
        }
    }
}
