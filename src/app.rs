//! 应用装配与启动：打开 GPUI 应用、注册动作键位、创建主窗口。

use std::sync::Arc;

use anyhow::Result;
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, App, KeyBinding, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    px, size,
};

use crate::actions::*;
use crate::config::Config;
use crate::hotkey::Hotkeys;
use crate::storage::{self, Store};
use crate::theme;
use crate::ui::panel::{ClipMate, ClipMateHandle};

/// 启动 ClipMate。
pub fn run() -> Result<()> {
    let application = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    // 点击 Dock 图标 / 重新打开应用（无可见窗口）时唤出主面板。
    application.on_reopen(|cx| {
        if let Some(weak) = cx.try_global::<ClipMateHandle>().map(|h| h.0.clone()) {
            let _ = weak.update(cx, |this, cx| this.show_panel(cx));
        }
    });
    application.run(move |cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
        intercept_navigation_keys(cx);

        let config = Config::load();
        theme::apply(&config, None, cx);

        // 默认常驻后台：不显示 Dock 图标、不进入 Cmd+Tab。
        if !config.show_in_dock {
            crate::platform::set_background_app();
        }

        let store = match storage::db_path().and_then(|path| Store::open(&path)) {
            Ok(store) => store,
            Err(err) => {
                eprintln!("[clipmate] 初始化存储失败: {err:#}");
                cx.quit();
                return;
            }
        };

        let hotkeys = match Hotkeys::from_config(&config.hotkey) {
            Ok(hotkeys) => Some(hotkeys),
            Err(err) => {
                eprintln!("[clipmate] 注册全局热键失败: {err:#}");
                None
            }
        };

        let panel_size = size(px(config.panel_width), px(config.panel_height));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(panel_size, cx)),
            window_min_size: Some(size(px(600.0), px(420.0))),
            titlebar: None,
            // 启动时不抢焦点，托盘常驻；面板由全局热键唤出。
            show: false,
            focus: false,
            is_resizable: false,
            is_minimizable: false,
            // Floating：在 macOS 上设置浮动窗口层级，接近“置顶”。
            kind: WindowKind::Floating,
            // 毛玻璃背景，配合根元素的圆角与不透明内容区。
            window_background: WindowBackgroundAppearance::Blurred,
            app_id: Some("ClipMate".to_string()),
            // macOS 的 Dock/Finder 图标由 .app 包的 icns 提供；其它平台在此设置。
            icon: window_icon(),
            ..Default::default()
        };

        let config_for_view = config.clone();
        let result = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| ClipMate::new(window, cx, store, config_for_view, hotkeys))
        });

        match result {
            Ok((handle, view)) => {
                // 让全局按键拦截器可以在录制快捷键时回调主视图。
                cx.set_global(ClipMateHandle(view.downgrade()));
                view.update(cx, |app, cx| {
                    app.set_window_handle(handle);
                    app.start_pump(cx);
                });
            }
            Err(err) => {
                eprintln!("[clipmate] 打开窗口失败: {err:#}");
                cx.quit();
            }
        }
    });
    Ok(())
}

/// 非 macOS 平台使用的窗口图标（macOS 的 Dock/Finder 图标由 .app 的 icns 提供）。
#[cfg(not(target_os = "macos"))]
fn window_icon() -> Option<Arc<image::RgbaImage>> {
    let bytes: &[u8] = include_bytes!("../assets/tray-icon-color.png");
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(Arc::new(image))
}

#[cfg(target_os = "macos")]
fn window_icon() -> Option<Arc<image::RgbaImage>> {
    None
}

/// 注册全局动作键位。界面中不展示这些快捷键。
///
/// 使用 `secondary-` 前缀：macOS 上为 ⌘，Windows / Linux 上为 Ctrl。
fn bind_keys(cx: &mut App) {
    const CTX: &str = "ClipMate";
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, Some(CTX)),
        KeyBinding::new("down", SelectNext, Some(CTX)),
        KeyBinding::new("escape", Dismiss, Some(CTX)),
        KeyBinding::new("secondary-,", OpenSettings, Some(CTX)),
        KeyBinding::new("secondary-p", TogglePin, Some(CTX)),
        KeyBinding::new("secondary-backspace", DeleteSelected, Some(CTX)),
        KeyBinding::new("secondary-shift-backspace", ClearHistory, Some(CTX)),
        KeyBinding::new("pageup", PreviewScrollPageUp, Some(CTX)),
        KeyBinding::new("pagedown", PreviewScrollPageDown, Some(CTX)),
        KeyBinding::new("home", PreviewScrollTop, Some(CTX)),
        KeyBinding::new("end", PreviewScrollBottom, Some(CTX)),
        KeyBinding::new("secondary-1", QuickPaste1, Some(CTX)),
        KeyBinding::new("secondary-2", QuickPaste2, Some(CTX)),
        KeyBinding::new("secondary-3", QuickPaste3, Some(CTX)),
        KeyBinding::new("secondary-4", QuickPaste4, Some(CTX)),
        KeyBinding::new("secondary-5", QuickPaste5, Some(CTX)),
        KeyBinding::new("secondary-6", QuickPaste6, Some(CTX)),
        KeyBinding::new("secondary-7", QuickPaste7, Some(CTX)),
        KeyBinding::new("secondary-8", QuickPaste8, Some(CTX)),
        KeyBinding::new("secondary-9", QuickPaste9, Some(CTX)),
    ]);
}

/// 在键位绑定解析之前拦截与搜索框冲突的按键（↑ ↓ Esc ⌘⌫ ⌘⇧⌫），
/// 改为派发面板动作，避免被输入组件自身的绑定吞掉。
fn intercept_navigation_keys(cx: &mut App) {
    let subscription = cx.intercept_keystrokes(|event, window, cx| {
        // 快捷键录制优先：录制中拦截所有按键，交给主视图处理。
        // 拦截器在键位绑定解析之前运行，因此不受控件自身绑定影响。
        let recorder = cx.try_global::<ClipMateHandle>().map(|h| h.0.clone());
        if let Some(handle) = recorder {
            let recording = handle
                .update(cx, |this, cx| {
                    if this.recording_hotkey {
                        this.try_record_hotkey(&event.keystroke, cx);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if recording {
                cx.stop_propagation();
                return;
            }
        }

        // 仅在 ClipMate 面板上下文中处理；菜单/弹窗打开时放行。
        let in_panel = event.context_stack.iter().any(|ctx| {
            ctx.primary()
                .map(|entry| &*entry.key == "ClipMate")
                .unwrap_or(false)
        });
        if !in_panel {
            return;
        }

        let mods = event.keystroke.modifiers;
        // 跨平台适配：
        // - `secondary`：macOS 的 ⌘ / Windows、Linux 的 Ctrl；
        // - `other`：另一个主修饰键（macOS 的 ⌃ / Windows 的 Win），不应参与匹配。
        let secondary = mods.secondary();
        let other = if cfg!(target_os = "macos") {
            mods.control
        } else {
            mods.platform
        };
        let action: Option<Box<dyn Action>> =
            match (other, mods.shift, secondary, event.keystroke.key.as_str()) {
                // ↑/↓、PageUp/Down、Home/End：不区分是否按住 ⌥，
                // 交由处理器根据 alt_held 决定“滚动预览”还是“移动选中”。
                (false, false, false, "up") => Some(Box::new(SelectPrev)),
                (false, false, false, "down") => Some(Box::new(SelectNext)),
                (false, false, false, "pageup") => Some(Box::new(PreviewScrollPageUp)),
                (false, false, false, "pagedown") => Some(Box::new(PreviewScrollPageDown)),
                (false, false, false, "home") => Some(Box::new(PreviewScrollTop)),
                (false, false, false, "end") => Some(Box::new(PreviewScrollBottom)),
                (false, false, false, "escape") => Some(Box::new(Dismiss)),
                (false, false, true, "backspace") => Some(Box::new(DeleteSelected)),
                (false, true, true, "backspace") => Some(Box::new(ClearHistory)),
                _ => None,
            };

        if let Some(action) = action {
            window.dispatch_action(action, cx);
            cx.stop_propagation();
        }
    });
    // 拦截器需要在应用整个生命周期内保持订阅状态。
    std::mem::forget(subscription);
}
