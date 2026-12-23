//! 主题：把设计原型中的 Catppuccin 调色板映射到 gpui-component 的主题 token，
//! 并提供领域概念（内容分类、来源应用、时间分组）到颜色的映射。
//!
//! UI 代码只消费语义 token，不出现硬编码色值；调色板集中定义在这里。

use gpui_kit::component::{ActiveTheme, Theme, ThemeColor, ThemeMode};
use gpui_kit::{App, Hsla, Window, rgb};

use crate::config::{Config, ThemeChoice};
use crate::models::{ContentClass, TimeGroup};

/// 应用主题与调色板。
pub fn apply(config: &Config, window: Option<&mut Window>, cx: &mut App) {
    match config.theme {
        ThemeChoice::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, window, cx),
        ThemeChoice::System => Theme::sync_system_appearance(window, cx),
    }
    let dark = cx.theme().is_dark();
    let theme = Theme::global_mut(cx);
    if dark {
        apply_mocha(&mut theme.colors);
    } else {
        apply_latte(&mut theme.colors);
    }
}

/// 十六进制 → Hsla。
fn h(hex: u32) -> Hsla {
    Hsla::from(rgb(hex))
}

/// Catppuccin Mocha（深色）。
fn apply_mocha(c: &mut ThemeColor) {
    let base = h(0x1e1e2e);
    let mantle = h(0x181825);
    let crust = h(0x11111b);
    let surface0 = h(0x313244);
    let surface1 = h(0x45475a);
    let text = h(0xcdd6f4);
    let overlay = h(0x6c7086);
    let blue = h(0x89b4fa);
    let green = h(0xa6e3a1);
    let peach = h(0xfab387);
    let mauve = h(0xcba6f7);
    let yellow = h(0xf9e2af);
    let red = h(0xf38ba8);
    let sky = h(0x89dceb);
    let teal = h(0x94e2d5);

    c.background = base;
    c.foreground = text;
    c.popover = base;
    c.popover_foreground = text;
    c.border = surface0;
    c.window_border = surface0;
    c.muted = surface0;
    c.muted_foreground = overlay;
    c.accent = surface0;
    c.accent_foreground = text;
    c.primary = blue;
    c.primary_foreground = crust;
    c.primary_hover = h(0xb4befe);
    c.primary_active = blue;
    c.secondary = surface0;
    c.secondary_foreground = text;
    c.secondary_hover = surface1;
    c.input = mantle;
    c.ring = blue;
    c.list = base;
    c.list_hover = h(0x26263a);
    c.list_active = h(0x313155);
    c.list_active_border = blue;
    c.selection = h(0x585b70);
    c.sidebar = mantle;
    c.sidebar_foreground = text;
    c.sidebar_border = surface0;
    c.sidebar_accent = surface0;
    c.sidebar_primary = blue;
    c.title_bar = base;
    c.title_bar_border = surface0;
    c.status_bar = base;
    c.status_bar_border = surface0;
    c.overlay = h(0x000000);
    c.danger = red;
    c.red = red;
    c.green = green;
    c.blue = blue;
    c.yellow = yellow;
    c.magenta = mauve;
    c.cyan = sky;
    c.link = sky;
    c.scrollbar = surface0;
    c.scrollbar_thumb = surface1;
    c.scrollbar_thumb_hover = h(0x585b70);
    c.caret = text;
    // 供来源徽标与图表使用的备用色。
    c.chart_1 = blue;
    c.chart_2 = green;
    c.chart_3 = mauve;
    c.chart_4 = peach;
    c.chart_5 = teal;
}

/// Catppuccin Latte（浅色）。
fn apply_latte(c: &mut ThemeColor) {
    let base = h(0xffffff);
    let mantle = h(0xf7f7f9);
    let crust = h(0xeff1f5);
    let surface0 = h(0xe6e9ef);
    let surface1 = h(0xccd0da);
    let text = h(0x1e1e2e);
    let overlay = h(0x9ca0b0);
    let blue = h(0x1e66f5);
    let green = h(0x40a02b);
    let peach = h(0xfe640b);
    let mauve = h(0x8839ef);
    let yellow = h(0xdf8e1d);
    let red = h(0xd20f39);
    let sky = h(0x04a5e5);
    let teal = h(0x179299);

    c.background = base;
    c.foreground = text;
    c.popover = base;
    c.popover_foreground = text;
    c.border = surface0;
    c.window_border = surface0;
    c.muted = crust;
    c.muted_foreground = overlay;
    c.accent = surface0;
    c.accent_foreground = text;
    c.primary = blue;
    c.primary_foreground = base;
    c.primary_hover = h(0x4a7ff5);
    c.primary_active = blue;
    c.secondary = surface0;
    c.secondary_foreground = text;
    c.secondary_hover = surface1;
    c.input = mantle;
    c.ring = blue;
    c.list = base;
    c.list_hover = h(0xf0f1f5);
    c.list_active = h(0xe6e9ff);
    c.list_active_border = blue;
    c.selection = h(0xbcc0cc);
    c.sidebar = mantle;
    c.sidebar_foreground = text;
    c.sidebar_border = surface0;
    c.sidebar_accent = surface0;
    c.sidebar_primary = blue;
    c.title_bar = base;
    c.title_bar_border = surface0;
    c.status_bar = base;
    c.status_bar_border = surface0;
    c.overlay = h(0x000000);
    c.danger = red;
    c.red = red;
    c.green = green;
    c.blue = blue;
    c.yellow = yellow;
    c.magenta = mauve;
    c.cyan = sky;
    c.link = sky;
    c.scrollbar = surface0;
    c.scrollbar_thumb = surface1;
    c.scrollbar_thumb_hover = h(0xbcc0cc);
    c.caret = text;
    c.chart_1 = blue;
    c.chart_2 = green;
    c.chart_3 = mauve;
    c.chart_4 = peach;
    c.chart_5 = teal;
}

/// 内容类型对应的左侧色条颜色。
pub fn class_color(cx: &App, class: ContentClass) -> Hsla {
    let c = cx.theme().colors;
    match class {
        ContentClass::Text | ContentClass::RichText => c.blue,
        ContentClass::Image => c.green,
        ContentClass::Code => c.magenta,
        ContentClass::Link => c.yellow,
        ContentClass::File => c.cyan,
    }
}

/// 来源应用徽标颜色：用名称哈希稳定映射到一组图表色。
pub fn source_color(cx: &App, app: &str) -> Hsla {
    let c = cx.theme().colors;
    let palette = [c.chart_1, c.chart_2, c.chart_3, c.chart_4, c.chart_5];
    palette[(fnv1a(app) % palette.len() as u64) as usize]
}

/// 时间分组圆点颜色。
pub fn group_color(cx: &App, group: TimeGroup) -> Hsla {
    let c = cx.theme().colors;
    match group {
        TimeGroup::Pinned => c.yellow,
        TimeGroup::Today => c.blue,
        TimeGroup::Yesterday => c.muted_foreground,
        TimeGroup::Earlier => c.muted_foreground,
    }
}

/// FNV-1a：稳定的字符串哈希，用于选色。
fn fnv1a(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_deterministic() {
        assert_eq!(fnv1a("Safari"), fnv1a("Safari"));
        assert_ne!(fnv1a("Safari"), fnv1a("Chrome"));
    }
}
