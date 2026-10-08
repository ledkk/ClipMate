//! 全局热键：注册 `⌘⇧V`（可配置）并轮询其触发事件。
//!
//! 平台约束：macOS 要求 `GlobalHotKeyManager` 在主线程、且已有事件循环时创建。
//! GPUI 的 `application().run(...)` 回调运行在主线程，因此在这里创建即可。

use anyhow::{Context, Result};
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};

/// 默认唤出快捷键：Cmd+Shift+V（macOS 的 SUPER 即 Command）。
pub fn default_toggle_hotkey() -> HotKey {
    let mods = Modifiers::SUPER | Modifiers::SHIFT;
    HotKey::new(Some(mods), Code::KeyV)
}

/// 全局热键管理器封装。持有 manager 以维持注册生命周期。
///
/// 注意：macOS 上 `GlobalHotKeyManager::new()` 会向应用事件目标安装一个
/// event handler；**同一进程内不能同时存在两个管理器**（第二个 `new()`
/// 会因重复安装 handler 而失败）。因此运行时修改热键必须复用同一个
/// manager，通过 `register` / `unregister` 增删，而不是重建管理器。
pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    toggle: HotKey,
}

impl Hotkeys {
    pub fn new() -> Result<Self> {
        Self::with_toggle(default_toggle_hotkey())
    }

    /// 按配置字符串注册；解析失败时回退到默认热键。
    pub fn from_config(hotkey: &str) -> Result<Self> {
        let hotkey = hotkey
            .parse::<HotKey>()
            .unwrap_or_else(|_| default_toggle_hotkey());
        Self::with_toggle(hotkey)
    }

    pub fn with_toggle(toggle: HotKey) -> Result<Self> {
        let manager = GlobalHotKeyManager::new().context("初始化全局热键管理器失败")?;
        manager
            .register(toggle)
            .with_context(|| format!("注册热键失败: {toggle}"))?;
        Ok(Self { manager, toggle })
    }

    /// 已注册的唤出热键。
    pub fn toggle(&self) -> HotKey {
        self.toggle
    }

    /// 更换唤出热键：先注册新键，成功后再注销旧键。
    ///
    /// 复用同一个 manager，避免 macOS 上重复安装 event handler 导致的失败。
    pub fn set_toggle(&mut self, toggle: HotKey) -> Result<()> {
        if toggle == self.toggle {
            return Ok(());
        }
        self.manager
            .register(toggle)
            .with_context(|| format!("注册热键失败: {toggle}"))?;
        if let Err(err) = self.manager.unregister(self.toggle) {
            // 旧键注销失败不影响新键生效。
            eprintln!("[clipmate] 注销旧热键失败: {err}");
        }
        self.toggle = toggle;
        Ok(())
    }

    /// 排空热键事件，返回唤出键是否在本轮被按下。
    pub fn poll_toggle_pressed(&self) -> bool {
        let mut fired = false;
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if event.id == self.toggle.id() && event.state == HotKeyState::Pressed {
                fired = true;
            }
        }
        fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkey_is_cmd_shift_v() {
        let hk = default_toggle_hotkey();
        assert!(hk.mods.contains(Modifiers::SUPER));
        assert!(hk.mods.contains(Modifiers::SHIFT));
        assert_eq!(hk.key, Code::KeyV);
    }
}
