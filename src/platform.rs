//! 少量平台相关辅助。

/// 按设置开启 / 关闭系统开机自启（写入当前用户级自启配置）。
///
/// 失败时静默忽略：自启属于尽力而为的便利功能，不应阻塞设置保存。
pub fn apply_autostart(enabled: bool) {
    #[cfg(target_os = "macos")]
    {
        macos_autostart(enabled);
    }
    #[cfg(target_os = "linux")]
    {
        linux_autostart(enabled);
    }
    #[cfg(target_os = "windows")]
    {
        windows_autostart(enabled);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = enabled;
    }
}

#[cfg(target_os = "macos")]
fn macos_autostart(enabled: bool) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let path = home
        .join("Library")
        .join("LaunchAgents")
        .join("com.clipmate.app.plist");
    if !enabled {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = xml_escape(&exe.to_string_lossy());
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.clipmate.app</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
    );
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, plist);
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "linux")]
fn linux_autostart(enabled: bool) {
    let Some(config_dir) = dirs::config_dir() else {
        return;
    };
    let path = config_dir.join("autostart").join("clipmate.desktop");
    if !enabled {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = exe
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName=ClipMate\nExec=\"{exe}\"\nX-GNOME-Autostart-enabled=true\n"
    );
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, desktop);
}

#[cfg(target_os = "windows")]
fn windows_autostart(enabled: bool) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut cmd = std::process::Command::new("reg");
    cmd.creation_flags(CREATE_NO_WINDOW);
    if enabled {
        let value = format!("\"{}\"", exe.display());
        cmd.args([
            "add",
            key,
            "/v",
            "ClipMate",
            "/t",
            "REG_SZ",
            "/d",
            value.as_str(),
            "/f",
        ]);
    } else {
        cmd.args(["delete", key, "/v", "ClipMate", "/f"]);
    }
    let _ = cmd.status();
}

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
