//! 列表项渲染。
//!
//! 交互原则：
//! - 只展示内容本身，时间/来源/大小不直接文字平铺；
//! - 来源应用 → 18×18 彩色首字母徽标，默认隐藏，hover/选中时出现；
//! - 内容类型 → 左侧 3px 色条；
//! - 固定项 → 仅一个 📌 图标。
//!
//! 展开预览（需求一）在**列表内联**展开：条目行高度增加，正文直接排在该行内部。
//! 行高增长带来的“切换条目时列表抖动”由调用方（`panel`）用滚动补偿解决。

use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::text::TextView;
use gpui_kit::{
    AnyElement, App, Div, Hsla, Image, ImageSource, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, div, img, px,
};

use crate::models::{ClipboardEntryMeta, ContentClass, TimeGroup};
use crate::theme;
use crate::ui::ACCENT_BAR_WIDTH;

/// 图片展开态需要的元信息（原始尺寸 + 文件大小）。
#[derive(Debug, Clone, Copy)]
pub struct ImageDetail {
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// 渲染一个条目行（尚未附加 id / 事件；调用方负责）。
///
/// `compact_height` 是缩略态基础行高，`total_height` 是当前实际行高
/// （展开时为 `compact_height + 正文区高度`）。两套结构由 `expanded` 切换。
#[allow(clippy::too_many_arguments)]
pub fn entry_row(
    meta: &ClipboardEntryMeta,
    selected: bool,
    hovered: bool,
    expanded: bool,
    compact_height: f32,
    total_height: f32,
    image: Option<Arc<Image>>,
    image_detail: Option<ImageDetail>,
    expand_text: Option<SharedString>,
    interactive: bool,
    scroll: &ScrollHandle,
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

    // 缩略态主体：图片显示缩略图，其余显示文本。
    let compact: AnyElement = match (meta.class, image.clone()) {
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

    // 尾部：固定图钉（始终可见） + 悬停/选中时淡入的来源徽标。
    let mut trailer = h_flex().gap_2().flex_shrink_0();
    if meta.pinned {
        trailer = trailer.child(div().text_xs().child("📌"));
    }
    if show_source && let Some(app) = meta.source_app.as_deref() {
        trailer = trailer.child(div().opacity(meta_alpha).child(source_badge(app, cx)));
    }

    // 缩略态头部行。
    let header = h_flex()
        .w_full()
        .h(px(compact_height))
        .flex_shrink_0()
        .gap_3()
        .child(compact)
        .child(trailer);

    // 头部 + （展开时的）正文区，纵向排列在色条右侧。
    let mut column = v_flex().flex_1().min_w_0().h_full();
    column = column.child(header);
    if expanded {
        let body_h = (total_height - compact_height).max(0.0);
        if let Some(body) = expand_body(
            meta,
            image,
            image_detail,
            expand_text,
            body_h,
            interactive,
            scroll,
            cx,
        ) {
            column = column.child(body);
        }
    }

    div().w_full().h(px(total_height)).px_2().child(
        h_flex()
            .w_full()
            .h_full()
            .gap_3()
            .px_3()
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(bg)
            // 左侧 3px 类型色条（贯穿展开后的整行高度）。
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
            .child(column),
    )
}

/// 根据类型分派展开态正文；不可展开的类型返回 `None`。
#[allow(clippy::too_many_arguments)]
fn expand_body(
    meta: &ClipboardEntryMeta,
    image: Option<Arc<Image>>,
    image_detail: Option<ImageDetail>,
    expand_text: Option<SharedString>,
    body_h: f32,
    interactive: bool,
    scroll: &ScrollHandle,
    cx: &App,
) -> Option<AnyElement> {
    if body_h <= 0.0 {
        return None;
    }
    match meta.class {
        ContentClass::Image => Some(image_body(image, image_detail, body_h, cx)),
        ContentClass::RichText => Some(markdown_body(expand_text, body_h, interactive, scroll, cx)),
        ContentClass::Text if meta.is_long_text() => {
            Some(text_body(expand_text, body_h, interactive, scroll, cx))
        }
        _ => None,
    }
}

/// 图片展开态：棋盘格大图 + 尺寸/大小信息。
fn image_body(
    image: Option<Arc<Image>>,
    detail: Option<ImageDetail>,
    body_h: f32,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors;
    let info = detail
        .map(|d| format!("{} × {} · {}", d.width, d.height, human_bytes(d.bytes)))
        .unwrap_or_else(|| "图片".to_string());
    let stage_h = (body_h - 28.0).max(40.0);

    let stage = div()
        .relative()
        .w_full()
        .h(px(stage_h))
        .rounded(px(8.0))
        .overflow_hidden()
        .child(checkerboard(cx))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_full()
                .p_2()
                .flex()
                .items_center()
                .justify_center()
                .child(match image {
                    Some(arc) => img(ImageSource::Image(arc))
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => div()
                        .text_color(colors.muted_foreground)
                        .child("🖼️")
                        .into_any_element(),
                }),
        );

    v_flex()
        .w_full()
        .h(px(body_h))
        .gap_1()
        .child(stage)
        .child(
            div()
                .text_xs()
                .text_color(colors.muted_foreground)
                .child(SharedString::from(info)),
        )
        .into_any_element()
}

/// 透明背景棋盘格：小方块铺满，外层 `overflow_hidden` 裁边。
fn checkerboard(cx: &App) -> Div {
    let colors = cx.theme().colors;
    let light = colors.muted.opacity(0.45);
    let dark = colors.background.opacity(0.0);
    const CELL: f32 = 32.0;
    const COLS: usize = 24;
    const ROWS: usize = 10;
    let mut board = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h_full()
        .flex()
        .flex_wrap()
        .overflow_hidden();
    for i in 0..COLS * ROWS {
        let col = i % COLS;
        let row = i / COLS;
        let shade = if (col + row).is_multiple_of(2) {
            light
        } else {
            dark
        };
        board = board.child(div().w(px(CELL)).h(px(CELL)).flex_shrink_0().bg(shade));
    }
    board
}

/// 长文本展开态：把纯文本转义后按 Markdown 渲染，复用 `TextView` 的选择能力。
fn text_body(
    text: Option<SharedString>,
    body_h: f32,
    interactive: bool,
    scroll: &ScrollHandle,
    cx: &App,
) -> AnyElement {
    let md = escape_markdown(&text.unwrap_or_default());
    text_view_body(SharedString::from(md), body_h, interactive, scroll, cx)
}

/// 富文本展开态：内容本身即 Markdown。
fn markdown_body(
    text: Option<SharedString>,
    body_h: f32,
    interactive: bool,
    scroll: &ScrollHandle,
    cx: &App,
) -> AnyElement {
    text_view_body(text.unwrap_or_default(), body_h, interactive, scroll, cx)
}

/// 在固定高度的容器里渲染一个 `TextView`。按住 ⌥（`interactive`）时可纵向滚动 /
/// 可选择，并由调用方提供的 [`ScrollHandle`] 记录滚动位置；否则是一个普通的
/// 裁剪容器——**不创建任何滚动元素/状态**，避免残留的滚动命中盒拦截列表的鼠标事件。
fn text_view_body(
    md: SharedString,
    body_h: f32,
    interactive: bool,
    scroll: &ScrollHandle,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors;
    let card = div()
        .w_full()
        .h_full()
        .rounded(px(6.0))
        .bg(colors.muted.opacity(0.3))
        .p_2();

    let body: AnyElement = if interactive {
        card.id("clipmate-preview-scroll")
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(
                TextView::markdown("clipmate-preview-md", md)
                    .w_full()
                    .text_sm()
                    .selectable(true)
                    .scrollable(false),
            )
            .into_any_element()
    } else {
        card.overflow_hidden()
            .child(
                TextView::markdown("clipmate-preview-md", md)
                    .w_full()
                    .text_sm()
                    .selectable(false),
            )
            .into_any_element()
    };

    div().w_full().h(px(body_h)).child(body).into_any_element()
}

/// 把纯文本转义为“无 Markdown 语义”的 Markdown，并保留换行（硬换行）。
fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '`'
                | '*'
                | '_'
                | '{'
                | '}'
                | '['
                | ']'
                | '('
                | ')'
                | '#'
                | '+'
                | '-'
                | '.'
                | '!'
                | '|'
                | '>'
                | '~'
                | '<'
                | '='
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    // Markdown 硬换行：行尾两个空格 + 换行。
    out.replace('\n', "  \n")
}

/// 人类可读的字节数。
fn human_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let f = n as f64;
    if f < KB {
        format!("{n} B")
    } else if f < KB * KB {
        format!("{:.0} KB", f / KB)
    } else {
        format!("{:.1} MB", f / (KB * KB))
    }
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
