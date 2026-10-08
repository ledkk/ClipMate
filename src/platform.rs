//! 少量平台相关辅助。

/// macOS：把应用设为配件（accessory）策略。
///
/// 效果：不显示 Dock / 程序坞图标，也不出现在 `Cmd+Tab` 应用切换器中，
/// 但仍可通过全局热键、托盘菜单或 `open` 命令唤出窗口（常驻后台）。
pub fn set_background_app() {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }
}

/// macOS：取消隐藏应用（`[NSApp unhide:]`）。
///
/// GPUI 的 `App::hide()` 会调用 `[NSApp hide:]` 隐藏整个应用，但它的
/// `activate()` 只调用 `activateIgnoringOtherApps:`，**不会 `unhide`**，
/// 所以隐藏后仅靠 `activate` 无法把窗口重新显示出来。这里在激活前显式取消隐藏。
///
/// 必须在主线程调用；非主线程时安全地不做任何事。
pub fn unhide_app() {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.unhide(None);
        }
    }
}
