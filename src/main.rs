//! ClipMate 二进制入口。

fn main() {
    if let Err(err) = clipmate::app::run() {
        eprintln!("ClipMate 启动失败: {err:#}");
        std::process::exit(1);
    }
}
