//! 粘贴行为：把选中内容写回系统剪贴板，并（在 macOS 上）合成 Cmd+V
//! 投递到此前的前台应用。
//!
//! 合成按键需要“辅助功能（Accessibility）”权限，未授权时系统会静默丢弃
//! 事件，因此这里不做硬失败，仅返回错误供 UI 记录。

use anyhow::Result;

/// macOS 虚拟键码 `kVK_ANSI_V`。
#[cfg(target_os = "macos")]
const KEY_V: u16 = 0x09;

/// 模拟 `Cmd+V`。非 macOS 平台为空操作（后续可接 Windows/Linux 实现）。
pub fn simulate_paste() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::send_cmd_v()?;
    }
    Ok(())
}

/// 当前前台应用的名称（**必须在主线程调用**）。
///
/// UI 线程用它更新捕获线程的缓存，避免捕获线程跨线程访问 AppKit。
pub fn frontmost_name() -> Option<String> {
    remember_frontmost().map(|app| app.name().to_string())
}

/// 捕获当前前台应用，供粘贴前恢复焦点使用。
///
/// 返回不透明句柄；在非 macOS 平台返回 `None`。
pub fn remember_frontmost() -> Option<FrontmostApp> {
    #[cfg(target_os = "macos")]
    {
        macos::frontmost_app()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 把焦点还给此前的前台应用。返回是否成功。
pub fn restore_frontmost(app: &FrontmostApp) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::activate(app)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        false
    }
}

/// 一个此前的前台应用句柄（仅 macOS 有实际内容）。
#[derive(Debug, Clone)]
pub struct FrontmostApp {
    #[cfg(target_os = "macos")]
    pid: i32,
    #[allow(dead_code)]
    name: String,
}

impl FrontmostApp {
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use anyhow::{Result, anyhow};
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    use super::{FrontmostApp, KEY_V};

    /// 合成一次 Cmd+V：按下 → 30ms → 抬起。
    pub fn send_cmd_v() -> Result<()> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| anyhow!("创建 CGEventSource 失败"))?;

        let down = CGEvent::new_keyboard_event(source.clone(), KEY_V, true)
            .map_err(|_| anyhow!("创建 keydown 事件失败"))?;
        down.set_flags(CGEventFlags::CGEventFlagCommand);
        down.post(CGEventTapLocation::HID);
        std::thread::sleep(std::time::Duration::from_millis(30));

        let up = CGEvent::new_keyboard_event(source, KEY_V, false)
            .map_err(|_| anyhow!("创建 keyup 事件失败"))?;
        up.set_flags(CGEventFlags::CGEventFlagCommand);
        up.post(CGEventTapLocation::HID);
        Ok(())
    }

    /// 读取当前前台应用的 pid 与名字。
    pub fn frontmost_app() -> Option<FrontmostApp> {
        use objc2_app_kit::NSWorkspace;
        let workspace = NSWorkspace::sharedWorkspace();
        let app = workspace.frontmostApplication()?;
        let pid = app.processIdentifier();
        let name = app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_default();
        Some(FrontmostApp { pid, name })
    }

    /// 激活指定 pid 的应用（回到复制前的窗口）。
    pub fn activate(app: &FrontmostApp) -> bool {
        use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
        let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(app.pid)
        else {
            return false;
        };
        running.activateWithOptions(NSApplicationActivationOptions::empty())
    }
}

// 注意：`simulate_paste` 会向系统投递真实的按键事件，因此不能在自动化测试
// 中调用；这里只保留不触发系统副作用的编译期检查。
#[cfg(test)]
mod tests {
    #[allow(dead_code)]
    fn assert_send<T: Send>() {}

    #[test]
    fn frontmost_handle_is_send() {
        assert_send::<super::FrontmostApp>();
    }
}
