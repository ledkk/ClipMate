//! 快捷面板 UI。
//!
//! 布局契约（虚拟列表必须预先声明行高，见 [`v_virtual_list`] 的签名）：
//! 行高由“列表密度”设置决定，文本/图片/分组各有一档高度。

pub mod list_item;
pub mod panel;
pub mod settings;

use crate::config::Density;
use crate::models::ContentClass;
use gpui_kit::px;
use std::time::Duration;

/// 默认面板宽度（可在设置中调整）。
pub const PANEL_WIDTH: f32 = 760.0;
/// 默认面板高度（可在设置中调整）。
pub const PANEL_HEIGHT: f32 = 560.0;

/// 左侧类型色条宽度。
pub const ACCENT_BAR_WIDTH: f32 = 3.0;
/// 窗口圆角。
pub const CORNER_RADIUS: f32 = 12.0;
/// 搜索栏高度。
pub const SEARCH_BAR_HEIGHT: f32 = 52.0;
/// 状态栏高度。
pub const STATUS_BAR_HEIGHT: f32 = 30.0;

/// 悬停多久后自动展开（快速划过不触发）。
pub const HOVER_EXPAND_DELAY: Duration = Duration::from_millis(180);

/// 展开后正文区高度：图片（棋盘格大图 + 尺寸/大小）、富文本、长文本。
pub const EXPAND_IMAGE_BODY_HEIGHT: f32 = 260.0;
pub const EXPAND_RICH_BODY_HEIGHT: f32 = 220.0;
pub const EXPAND_TEXT_BODY_HEIGHT: f32 = 200.0;

/// 根据密度返回 `(文本行高, 图片行高, 分组行高)`。
pub fn row_heights(density: Density) -> (f32, f32, f32) {
    match density {
        Density::Compact => (40.0, 48.0, 24.0),
        Density::Normal => (52.0, 60.0, 28.0),
        Density::Comfortable => (64.0, 72.0, 34.0),
    }
}

/// 条目在“缩略态”下的基础行高（含内边距）。
pub fn item_base_height(class: ContentClass, density: Density) -> f32 {
    let (text_h, image_h, _) = row_heights(density);
    if matches!(class, ContentClass::Image) {
        image_h
    } else {
        text_h
    }
}

/// 条目展开后，正文区额外占用的高度。
pub fn expanded_body_height(class: ContentClass) -> f32 {
    match class {
        ContentClass::Image => EXPAND_IMAGE_BODY_HEIGHT,
        ContentClass::RichText => EXPAND_RICH_BODY_HEIGHT,
        _ => EXPAND_TEXT_BODY_HEIGHT,
    }
}

/// 类型色条的圆角（内嵌小圆角）。
pub fn accent_radius() -> gpui_kit::Pixels {
    px(2.0)
}
