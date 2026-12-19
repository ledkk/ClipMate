//! 应用装配与启动：打开 GPUI 应用、注册动作键位、创建主窗口。

use std::sync::Arc;

use anyhow::Result;
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, App, KeyBinding, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, px, size,
};

use crate::actions::*;
use crate::config::Config;
use crate::hotkey::Hotkeys;
use crate::storage::{self, Store};
use crate::theme;
use crate::ui::panel::{ClipMate, ClipMateHandle, SearchKeyState};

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
        // 同步开机自启状态（应用位置变化后也能刷新自启路径）。
        crate::platform::apply_autostart(config.autostart);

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

        let start_visible = !config.start_hidden;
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
                    if start_visible {
                        app.show_panel(cx);
                    }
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

/// 修饰键组合，与 GPUI 解耦以便直接单元测试。
#[derive(Debug, Clone, Copy, Default)]
struct KeyMods {
    /// 平台主修饰键：macOS 的 ⌘ / Windows、Linux 的 Ctrl。
    secondary: bool,
    /// 另一个主修饰键：macOS 的 ⌃ / Windows 的 Win，不参与匹配。
    other: bool,
    shift: bool,
    alt: bool,
}

/// 拦截器可能派发的面板动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelAction {
    SelectPrev,
    SelectNext,
    PreviewPageUp,
    PreviewPageDown,
    PreviewTop,
    PreviewBottom,
    Dismiss,
    DeleteSelected,
    ClearHistory,
}

/// 拦截器对单个按键的判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyIntent {
    /// 派发面板动作。
    Action(PanelAction),
    /// 搜索框有内容时清空搜索（面板保持打开）。
    ClearSearch,
    /// 放行，交给输入框自身的键位绑定处理。
    Pass,
}

/// 决定一个被拦截按键的含义。
///
/// 关键规则：搜索框聚焦并正在输入时，编辑类按键优先按输入框语义处理，
/// 只有搜索框为空（或未聚焦）时才执行对应的面板动作。
fn key_intent(mods: KeyMods, key: &str, search: SearchKeyState) -> KeyIntent {
    let plain = !mods.other && !mods.shift && !mods.secondary;

    // Esc：搜索框有内容时先清空搜索（面板保持打开），再按一次才关闭。
    if plain && !mods.alt && key == "escape" {
        return if search.editing && search.has_text {
            KeyIntent::ClearSearch
        } else {
            KeyIntent::Action(PanelAction::Dismiss)
        };
    }

    // Home/End：搜索框聚焦时用于移动光标（放行给输入框）；
    // 按住 ⌥ 或搜索框未聚焦时仍用于预览首尾。
    if plain && (key == "home" || key == "end") {
        if search.editing && !mods.alt {
            return KeyIntent::Pass;
        }
        return KeyIntent::Action(if key == "home" {
            PanelAction::PreviewTop
        } else {
            PanelAction::PreviewBottom
        });
    }

    // ⌘⌫：搜索框有内容时交给输入框“删除到行首”，避免误删条目；
    // 搜索框为空（或未聚焦）时才删除当前选中项。
    if !mods.other && !mods.shift && mods.secondary && key == "backspace" {
        return if search.editing && search.has_text {
            KeyIntent::Pass
        } else {
            KeyIntent::Action(PanelAction::DeleteSelected)
        };
    }

    let action = match (mods.other, mods.shift, mods.secondary, key) {
        // ↑/↓、PageUp/Down：即使按住 ⌥ 也拦截，交由处理器根据
        // `alt_held` 决定“滚动预览”还是“移动选中”。
        (false, false, false, "up") => PanelAction::SelectPrev,
        (false, false, false, "down") => PanelAction::SelectNext,
        (false, false, false, "pageup") => PanelAction::PreviewPageUp,
        (false, false, false, "pagedown") => PanelAction::PreviewPageDown,
        // ⌘⇧⌫ 始终是“清空历史”，不受搜索框内容影响。
        (false, true, true, "backspace") => PanelAction::ClearHistory,
        _ => return KeyIntent::Pass,
    };
    KeyIntent::Action(action)
}

/// 把判定结果转换成 GPUI 动作并派发。
fn dispatch_panel_action(action: PanelAction, window: &mut Window, cx: &mut App) {
    let action: Box<dyn Action> = match action {
        PanelAction::SelectPrev => Box::new(SelectPrev),
        PanelAction::SelectNext => Box::new(SelectNext),
        PanelAction::PreviewPageUp => Box::new(PreviewScrollPageUp),
        PanelAction::PreviewPageDown => Box::new(PreviewScrollPageDown),
        PanelAction::PreviewTop => Box::new(PreviewScrollTop),
        PanelAction::PreviewBottom => Box::new(PreviewScrollBottom),
        PanelAction::Dismiss => Box::new(Dismiss),
        PanelAction::DeleteSelected => Box::new(DeleteSelected),
        PanelAction::ClearHistory => Box::new(ClearHistory),
    };
    window.dispatch_action(action, cx);
}

/// 在键位绑定解析之前拦截与搜索框冲突的按键（↑ ↓ Home End Esc ⌘⌫ ⌘⇧⌫）。
///
/// 这些键既能表达“面板操作”，也能表达“文本编辑”。搜索框聚焦且正在输入时，
/// 优先按输入框语义处理（Home/End 移光标、`⌘⌫` 删除到行首、Esc 先清空搜索），
/// 其余情况才派发面板动作，避免被输入组件自身的绑定吞掉。
fn intercept_navigation_keys(cx: &mut App) {
    let subscription = cx.intercept_keystrokes(|event, window, cx| {
        // 快捷键录制优先：录制中拦截所有按键，交给主视图处理。
        // 拦截器在键位绑定解析之前运行，因此不受控件自身绑定影响。
        let recorder = cx.try_global::<ClipMateHandle>().map(|h| h.0.clone());
        if let Some(handle) = recorder.clone() {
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

        // 搜索框当前是否在接收输入：决定 Home/End、⌘⌫、Esc 的语义。
        let search = recorder
            .as_ref()
            .map(|handle| {
                handle
                    .update(cx, |this, cx| this.search_key_state(window, cx))
                    .unwrap_or_default()
            })
            .unwrap_or_default();

        let mods = event.keystroke.modifiers;
        let key_mods = KeyMods {
            secondary: mods.secondary(),
            other: if cfg!(target_os = "macos") {
                mods.control
            } else {
                mods.platform
            },
            shift: mods.shift,
            alt: mods.alt,
        };

        match key_intent(key_mods, event.keystroke.key.as_str(), search) {
            KeyIntent::Pass => {}
            KeyIntent::ClearSearch => {
                if let Some(handle) = recorder.as_ref() {
                    let _ = handle.update(cx, |this, cx| this.clear_search_text(window, cx));
                }
                cx.stop_propagation();
            }
            KeyIntent::Action(action) => {
                dispatch_panel_action(action, window, cx);
                cx.stop_propagation();
            }
        }
    });
    // 拦截器需要在应用整个生命周期内保持订阅状态。
    std::mem::forget(subscription);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 搜索框聚焦且有内容。
    const EDITING_TEXT: SearchKeyState = SearchKeyState {
        editing: true,
        has_text: true,
    };
    /// 搜索框聚焦但内容为空。
    const EDITING_EMPTY: SearchKeyState = SearchKeyState {
        editing: true,
        has_text: false,
    };
    /// 搜索框未聚焦（如设置页）。
    const IDLE: SearchKeyState = SearchKeyState {
        editing: false,
        has_text: false,
    };

    fn plain() -> KeyMods {
        KeyMods::default()
    }

    fn shift() -> KeyMods {
        KeyMods {
            shift: true,
            ..KeyMods::default()
        }
    }

    fn secondary() -> KeyMods {
        KeyMods {
            secondary: true,
            ..KeyMods::default()
        }
    }

    fn secondary_shift() -> KeyMods {
        KeyMods {
            secondary: true,
            shift: true,
            ..KeyMods::default()
        }
    }

    fn alt() -> KeyMods {
        KeyMods {
            alt: true,
            ..KeyMods::default()
        }
    }

    fn control() -> KeyMods {
        KeyMods {
            other: true,
            ..KeyMods::default()
        }
    }

    #[test]
    fn escape_clears_search_before_dismissing() {
        assert_eq!(
            key_intent(plain(), "escape", EDITING_TEXT),
            KeyIntent::ClearSearch
        );
        // 内容为空或未聚焦时，Esc 仍然关闭面板 / 从设置返回。
        assert_eq!(
            key_intent(plain(), "escape", EDITING_EMPTY),
            KeyIntent::Action(PanelAction::Dismiss)
        );
        assert_eq!(
            key_intent(plain(), "escape", IDLE),
            KeyIntent::Action(PanelAction::Dismiss)
        );
    }

    #[test]
    fn home_end_move_caret_while_editing() {
        assert_eq!(key_intent(plain(), "home", EDITING_TEXT), KeyIntent::Pass);
        assert_eq!(key_intent(plain(), "end", EDITING_TEXT), KeyIntent::Pass);
        // 按住 ⌥ 时仍用于预览首尾。
        assert_eq!(
            key_intent(alt(), "home", EDITING_TEXT),
            KeyIntent::Action(PanelAction::PreviewTop)
        );
        assert_eq!(
            key_intent(alt(), "end", EDITING_TEXT),
            KeyIntent::Action(PanelAction::PreviewBottom)
        );
        // 搜索框未聚焦时维持原来的预览行为。
        assert_eq!(
            key_intent(plain(), "home", IDLE),
            KeyIntent::Action(PanelAction::PreviewTop)
        );
        assert_eq!(
            key_intent(plain(), "end", IDLE),
            KeyIntent::Action(PanelAction::PreviewBottom)
        );
    }

    #[test]
    fn delete_shortcut_defers_to_input_while_text_present() {
        // 有搜索内容时 ⌘⌫ 交给输入框“删除到行首”，不会误删条目。
        assert_eq!(
            key_intent(secondary(), "backspace", EDITING_TEXT),
            KeyIntent::Pass
        );
        // 搜索框为空时仍删除选中项。
        assert_eq!(
            key_intent(secondary(), "backspace", EDITING_EMPTY),
            KeyIntent::Action(PanelAction::DeleteSelected)
        );
        assert_eq!(
            key_intent(secondary(), "backspace", IDLE),
            KeyIntent::Action(PanelAction::DeleteSelected)
        );
        // ⌘⇧⌫ 始终是清空历史，不受搜索框内容影响。
        assert_eq!(
            key_intent(secondary_shift(), "backspace", EDITING_TEXT),
            KeyIntent::Action(PanelAction::ClearHistory)
        );
    }

    #[test]
    fn navigation_keys_keep_panel_behavior_while_editing() {
        assert_eq!(
            key_intent(plain(), "up", EDITING_TEXT),
            KeyIntent::Action(PanelAction::SelectPrev)
        );
        assert_eq!(
            key_intent(plain(), "down", EDITING_TEXT),
            KeyIntent::Action(PanelAction::SelectNext)
        );
        assert_eq!(
            key_intent(plain(), "pageup", EDITING_TEXT),
            KeyIntent::Action(PanelAction::PreviewPageUp)
        );
        assert_eq!(
            key_intent(plain(), "pagedown", EDITING_TEXT),
            KeyIntent::Action(PanelAction::PreviewPageDown)
        );
    }

    #[test]
    fn unrelated_keys_are_passed_through() {
        // 输入框自己的常用组合键（⌘A/C/V/X/Z、⌥⌫ 等）不拦截。
        assert_eq!(key_intent(secondary(), "a", EDITING_TEXT), KeyIntent::Pass);
        assert_eq!(key_intent(secondary(), "z", EDITING_TEXT), KeyIntent::Pass);
        assert_eq!(
            key_intent(alt(), "backspace", EDITING_TEXT),
            KeyIntent::Pass
        );
        // 带 ⌃ / ⇧ 的 Esc 不是面板动作，放行给输入框。
        assert_eq!(
            key_intent(control(), "escape", EDITING_TEXT),
            KeyIntent::Pass
        );
        assert_eq!(key_intent(shift(), "escape", EDITING_TEXT), KeyIntent::Pass);
    }
}
