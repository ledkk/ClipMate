//! ClipMate 二进制入口。

// Windows Release：作为 GUI 子系统程序运行，避免弹出控制台窗口。
// Debug 构建保留控制台，便于查看日志。
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

fn main() {
    if let Err(err) = clipmate::app::run() {
        eprintln!("ClipMate 启动失败: {err:#}");
        std::process::exit(1);
    }
}
