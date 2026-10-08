//! 列表项渲染。
//!
//! 交互原则：
//! - 只展示内容本身，时间/来源/大小不直接文字平铺；
//! - 来源应用 → 18×18 彩色首字母徽标，默认隐藏，hover/选中时出现；
//! - 内容类型 → 左侧 3px 色条；
//! - 固定项 → 仅一个 📌 图标。

use std::sync::Arc;

use gpui_kit::base::h_flex;
use gpui_kit::component::ActiveTheme;
use gpui_kit::{
    AnyElement, App, Div, Hsla, Image, ImageSource, IntoElement, ObjectFit, ParentElement,
    SharedString, Styled, StyledImage as _, div, img, px,
};

use crate::models::{ClipboardEntryMeta, ContentClass, TimeGroup};
use crate::theme;
use crate::ui::ACCENT_BAR_WIDTH;

/// 渲染一个条目行（尚未附加 id / 事件；调用方负责）。
pub fn entry_row(
    meta: &ClipboardEntryMeta,
    selected: bool,
    hovered: bool,
    row_height: f32,
    image: Option<Arc<Image>>,
    show_source: bool,
    cx: &App,
) -> Div {
    let colors = cx.theme().colors;
    let accent = theme::class_color(cx, meta.class);
    let bg: Hsla = if selected {
        colors.list_active
    } else if hovered {
        colors.list_hover
    } else {
        colors.background.opacity(0.0)
    };

    let show_meta = hovered || selected;
    let meta_alpha = if show_meta { 1.0 } else { 0.0 };

    // 主体内容：图片显示缩略图，其余显示文本。
    let body: AnyElement = match (meta.class, image) {
        (ContentClass::Image, Some(arc)) => img(ImageSource::Image(arc))
            .w(px(36.0))
            .h(px(36.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        (ContentClass::Image, None) => div()
            .w(px(36.0))
            .h(px(36.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(colors.muted)
            .text_color(colors.muted_foreground)
            .child("🖼️")
            .into_any_element(),
        _ => {
            let is_mono = matches!(meta.class, ContentClass::Code | ContentClass::Link);
            // 文本较长时换成两行截断，短文本保持单行。
            let lines = if meta.char_count > 64 { 2 } else { 1 };
            let mut text = div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .line_clamp(lines)
                .text_color(if selected {
                    colors.foreground
                } else {
                    colors.muted_foreground
                })
                .child(SharedString::from(meta.display_preview(600)));
            if is_mono {
                text = text.font_family(cx.theme().mono_font_family.clone());
            }
            text.into_any_element()
        }
    };

    // 尾部：固定图钉 + 悬停时淡入的来源徽标。
    let mut trailer = h_flex().gap_2().flex_shrink_0().opacity(meta_alpha);
    if meta.pinned {
        trailer = trailer.child(div().text_xs().child("📌"));
    }
    if show_source && let Some(app) = meta.source_app.as_deref() {
        trailer = trailer.child(source_badge(app, cx));
    }

    div().w_full().h(px(row_height)).px_2().child(
        h_flex()
            .w_full()
            .h_full()
            .gap_3()
            .px_3()
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(bg)
            // 左侧 3px 类型色条。
            .child(
                div()
                    .w(px(if selected {
                        ACCENT_BAR_WIDTH + 1.0
                    } else {
                        ACCENT_BAR_WIDTH
                    }))
                    .h_full()
                    .flex_shrink_0()
                    .bg(accent)
                    .opacity(if selected { 1.0 } else { 0.7 }),
            )
            .child(body)
            .child(trailer),
    )
}

/// 时间分组分隔行：小圆点 + 细线，不显示文字。
pub fn group_row(group: TimeGroup, height: f32, cx: &App) -> Div {
    let color = theme::group_color(cx, group);
    let dot = match group {
        TimeGroup::Pinned | TimeGroup::Today => 6.0,
        _ => 4.0,
    };
    h_flex()
        .w_full()
        .h(px(height))
        .px_4()
        .gap_2()
        .child(
            div()
                .w(px(dot))
                .h(px(dot))
                .flex_shrink_0()
                .rounded_full()
                .bg(color),
        )
        .child(
            div()
                .flex_1()
                .h(px(1.0))
                .bg(cx.theme().colors.border.opacity(0.6)),
        )
}

/// 来源应用徽标：18×18 圆角方块 + 首字母。
pub fn source_badge(app: &str, cx: &App) -> impl IntoElement {
    let initial = app
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    div()
        .w(px(18.0))
        .h(px(18.0))
        .flex_shrink_0()
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::source_color(cx, app))
        .text_xs()
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(cx.theme().colors.primary_foreground)
        .child(SharedString::from(initial))
}
