//! 粘贴行为：把选中内容写回系统剪贴板，并合成粘贴按键投递到此前的前台应用
//! （macOS：Cmd+V；Windows：Ctrl+V）。
//!
//! 合成按键需要在 macOS 上拥有“辅助功能（Accessibility）”权限；Windows 上
//! 则受 UIPI 限制，目标窗口权限更高时会被系统丢弃。因此这里不做硬失败，
//! 仅返回错误供 UI 记录。

use anyhow::Result;

/// macOS 虚拟键码 `kVK_ANSI_V`。
#[cfg(target_os = "macos")]
const KEY_V: u16 = 0x09;

/// 模拟粘贴（macOS `Cmd+V` / Windows `Ctrl+V`）。其它平台为空操作。
pub fn simulate_paste() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::send_cmd_v()?;
    }
    #[cfg(target_os = "windows")]
    {
        win::send_ctrl_v()?;
    }
    Ok(())
}

/// 当前前台应用的名称（**必须在主线程调用**）。
///
/// UI 线程用它更新捕获线程的缓存，避免捕获线程跨线程访问平台 API。
pub fn frontmost_name() -> Option<String> {
    remember_frontmost().map(|app| app.name().to_string())
}

/// 捕获当前前台应用，供粘贴前恢复焦点使用。
///
/// 返回不透明句柄；在其它平台返回 `None`。
pub fn remember_frontmost() -> Option<FrontmostApp> {
    #[cfg(target_os = "macos")]
    {
        macos::frontmost_app()
    }
    #[cfg(target_os = "windows")]
    {
        win::frontmost_app()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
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
    #[cfg(target_os = "windows")]
    {
        win::activate(app)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app;
        false
    }
}

/// 一个此前的前台应用句柄。
#[derive(Debug, Clone)]
pub struct FrontmostApp {
    #[cfg(target_os = "macos")]
    pid: i32,
    /// Windows 前台窗口句柄（以 `isize` 保存以保证 `Send`）。
    #[cfg(target_os = "windows")]
    hwnd: isize,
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

#[cfg(target_os = "windows")]
mod win {
    use std::time::Duration;

    use anyhow::{Result, anyhow};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL,
        VK_V,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SW_RESTORE, SetForegroundWindow,
        ShowWindowAsync,
    };
    use windows::core::PWSTR;

    use super::FrontmostApp;

    /// 合成一次 Ctrl+V。
    ///
    /// 分步投递并在修饰键与主键之间留出少量间隔，让目标应用的修饰键状态先就位，
    /// 比“一次性投递四个事件”更稳定，能兼容更多输入框。
    pub fn send_ctrl_v() -> Result<()> {
        press(VK_CONTROL, false)?;
        std::thread::sleep(Duration::from_millis(15));
        let v_down = press(VK_V, false);
        if let Err(err) = v_down {
            // 主键投递失败时必须释放 Ctrl，避免系统残留修饰键处于按下状态。
            let _ = press(VK_CONTROL, true);
            return Err(err);
        }
        let v_up = press(VK_V, true);
        std::thread::sleep(Duration::from_millis(15));
        let ctrl_up = press(VK_CONTROL, true);
        v_up.and(ctrl_up)
    }

    /// 投递单个按键事件。
    fn press(vk: VIRTUAL_KEY, up: bool) -> Result<()> {
        let inputs = [key_input(vk, up)];
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err(anyhow!("发送按键失败（可能被目标窗口的权限级别拦截）"));
        }
        Ok(())
    }

    /// 以扫描码构造按键事件。
    ///
    /// 相比只填虚拟键，使用扫描码（`KEYEVENTF_SCANCODE`）更接近真实键盘输入，
    /// 能被终端、远程桌面、游戏等按扫描码取键的应用正确接收；映射失败时回退到虚拟键。
    fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
        let (w_vk, w_scan, scancode) = if scan != 0 {
            (VIRTUAL_KEY(0), scan, true)
        } else {
            (vk, 0, false)
        };

        let mut flags = 0u32;
        if scancode {
            flags |= KEYEVENTF_SCANCODE.0;
        }
        if up {
            flags |= KEYEVENTF_KEYUP.0;
        }

        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: w_vk,
                    wScan: w_scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// 读取当前前台窗口句柄、所属进程名。
    pub fn frontmost_app() -> Option<FrontmostApp> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let name = process_name(hwnd).unwrap_or_default();
        Some(FrontmostApp {
            hwnd: hwnd.0 as isize,
            name,
        })
    }

    /// 把焦点还给此前的窗口（回到复制前的应用）。
    ///
    /// `SetForegroundWindow` 受前台锁定限制，可能静默失败，因此这里：
    /// 先还原最小化窗口，再尝试直接切换并轮询等待；仍失败则用
    /// `AttachThreadInput` 附加输入队列强制切换。返回目标窗口是否已成为前台。
    pub fn activate(app: &FrontmostApp) -> bool {
        let hwnd = HWND(app.hwnd as *mut core::ffi::c_void);
        if hwnd.0.is_null() {
            return false;
        }
        unsafe {
            if foreground_is(hwnd) {
                return true;
            }
            // 最小化时先还原（不激活，避免干扰随后的前台切换）。
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }

            let _ = SetForegroundWindow(hwnd);
            // 轮询等待目标窗口成为前台（最多约 600ms）。
            for _ in 0..30 {
                if foreground_is(hwnd) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            force_foreground(hwnd)
        }
    }

    /// 当前前台窗口是否为目标窗口。
    fn foreground_is(hwnd: HWND) -> bool {
        unsafe { GetForegroundWindow().0 == hwnd.0 }
    }

    /// 通过附加到目标线程的输入队列，绕过前台锁定强制切换前台。
    fn force_foreground(hwnd: HWND) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            let target_thread = GetWindowThreadProcessId(hwnd, None);
            let fg_thread = if fg.0.is_null() {
                0
            } else {
                GetWindowThreadProcessId(fg, None)
            };
            let current = GetCurrentThreadId();

            let attach_fg = fg_thread != 0 && fg_thread != current && fg_thread != target_thread;
            if attach_fg {
                let _ = AttachThreadInput(current, fg_thread, true);
            }
            let attach_target = target_thread != 0 && target_thread != current;
            if attach_target {
                let _ = AttachThreadInput(current, target_thread, true);
            }

            let ok = SetForegroundWindow(hwnd).as_bool();

            if attach_target {
                let _ = AttachThreadInput(current, target_thread, false);
            }
            if attach_fg {
                let _ = AttachThreadInput(current, fg_thread, false);
            }
            ok || foreground_is(hwnd)
        }
    }

    /// 取窗口所属进程的可执行文件名（不含扩展名）。
    fn process_name(hwnd: HWND) -> Option<String> {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32)) };
        if pid == 0 {
            return None;
        }

        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
        let name = query_image_name(handle);
        let _ = unsafe { CloseHandle(handle) };
        name
    }

    fn query_image_name(handle: HANDLE) -> Option<String> {
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .ok()?;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        // 只保留文件名（C:\...\ClipMate.exe -> ClipMate）。
        let file = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        let stem =
            if file.len() >= 4 && file.as_bytes()[file.len() - 4..].eq_ignore_ascii_case(b".exe") {
                &file[..file.len() - 4]
            } else {
                file
            };
        if stem.is_empty() {
            None
        } else {
            Some(stem.to_string())
        }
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
