//! 系统托盘：图标 + 菜单（显示面板、设置、打开数据目录、检查更新、关于、退出）。
//!
//! 图标来自 `assets/`：
//! - macOS 使用单色模板图 [`tray-icon.png`]，系统会随菜单栏明暗自动反色；
//! - 其它平台使用彩色图 [`tray-icon-color.png`]。
//!
//! 平台约束：macOS 上 `TrayIcon` 必须在主线程、且事件循环已运行时创建。
//! 因此应用会在启动后的事件循环里延迟创建它（见 `ui/panel.rs` 的 pump）。

use anyhow::{Context, Result};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

/// 托盘菜单触发的命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleShow,
    OpenSettings,
    OpenDataDir,
    CheckUpdates,
    About,
    Quit,
}

/// 托盘封装。持有 `TrayIcon` 以维持图标存活。
pub struct Tray {
    _icon: TrayIcon,
    show_item: MenuItem,
    settings_item: MenuItem,
    data_item: MenuItem,
    update_item: MenuItem,
    about_item: MenuItem,
    quit_item: MenuItem,
}

impl Tray {
    /// 创建托盘图标与菜单。
    pub fn new() -> Result<Self> {
        let show_item = MenuItem::new("显示主面板", true, None);
        let settings_item = MenuItem::new("设置...", true, None);
        let data_item = MenuItem::new("打开数据目录", true, None);
        let update_item = MenuItem::new("检查更新", true, None);
        let about_item = MenuItem::new("关于 ClipMate", true, None);
        let quit_item = MenuItem::new("退出", true, None);

        let sep1 = PredefinedMenuItem::separator();
        let sep2 = PredefinedMenuItem::separator();
        let menu = Menu::new();
        menu.append_items(&[
            &show_item,
            &settings_item,
            &sep1,
            &data_item,
            &update_item,
            &sep2,
            &about_item,
            &quit_item,
        ])
        .context("构建托盘菜单失败")?;

        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("ClipMate")
            .with_icon(tray_icon()?);
        // macOS：把单色图标标记为 template，随菜单栏明暗自动适配。
        #[cfg(target_os = "macos")]
        {
            builder = builder.with_icon_as_template(true);
        }
        let tray = builder.build().context("创建托盘图标失败")?;

        Ok(Self {
            _icon: tray,
            show_item,
            settings_item,
            data_item,
            update_item,
            about_item,
            quit_item,
        })
    }

    /// 排空菜单事件，返回本轮触发的命令。
    pub fn poll(&mut self) -> Vec<TrayCommand> {
        let mut commands = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let id = &event.id;
            if *id == *self.show_item.id() {
                commands.push(TrayCommand::ToggleShow);
            } else if *id == *self.settings_item.id() {
                commands.push(TrayCommand::OpenSettings);
            } else if *id == *self.data_item.id() {
                commands.push(TrayCommand::OpenDataDir);
            } else if *id == *self.update_item.id() {
                commands.push(TrayCommand::CheckUpdates);
            } else if *id == *self.about_item.id() {
                commands.push(TrayCommand::About);
            } else if *id == *self.quit_item.id() {
                commands.push(TrayCommand::Quit);
            }
        }
        commands
    }
}

/// 从内嵌 PNG 资源构建托盘图标。
fn tray_icon() -> Result<Icon> {
    #[cfg(target_os = "macos")]
    let bytes: &[u8] = include_bytes!("../assets/tray-icon.png");
    #[cfg(not(target_os = "macos"))]
    let bytes: &[u8] = include_bytes!("../assets/tray-icon-color.png");

    let image = image::load_from_memory(bytes).context("解码托盘图标 PNG 失败")?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Icon::from_rgba(rgba.into_raw(), width, height).context("构建托盘图标失败")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tray_icon_decodes() {
        assert!(tray_icon().is_ok(), "内嵌托盘图标应可解码");
    }
}
