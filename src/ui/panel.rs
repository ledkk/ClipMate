//! 主面板：搜索栏 + 虚拟列表 + 状态栏，以及与设置页/托盘/热键的统一调度。

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        mpsc::{Receiver, Sender},
    },
    time::{Duration, Instant},
};

use gpui_kit::base::{VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, Entity, Focusable as _, Global,
    Image, ImageFormat, IntoElement, ModifiersChangedEvent, MouseButton, ParentElement, Pixels,
    Render, ScrollHandle, ScrollStrategy, SharedString, Size, Styled, Subscription, WeakEntity,
    Window, div, point, px, size,
};

use crate::actions::*;
use crate::capture::{CaptureConfig, CaptureEvent, CaptureHandle, CapturedPayload};
use crate::config::Config;
use crate::hotkey::Hotkeys;
use crate::models::{ClipboardEntry, ClipboardEntryMeta, ContentClass, ContentType, TimeGroup};
use crate::paste::{self, FrontmostApp};
use crate::search::SearchIndex;
use crate::storage::{self, Store, hash_bytes};
use crate::theme;
use crate::tray::{Tray, TrayCommand};
use crate::ui::list_item;
use crate::ui::settings::SettingsSection;
use crate::ui::{
    CORNER_RADIUS, HOVER_EXPAND_DELAY, SEARCH_BAR_HEIGHT, STATUS_BAR_HEIGHT, expanded_body_height,
    item_base_height, row_heights,
};
use crate::update::{self, UpdateEvent};

/// 启动时一次性载入内存索引的最大条目数。
const INDEX_LOAD_LIMIT: usize = 10_000;

/// 预览键盘滚动的单行步长（像素）。
const PREVIEW_LINE_STEP: f32 = 40.0;

/// 当前显示的视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewMode {
    Main,
    Settings,
}

/// 列表行：分组分隔或一个条目。
enum Row {
    Group(TimeGroup),
    /// `usize` 是 [`SearchIndex`] 内部元数据的下标。
    Entry(usize),
}

/// 键盘拦截器需要知道的搜索框状态。
///
/// 搜索框聚焦且正在主面板里接收输入时，`Home` / `End`、`⌘⌫`、`Esc` 这类
/// “既是面板快捷键、又是输入框编辑键”的按键应优先按输入框语义处理。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SearchKeyState {
    /// 搜索框正在接收输入（主面板模式、无浮层、且持有焦点）。
    pub(crate) editing: bool,
    /// 搜索框里有内容（含纯空白）。
    pub(crate) has_text: bool,
}

/// 设置页展示的存储信息。
#[derive(Debug, Clone, Default)]
pub(crate) struct StorageInfo {
    pub db_path: String,
    pub db_bytes: u64,
    pub blob_bytes: u64,
    pub blob_count: usize,
    pub count: usize,
}

/// UI 上展示的检查更新进度或结果状态。
#[derive(Debug, Clone)]
pub(crate) enum UpdateStatus {
    /// 阶段提示（检查中 / 正在解压安装等）。
    Info(String),
    /// 正在下载安装包。
    Progress {
        tag: String,
        downloaded: u64,
        total: Option<u64>,
    },
    /// 当前已是最新版本。
    UpToDate(String),
    /// 检查 / 下载 / 安装出错。
    Failed(String),
}

/// 应用主视图。
pub struct ClipMate {
    pub(crate) store: Store,
    pub(crate) config: Config,

    pub(crate) search: Entity<InputState>,
    _search_sub: Subscription,
    pub(crate) blacklist_input: Entity<InputState>,
    _blacklist_sub: Subscription,

    /// 内存倒排索引（含全部已载入元数据）。
    index: SearchIndex,
    /// 与结果一一对应的行序列。
    rows: Vec<Row>,
    /// 每行高度（f32，便于直接用于渲染）。
    row_h_px: Vec<f32>,
    /// 行高契约，供虚拟列表使用。
    row_sizes: Rc<Vec<Size<Pixels>>>,
    scroll: VirtualListScrollHandle,
    /// 预览内容（长文本 / 富文本）的滚动句柄，供键盘滚动使用。
    preview_scroll: ScrollHandle,

    selected_row: Option<usize>,
    hovered_row: Option<usize>,
    /// 当前处于展开态的条目行（同一时刻最多一个）。
    expanded_row: Option<usize>,
    /// 悬停展开的代数计数，用于丢弃过期的延迟任务。
    hover_gen: u64,
    /// 按住 ⌥ 时预览可交互（接收滚轮 / 键盘），松开即恢复穿透。
    alt_held: bool,
    now_ms: i64,

    /// 图片缩略图缓存（entry id → 已解码 Image）。
    image_cache: RefCell<HashMap<String, Arc<Image>>>,
    /// 展开态长文本/富文本全文缓存（entry id → 内容），避免每帧读库。
    expand_text_cache: RefCell<Option<(String, SharedString)>>,

    /// 捕获线程句柄与事件通道。
    capture: Option<CaptureHandle>,
    capture_rx: Receiver<CaptureEvent>,
    /// 「检查更新」后台线程的事件通道与进行中标志。
    update_tx: Sender<UpdateEvent>,
    update_rx: Receiver<UpdateEvent>,
    updating: bool,
    /// 当前 UI 可见的更新状态横幅 / 卡片状态。
    update_status: Option<UpdateStatus>,
    pub(crate) hotkeys: Option<Hotkeys>,
    tray: Option<Tray>,
    tray_attempted: bool,
    started_at: Instant,

    window_handle: Option<AnyWindowHandle>,
    prev_app: Option<FrontmostApp>,
    /// 当前是否具备合成粘贴按键的系统权限（macOS 辅助功能）。
    pub(crate) paste_trusted: bool,
    /// 用户是否在本轮会话中手动关闭了辅助功能权限提示条。
    paste_banner_dismissed: bool,
    visible: bool,
    total_count: usize,

    pub(crate) mode: ViewMode,
    pub(crate) settings_section: SettingsSection,
    pub(crate) recording_hotkey: bool,
    pub(crate) storage: StorageInfo,
    /// 「关于」浮层是否打开。
    about_open: bool,
}

/// 全局持有主视图的弱引用。
///
/// 快捷键录制需要在**键位绑定解析之前**拿到原始按键，而全局
/// `intercept_keystrokes` 回调只能访问 `App`（拿不到视图实体）。
/// 因此在这里注册一个全局句柄，让拦截器可以回调视图。
pub(crate) struct ClipMateHandle(pub(crate) WeakEntity<ClipMate>);

impl Global for ClipMateHandle {}

impl ClipMate {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        mut store: Store,
        config: Config,
        hotkeys: Option<Hotkeys>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索剪贴板内容")
                .submit_on_enter(true)
        });

        // 搜索文本变化时重算结果。
        let _search_sub = cx.subscribe(
            &search,
            |this, _state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    // 搜索输入会清空悬停/展开状态，避免多条目同时展开。
                    this.hovered_row = None;
                    this.expanded_row = None;
                    this.rebuild_rows(cx);
                    // 输入查询后默认选中第一条，方便回车直接粘贴；
                    // 重新打开面板不触发 Change，因此保持中性无选中。
                    if this.selected_row.is_none()
                        && !this.search.read(cx).value().trim().is_empty()
                    {
                        this.selected_row =
                            this.rows.iter().position(|r| matches!(r, Row::Entry(_)));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.confirm_selected(cx),
                _ => {}
            },
        );

        let blacklist_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入应用名称（如 Chrome、企业微信），按回车添加")
                .submit_on_enter(true)
        });
        let _blacklist_sub = cx.subscribe_in(
            &blacklist_input,
            window,
            |this, _state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_blacklist_input(window, cx);
                }
            },
        );

        // 启动时按保留策略与条数上限做一次清理。
        if let Err(err) = store.purge_older_than_ids(config.retention_days) {
            log_line(&format!("启动时清理过期记录失败: {err:#}"));
        }
        if let Err(err) = store.trim_to_ids(config.max_entries) {
            log_line(&format!("启动时裁剪历史失败: {err:#}"));
        }

        // 启动后台剪贴板捕获线程。
        let (tx, capture_rx) = std::sync::mpsc::channel();
        let capture = CaptureHandle::spawn(CaptureConfig::from_app_config(&config), tx).ok();

        // 检查更新的事件通道（仅在用户主动点「检查更新」时使用）。
        let (update_tx, update_rx) = std::sync::mpsc::channel();

        // 预热内存索引。
        let mut index = SearchIndex::new();
        let metas = store
            .load_recent_metas(INDEX_LOAD_LIMIT)
            .unwrap_or_default();
        index.rebuild(metas);
        let total_count = store.count().unwrap_or(0);

        let mut app = Self {
            store,
            config,
            search,
            _search_sub,
            blacklist_input,
            _blacklist_sub,
            index,
            rows: Vec::new(),
            row_h_px: Vec::new(),
            row_sizes: Rc::new(Vec::new()),
            scroll: VirtualListScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            selected_row: None,
            hovered_row: None,
            expanded_row: None,
            hover_gen: 0,
            alt_held: false,
            now_ms: now_ms(),
            image_cache: RefCell::new(HashMap::new()),
            expand_text_cache: RefCell::new(None),
            capture,
            capture_rx,
            update_tx,
            update_rx,
            updating: false,
            update_status: None,
            hotkeys,
            tray: None,
            tray_attempted: false,
            started_at: Instant::now(),
            window_handle: None,
            prev_app: None,
            paste_trusted: paste::has_paste_permission(),
            paste_banner_dismissed: false,
            visible: false,
            total_count,
            mode: ViewMode::Main,
            settings_section: SettingsSection::General,
            recording_hotkey: false,
            storage: StorageInfo::default(),
            about_open: false,
        };
        app.rebuild_rows(cx);
        app.refresh_storage_info();
        app
    }

    /// 注入窗口句柄（`open_window` 之后才能拿到）。
    pub fn set_window_handle(&mut self, handle: AnyWindowHandle) {
        self.window_handle = Some(handle);
    }

    /// 启动周期性 pump（轮询捕获/热键/托盘事件）。
    pub fn start_pump(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                if this.update(cx, |app, cx| app.pump(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 一次事件轮询。运行在主线程。
    fn pump(&mut self, cx: &mut Context<Self>) {
        // 托盘必须在事件循环运行后才能创建，延迟一小段时间再尝试一次。
        if !self.tray_attempted && self.started_at.elapsed() > Duration::from_millis(600) {
            self.tray_attempted = true;
            match Tray::new() {
                Ok(tray) => self.tray = Some(tray),
                Err(err) => log_line(&format!("创建托盘失败: {err:#}")),
            }
        }

        // 0) 在主线程刷新前台应用名，供捕获线程做敏感过滤与来源标注；
        //    同时持续记住最近一个“非 ClipMate 自身”的外部前台应用，确保无论通过热键、
        //    托盘菜单还是失焦重唤面板，粘贴目标都始终指向真正的外部窗口。
        let current_front = paste::remember_frontmost();
        if let Some(capture) = &self.capture {
            capture.set_frontmost(current_front.as_ref().map(|a| a.name().to_string()));
        }
        if let Some(app) = current_front
            && !app.is_self()
        {
            self.prev_app = Some(app);
        }

        // 实时同步辅助功能权限状态（用户在系统设置授权后无需重启即自动消隐提示条）。
        let trusted = paste::has_paste_permission();
        if trusted != self.paste_trusted {
            self.paste_trusted = trusted;
            if trusted {
                self.paste_banner_dismissed = false;
            }
            cx.notify();
        }

        let mut changed = false;

        // 1) 剪贴板捕获事件。插入/裁剪会改变内存索引下标，先按 id 记住当前选中与展开项。
        let (prev_selected_id, prev_expanded_id) = self.selection_ids();
        let mut captured = false;
        while let Ok(event) = self.capture_rx.try_recv() {
            self.handle_capture(event);
            captured = true;
        }
        if captured {
            self.rebuild_rows_with_ids(prev_selected_id, prev_expanded_id, cx);
            cx.notify();
        }

        // 2) 检查更新线程的事件。
        let mut update_dirty = false;
        while let Ok(event) = self.update_rx.try_recv() {
            update_dirty = true;
            match event {
                UpdateEvent::Info(msg) => {
                    log_line(&format!("[update] {msg}"));
                    self.update_status = Some(UpdateStatus::Info(msg));
                }
                UpdateEvent::Progress {
                    tag,
                    downloaded,
                    total,
                } => {
                    self.update_status = Some(UpdateStatus::Progress {
                        tag,
                        downloaded,
                        total,
                    });
                }
                UpdateEvent::UpToDate(msg) => {
                    log_line(&format!("[update] {msg}"));
                    self.update_status = Some(UpdateStatus::UpToDate(msg));
                }
                UpdateEvent::Failed(msg) => {
                    log_line(&format!("[update] 失败: {msg}"));
                    self.update_status = Some(UpdateStatus::Failed(msg));
                }
                UpdateEvent::Installed => {
                    self.updating = false;
                    self.update_status =
                        Some(UpdateStatus::Info("已安装新版本，正在重启…".to_string()));
                    log_line("[update] 已安装新版本，正在重启…");
                    cx.quit();
                    return;
                }
                UpdateEvent::Finished => self.updating = false,
            }
        }
        if update_dirty {
            cx.notify();
        }

        // 2) 全局热键。
        let toggled = self
            .hotkeys
            .as_ref()
            .map(|h| h.poll_toggle_pressed())
            .unwrap_or(false);
        if toggled {
            self.toggle_panel(cx);
        }

        // 3) 托盘菜单。
        let commands = self
            .tray
            .as_mut()
            .map(|tray| tray.poll())
            .unwrap_or_default();
        for command in commands {
            self.handle_tray(command, cx);
        }

        // 4) 每 30s 刷新一次时间分组边界。
        let now = now_ms();
        if now - self.now_ms > 30_000 {
            self.now_ms = now;
            changed = true;
        }

        if changed {
            self.rebuild_rows(cx);
            cx.notify();
        }
    }

    fn handle_tray(&mut self, command: TrayCommand, cx: &mut Context<Self>) {
        match command {
            TrayCommand::ToggleShow => self.toggle_panel(cx),
            TrayCommand::OpenSettings => self.open_settings(cx),
            TrayCommand::OpenDataDir => open_data_dir(),
            TrayCommand::CheckUpdates => self.check_updates(cx),
            TrayCommand::About => self.open_about(cx),
            TrayCommand::Quit => cx.quit(),
        }
    }

    /// 发起一次「检查更新」（必要时先唤出面板以展示实时进度与错误提示）。
    pub(crate) fn check_updates(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            self.show_panel(cx);
        }
        if self.updating {
            cx.notify();
            return;
        }
        self.updating = true;
        self.update_status = Some(UpdateStatus::Info("正在检查更新…".to_string()));
        update::spawn(self.update_tx.clone());
        cx.notify();
    }

    /// 打开「关于」浮层（必要时先唤出面板）。
    pub(crate) fn open_about(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            self.show_panel(cx);
        }
        self.about_open = true;
        cx.notify();
    }

    /// 关闭「关于」浮层。
    pub(crate) fn close_about(&mut self, cx: &mut Context<Self>) {
        if self.about_open {
            self.about_open = false;
            cx.notify();
        }
    }

    /// 「关于」浮层里的文本按钮。
    fn about_button(
        &self,
        cx: &mut Context<Self>,
        label: &'static str,
        primary: bool,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let cb = Rc::new(on_click);
        let (bg, fg) = if primary {
            (colors.primary, colors.primary_foreground)
        } else {
            (colors.muted, colors.secondary_foreground)
        };
        div()
            .id(label)
            .h(px(30.0))
            .px_4()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .bg(bg)
            .text_sm()
            .text_color(fg)
            .hover(|s| s.opacity(0.9))
            .child(label)
            .on_click(cx.listener(move |this, _e, _w, cx| cb(this, cx)))
            .into_any_element()
    }

    /// macOS 辅助功能权限未开启（或版本更新后 ad-hoc 签名失效）时的顶部提示条。
    fn render_permission_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.paste_trusted || self.paste_banner_dismissed {
            return None;
        }
        let colors = cx.theme().colors;
        let accent = colors.yellow;

        let actions = h_flex()
            .gap_2()
            .flex_shrink_0()
            .items_center()
            .child(
                div()
                    .id("perm-grant")
                    .px_2()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(colors.muted)
                    .border_1()
                    .border_color(colors.border)
                    .text_xs()
                    .text_color(colors.foreground)
                    .hover(|s| s.border_color(colors.primary).text_color(colors.primary))
                    .child("去开启权限")
                    .on_click(cx.listener(|_this, _e, _w, _cx| {
                        paste::request_paste_permission();
                    })),
            )
            .child(
                div()
                    .id("perm-dismiss")
                    .px_1p5()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .hover(|s| s.text_color(colors.foreground))
                    .child("✕")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.paste_banner_dismissed = true;
                        cx.notify();
                    })),
            );

        Some(
            h_flex()
                .w_full()
                .px_4()
                .py_2()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap_2()
                .border_b_1()
                .border_color(colors.border)
                .bg(accent.opacity(0.10))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(accent),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(colors.foreground)
                                .child(
                                    "未获得「辅助功能」权限，选中后仅复制到剪贴板。若刚更新过版本，请在辅助功能列表中用「−」删除并重新添加 ClipMate。",
                                ),
                        ),
                )
                .child(actions)
                .into_any_element(),
        )
    }

    /// 渲染更新进度 / 错误提示条（嵌入主面板、设置页或关于卡片）。
    pub(crate) fn render_update_banner(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self.update_status.as_ref()?.clone();
        let colors = cx.theme().colors;
        let releases_url = "https://github.com/ledkk/ClipMate/releases/latest";

        let (accent, text, ratio, is_failed) = match &status {
            UpdateStatus::Info(msg) => (colors.blue, msg.clone(), None, false),
            UpdateStatus::Progress {
                tag,
                downloaded,
                total,
            } => {
                let (label, pct) = match total {
                    Some(t) if *t > 0 => {
                        let r = (*downloaded as f32 / *t as f32).clamp(0.0, 1.0);
                        (
                            format!(
                                "正在下载 {}… {:.0}% ({} / {})",
                                tag,
                                r * 100.0,
                                format_bytes(*downloaded),
                                format_bytes(*t)
                            ),
                            Some(r),
                        )
                    }
                    _ => (
                        format!("正在下载 {}… ({})", tag, format_bytes(*downloaded)),
                        None,
                    ),
                };
                (colors.blue, label, pct, false)
            }
            UpdateStatus::UpToDate(msg) => (colors.green, msg.clone(), None, false),
            UpdateStatus::Failed(msg) => (colors.red, format!("更新失败：{msg}"), None, true),
        };

        let mut actions = h_flex().gap_2().flex_shrink_0().items_center();
        if is_failed && !self.updating {
            actions = actions
                .child(
                    div()
                        .id(("update-retry", compact as usize))
                        .px_2()
                        .py_0p5()
                        .rounded(px(4.0))
                        .bg(colors.muted)
                        .border_1()
                        .border_color(colors.border)
                        .text_xs()
                        .text_color(colors.foreground)
                        .hover(|s| s.border_color(colors.primary).text_color(colors.primary))
                        .child("重试")
                        .on_click(cx.listener(|this, _e, _w, cx| {
                            this.check_updates(cx);
                        })),
                )
                .child(
                    div()
                        .id(("update-manual", compact as usize))
                        .px_2()
                        .py_0p5()
                        .rounded(px(4.0))
                        .bg(colors.muted)
                        .border_1()
                        .border_color(colors.border)
                        .text_xs()
                        .text_color(colors.foreground)
                        .hover(|s| s.border_color(colors.primary).text_color(colors.primary))
                        .child("手动下载")
                        .on_click(cx.listener(move |_this, _e, _w, _cx| {
                            open_url(releases_url);
                        })),
                );
        }
        if !self.updating {
            actions = actions.child(
                div()
                    .id(("update-dismiss", compact as usize))
                    .px_1p5()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .hover(|s| s.text_color(colors.foreground))
                    .child("✕")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.update_status = None;
                        cx.notify();
                    })),
            );
        }

        let row = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(if is_failed { accent } else { colors.foreground })
                            .child(SharedString::from(text)),
                    ),
            )
            .child(actions);

        let mut container = v_flex().w_full().gap_1p5();
        container = container.child(row);

        if let Some(r) = ratio {
            let bar_total_w: f32 = if compact { 330.0 } else { 420.0 };
            let filled_w = (bar_total_w * r).max(4.0);
            let bar = div()
                .w_full()
                .h(px(4.0))
                .rounded_full()
                .overflow_hidden()
                .bg(colors.border)
                .child(
                    div()
                        .h_full()
                        .w(px(filled_w))
                        .rounded_full()
                        .bg(colors.primary),
                );
            container = container.child(bar);
        }

        let styled = if compact {
            container
                .p_2p5()
                .rounded(px(8.0))
                .border_1()
                .border_color(accent.opacity(0.4))
                .bg(accent.opacity(0.08))
        } else {
            container
                .px_4()
                .py_2()
                .flex_shrink_0()
                .border_b_1()
                .border_color(colors.border)
                .bg(accent.opacity(0.08))
        };

        Some(styled.into_any_element())
    }

    /// 「关于 ClipMate」浮层：半透明遮罩 + 居中的信息卡片。
    fn render_about(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let version = env!("CARGO_PKG_VERSION");
        let repo = "https://github.com/ledkk/ClipMate";
        let check_label = if self.updating {
            "检查中…"
        } else {
            "检查更新"
        };
        let banner = self.render_update_banner(true, cx);

        let mut card = v_flex()
            .id("about-card")
            .w(px(380.0))
            .gap_3()
            .p_5()
            .rounded(px(12.0))
            .bg(colors.background)
            .border_1()
            .border_color(colors.window_border)
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child("ClipMate"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(format!("版本 v{version}"))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child("轻量、隐私优先的跨平台剪贴板历史管理器"),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child(SharedString::from(format!("仓库：{repo}"))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child("许可证：MIT"),
                    ),
            );
        if let Some(banner) = banner {
            card = card.child(banner);
        }
        let card = card
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_end()
                    .child(self.about_button(cx, check_label, false, |this, cx| {
                        this.check_updates(cx);
                    }))
                    .child(self.about_button(cx, "打开仓库", false, |_this, _cx| {
                        open_url(repo);
                    }))
                    .child(self.about_button(cx, "关闭", true, |this, cx| {
                        this.close_about(cx);
                    })),
            )
            // 点击卡片本身不应关闭浮层。
            .on_click(cx.listener(|_this, _e, _w, cx| cx.stop_propagation()));

        div()
            .id("about-scrim")
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::hsla(0.0, 0.0, 0.0, 0.35))
            .on_click(cx.listener(|this, _e, _w, cx| this.close_about(cx)))
            .child(card)
            .into_any_element()
    }

    /// 把一次捕获转换为条目并落库/入索引。
    fn handle_capture(&mut self, event: CaptureEvent) {
        // 应用黑名单：来自这些应用的复制不记录。
        if crate::capture::is_sensitive_app(
            event.source_app.as_deref(),
            &self.config.blacklist_apps,
        ) {
            return;
        }

        let ts = now_ms();
        match event.payload {
            CapturedPayload::Text(text) => {
                if text.trim().is_empty() {
                    return;
                }
                let entry = ClipboardEntry::new_text(text, event.source_app, ts);
                self.insert_entry(entry);
            }
            CapturedPayload::ImagePng(bytes) => {
                let hash = hash_bytes(&bytes);
                let name = match self.store.write_blob(&hash, &bytes) {
                    Ok(name) => name,
                    Err(err) => {
                        log_line(&format!("写入图片 Blob 失败: {err:#}"));
                        return;
                    }
                };
                let entry = ClipboardEntry {
                    id: uuid::Uuid::new_v4().to_string(),
                    content: name,
                    content_type: ContentType::Image,
                    timestamp: ts,
                    pinned: false,
                    source_app: event.source_app,
                    ocr_text: None,
                    hash,
                };
                self.insert_entry(entry);
            }
        }
    }

    /// 插入条目（含去重）并同步内存索引与容量上限。
    fn insert_entry(&mut self, mut entry: ClipboardEntry) {
        // 关闭“去重合并”时，为 hash 加随机后缀以允许重复内容共存。
        if !self.config.dedup {
            entry.hash = format!("{}:{}", entry.hash, uuid::Uuid::new_v4());
        }

        match self.store.insert(&entry) {
            Ok(result) => {
                // 去重命中时使用数据库中既有条目的权威元数据（保留其固定状态、
                // 来源应用与 OCR 文本），避免用新条目覆盖成未固定状态。
                let stored = self.store.get(&result.id).ok().flatten();
                let meta_source = stored.as_ref().unwrap_or(&entry);
                let blob = if meta_source.content_type == ContentType::Image {
                    Some(self.store.blobs_dir().join(&meta_source.content))
                } else {
                    None
                };
                let meta = ClipboardEntryMeta::from_entry(meta_source, blob);
                self.index.insert(meta);
                match self.store.trim_to_ids(self.config.max_entries) {
                    Ok(removed) => self.forget_entries(&removed),
                    Err(err) => log_line(&format!("裁剪历史失败: {err:#}")),
                }
            }
            Err(err) => log_line(&format!("写入条目失败: {err:#}")),
        }
    }

    /// 从内存索引及相关缓存中移除已从数据库删除的条目。
    fn forget_entries(&mut self, ids: &[String]) {
        for id in ids {
            self.index.remove(id);
            self.image_cache.borrow_mut().remove(id);
            let mut cache = self.expand_text_cache.borrow_mut();
            if cache.as_ref().is_some_and(|(cached, _)| cached == id) {
                *cache = None;
            }
        }
    }

    /// 当前选中/展开行对应的条目 id，用于在索引变化后恢复定位。
    fn selection_ids(&self) -> (Option<String>, Option<String>) {
        let id_at = |row: Option<usize>| -> Option<String> {
            let row = row?;
            match self.rows.get(row)? {
                Row::Entry(mi) => self.index.meta_at(*mi).map(|m| m.id.clone()),
                Row::Group(_) => None,
            }
        };
        (id_at(self.selected_row), id_at(self.expanded_row))
    }

    /// 重新计算结果并生成行序列（分组分隔 + 条目）。
    fn rebuild_rows(&mut self, cx: &App) {
        let (selected_id, expanded_id) = self.selection_ids();
        self.rebuild_rows_with_ids(selected_id, expanded_id, cx);
    }

    /// 按条目 id 保留选中/展开状态并重建行序列。
    fn rebuild_rows_with_ids(
        &mut self,
        prev_selected_id: Option<String>,
        prev_expanded_id: Option<String>,
        cx: &App,
    ) {
        let query = self.search.read(cx).value().to_string();
        let trimmed_query = query.trim();
        let result: Vec<usize> = if trimmed_query.is_empty() {
            (0..self.index.len()).collect()
        } else {
            let mut hits = self.index.search(trimmed_query, None, 2000);
            // 内存索引未命中（例如关键字出现在超长文本后半段，或老记录未装入索引）时，
            // 回退到 SQLite 全文 LIKE 搜索，并将补命中的条目装入内存索引。
            if hits.is_empty()
                && let Ok(db_hits) = self.store.search(trimmed_query, 200)
                && !db_hits.is_empty()
            {
                let ids: Vec<String> = db_hits.iter().map(|m| m.id.clone()).collect();
                for meta in db_hits {
                    if !self.index.metas().iter().any(|m| m.id == meta.id) {
                        self.index.insert(meta);
                    }
                }
                for id in ids {
                    if let Some(pos) = self.index.metas().iter().position(|m| m.id == id) {
                        hits.push(pos);
                    }
                }
            }
            hits
        };

        let now = self.now_ms;
        let mut rows = Vec::with_capacity(result.len() + 4);
        let mut current: Option<TimeGroup> = None;

        for mi in result {
            let Some((pinned, timestamp)) = self.index.meta_at(mi).map(|m| (m.pinned, m.timestamp))
            else {
                continue;
            };
            let group = if pinned {
                TimeGroup::Pinned
            } else {
                TimeGroup::of(timestamp, now)
            };
            if current != Some(group) {
                rows.push(Row::Group(group));
                current = Some(group);
            }
            rows.push(Row::Entry(mi));
        }

        let find_id = |rows: &[Row], id: &str| -> Option<usize> {
            rows.iter().position(|row| match row {
                Row::Entry(mi) => self.index.meta_at(*mi).is_some_and(|meta| meta.id == id),
                Row::Group(_) => false,
            })
        };

        // 仅“保留”已有选中项，不再默认选中第一条——保证重新打开时是中性状态。
        let selected_row = prev_selected_id
            .as_deref()
            .and_then(|id| find_id(&rows, id));
        let expanded_row = prev_expanded_id
            .as_deref()
            .and_then(|id| find_id(&rows, id));

        self.rows = rows;
        self.selected_row = selected_row;
        self.expanded_row = expanded_row;
        // 展开项若已不再可展开则收起。
        if let Some(row) = self.expanded_row
            && !self.is_row_expandable(row)
        {
            self.expanded_row = None;
        }

        self.apply_row_sizes();
        self.total_count = self.store.count().unwrap_or(0);
    }

    /// 重算每行高度（展开项更高），并刷新虚拟列表的行高契约。
    fn apply_row_sizes(&mut self) {
        let (_, _, group_h) = row_heights(self.config.density);
        let mut heights: Vec<f32> = Vec::with_capacity(self.rows.len());
        for (i, row) in self.rows.iter().enumerate() {
            match row {
                Row::Group(_) => heights.push(group_h),
                Row::Entry(mi) => {
                    let meta = self.index.meta_at(*mi);
                    let class = meta.map(|m| m.class).unwrap_or(ContentClass::Text);
                    let base = item_base_height(class, self.config.density);
                    let h = match meta {
                        Some(m) if self.expanded_row == Some(i) && m.is_expandable() => {
                            base + expanded_body_height(m.class)
                        }
                        _ => base,
                    };
                    heights.push(h);
                }
            }
        }
        self.row_h_px = heights;
        let sizes: Vec<Size<Pixels>> = self
            .row_h_px
            .iter()
            .map(|h| size(px(0.0), px(*h)))
            .collect();
        self.row_sizes = Rc::new(sizes);
    }

    /// 某行是否可展开（仅在主面板、且该行是条目行时成立）。
    fn is_row_expandable(&self, index: usize) -> bool {
        match self.rows.get(index) {
            Some(Row::Entry(mi)) => self
                .index
                .meta_at(*mi)
                .map(|m| m.is_expandable())
                .unwrap_or(false),
            _ => false,
        }
    }

    /// 按悬停/选中的目标行同步展开态：目标可展开则展开它，否则收起当前预览。
    ///
    /// 展开会改变行高，进而推动其它行。若被收起的旧展开行在目标行**上方**，
    /// 目标行会被上移；这里用滚动补偿抵消这段位移，让光标下的行保持不动，
    /// 避免“收起 → 目标行移走 → 又重新悬停旧行”的反复横跳。
    fn sync_expanded_to(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.mode != ViewMode::Main {
            return;
        }
        // 目标行需要预览则展开，否则（短文本 / 代码 / 链接）收起旧预览。
        let target = if self.is_row_expandable(index) {
            Some(index)
        } else {
            None
        };
        if self.expanded_row == target {
            return;
        }
        let old = self.expanded_row;
        let old_extra = old.and_then(|o| self.row_extra_height(o));
        self.expanded_row = target;
        // 切换条目时重置预览滚动位置。
        self.preview_scroll.set_offset(point(px(0.0), px(0.0)));
        self.apply_row_sizes();
        // 旧展开行在目标行上方：收起使其上移 `old_extra`，回滚等量滚动量。
        if let Some(o) = old
            && o < index
            && let Some(extra) = old_extra
        {
            self.nudge_scroll(-extra);
        }
        cx.notify();
    }

    /// 某行展开时相对缩略态多出的高度；不可展开时为 `None`。
    fn row_extra_height(&self, row: usize) -> Option<f32> {
        match self.rows.get(row) {
            Some(Row::Entry(mi)) => self
                .index
                .meta_at(*mi)
                .filter(|m| m.is_expandable())
                .map(|m| expanded_body_height(m.class)),
            _ => None,
        }
    }

    /// 在当前滚动位置上增加 `delta`（像素），并夹在合法范围内。
    fn nudge_scroll(&self, delta: f32) {
        let offset = self.scroll.offset();
        let max = self.scroll.max_offset();
        let y = (offset.y + px(delta)).clamp(px(0.0), max.y);
        self.scroll.set_offset(point(offset.x, y));
    }

    /// 收起当前展开项（不改动选中）。
    fn collapse_expanded(&mut self, cx: &mut Context<Self>) {
        if self.expanded_row.take().is_some() {
            self.apply_row_sizes();
            cx.notify();
        }
    }

    /// 预览内容当前是否可滚动（按住 ⌥ 且展开项是长文本 / 富文本）。
    fn preview_is_scrollable(&self) -> bool {
        if !self.alt_held {
            return false;
        }
        let Some(row) = self.expanded_row else {
            return false;
        };
        match self.rows.get(row) {
            Some(Row::Entry(mi)) => self
                .index
                .meta_at(*mi)
                .map(|m| matches!(m.class, ContentClass::Text | ContentClass::RichText))
                .unwrap_or(false),
            _ => false,
        }
    }

    /// 滚动预览正文；返回是否实际滚动（不可滚动时返回 `false`，调用方可回退）。
    fn scroll_preview(&self, delta: f32) -> bool {
        if !self.preview_is_scrollable() {
            return false;
        }
        let offset = self.preview_scroll.offset();
        let max = self.preview_scroll.max_offset();
        let y = (offset.y + px(delta)).clamp(px(0.0), max.y);
        self.preview_scroll.set_offset(point(px(0.0), y));
        true
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.mode != ViewMode::Main || self.rows.is_empty() {
            return;
        }
        let len = self.rows.len() as isize;
        // 无选中时：向下从第一条开始，向上从最后一条开始。
        let mut i = match self.selected_row {
            Some(row) => row as isize,
            None => {
                if delta > 0 {
                    -1
                } else {
                    0
                }
            }
        };
        for _ in 0..len {
            i = (i + delta).rem_euclid(len);
            if matches!(self.rows[i as usize], Row::Entry(_)) {
                let row = i as usize;
                self.selected_row = Some(row);
                // 键盘选中立即展开（可展开时）。
                self.expanded_row = if self.is_row_expandable(row) {
                    Some(row)
                } else {
                    None
                };
                self.preview_scroll.set_offset(point(px(0.0), px(0.0)));
                self.apply_row_sizes();
                self.scroll.scroll_to_item(row, ScrollStrategy::Center);
                cx.notify();
                return;
            }
        }
    }

    /// ⌘1~9：粘贴第 n 个条目（0 基）。
    fn paste_nth(&mut self, n: usize, cx: &mut Context<Self>) {
        if self.mode != ViewMode::Main {
            return;
        }
        let row = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Entry(_)))
            .nth(n)
            .map(|(i, _)| i);
        if let Some(row) = row {
            self.selected_row = Some(row);
            self.confirm_selected(cx);
        }
    }

    /// 把选中项写回剪贴板，隐藏面板，并合成 Cmd+V。
    fn confirm_selected(&mut self, cx: &mut Context<Self>) {
        if self.about_open || self.mode != ViewMode::Main {
            return;
        }
        let Some(row) = self.selected_row else { return };
        let mi = match self.rows.get(row) {
            Some(Row::Entry(mi)) => *mi,
            _ => return,
        };
        let Some(meta) = self.index.meta_at(mi).cloned() else {
            return;
        };
        let Ok(Some(entry)) = self.store.get(&meta.id) else {
            return;
        };

        match entry.content_type {
            ContentType::Image => {
                let path = self.store.blobs_dir().join(&entry.content);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        if let Some(capture) = &self.capture {
                            capture.ignore_next_hash(hash_bytes(&bytes));
                        }
                        let image = Image::from_bytes(ImageFormat::Png, bytes);
                        cx.write_to_clipboard(ClipboardItem::new_image(&image));
                    }
                    Err(err) => {
                        log_line(&format!("读取图片失败: {err:#}"));
                        return;
                    }
                }
            }
            _ => {
                if let Some(capture) = &self.capture {
                    capture.ignore_next_hash(storage::hash_content(&entry.content));
                }
                cx.write_to_clipboard(ClipboardItem::new_string(entry.content.clone()));
            }
        }

        // 隐藏面板后把焦点交还此前的前台外部应用并合成粘贴键：
        // 1) 先调用 `cx.hide()` 让 ClipMate 主动退回后台；
        // 2) 在后台线程短暂等待隐藏生效与用户松开回车/快捷键后，显式激活 `prev_app`
        //    （macOS 使用 `ActivateIgnoringOtherApps` 并轮询 `isActive`，Windows 轮询 `SetForegroundWindow`）；
        // 3) 焦点就绪后发送合成的 Cmd+V / Ctrl+V。
        self.visible = false;
        let prev_app = self.prev_app.clone();
        self.paste_trusted = paste::has_paste_permission();
        if !self.paste_trusted {
            // 未获辅助功能授权时已写入系统剪贴板，下次打开面板时重新醒目提示用户授权。
            self.paste_banner_dismissed = false;
            cx.hide();
            log_line("已复制到剪贴板，但缺少辅助功能权限，无法自动粘贴到目标窗口");
            return;
        }
        cx.hide();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            if let Some(app) = &prev_app {
                if paste::restore_frontmost(app) {
                    std::thread::sleep(Duration::from_millis(60));
                } else {
                    log_line(&format!(
                        "未能把焦点还给「{}」，粘贴按键可能投递到其它窗口",
                        app.name()
                    ));
                    std::thread::sleep(Duration::from_millis(80));
                }
            } else {
                std::thread::sleep(Duration::from_millis(100));
            }
            if let Err(err) = paste::simulate_paste() {
                log_line(&format!("模拟粘贴按键失败: {err:#}"));
            }
        });
    }

    fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        // 用真实窗口状态判断：面板“可见但失焦”（用户点了别的应用）时，
        // 按热键应把它重新拉到前台，而不是把它隐藏——否则会出现“第一次按没
        // 反应/把面板藏了、第二次才唤出”的错觉。
        if self.panel_is_active(cx) {
            self.hide_panel(cx);
        } else {
            self.show_panel(cx);
        }
    }

    /// 面板当前是否**可见且为活动（可接收按键）窗口**。
    fn panel_is_active(&self, cx: &mut Context<Self>) -> bool {
        if !self.visible {
            return false;
        }
        let Some(handle) = self.window_handle else {
            return false;
        };
        handle
            .update(cx, |_, window, _| window.is_window_active())
            .unwrap_or(false)
    }

    pub fn show_panel(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        // 在成为前台应用之前记住外部目标窗口（若当前前台已是 ClipMate 自身，则保留上次记录的外部窗口）。
        if let Some(ext) = paste::remember_external_frontmost() {
            self.prev_app = Some(ext);
        }
        self.paste_trusted = paste::has_paste_permission();
        self.now_ms = now_ms();
        self.mode = ViewMode::Main;
        // 重新打开时回到中性状态：不保留上次的选中/悬停/展开。
        self.about_open = false;
        self.expanded_row = None;
        self.selected_row = None;
        self.hovered_row = None;
        // 每次唤出都清空上一次的搜索输入（含输入撤销历史），避免旧查询
        // 继续过滤列表，让面板看起来像是“保留着历史输入记录”。
        self.clear_search_input(cx);
        self.rebuild_rows(cx);

        let focus = self.search.read(cx).focus_handle(cx).clone();
        let handle = self.window_handle;
        // 若此前用 `NSApp hide:` 隐藏过应用，必须先取消隐藏才能重新显示窗口。
        crate::platform::unhide_app();
        cx.activate(true);
        if let Some(handle) = handle {
            let _ = handle.update(cx, move |_, window, cx| {
                window.activate_window();
                window.focus(&focus, cx);
            });
        }
        cx.notify();
    }

    /// 清空搜索框内容及其编辑（撤销）历史。
    ///
    /// `InputState::set_value` 不会派发 `InputEvent::Change`，所以调用方需要
    /// 在之后自行 `rebuild_rows`，否则列表仍会按旧查询过滤。
    fn clear_search_input(&mut self, cx: &mut Context<Self>) {
        let search = self.search.clone();
        if let Some(handle) = self.window_handle {
            let _ = handle.update(cx, move |_, window, cx| {
                search.update(cx, |state, cx| state.set_value("", window, cx));
            });
        }
    }

    /// 供键盘拦截器判断：当前聚焦的输入框（搜索框或设置页输入框）是否该按“输入框”语义处理按键。
    pub(crate) fn search_key_state(&self, window: &Window, cx: &App) -> SearchKeyState {
        if self.mode == ViewMode::Main
            && !self.about_open
            && self.search.read(cx).focus_handle(cx).is_focused(window)
        {
            return SearchKeyState {
                editing: true,
                has_text: !self.search.read(cx).value().is_empty(),
            };
        }
        if self.mode == ViewMode::Settings
            && self
                .blacklist_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return SearchKeyState {
                editing: true,
                has_text: !self.blacklist_input.read(cx).value().is_empty(),
            };
        }
        SearchKeyState::default()
    }

    /// 清空当前聚焦输入框的内容；返回清空前输入框是否有内容。
    ///
    /// `Esc` 在输入框有内容时用它“先清空、再退出”，避免直接丢掉面板或设置页。
    /// 调用方直接传入 `Window`：按键拦截器把事件送到这里时，窗口正处在
    /// 按键分发过程中，不能再走一次窗口更新。
    pub(crate) fn clear_search_text(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.mode == ViewMode::Settings
            && self
                .blacklist_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            if self.blacklist_input.read(cx).value().is_empty() {
                return false;
            }
            let input = self.blacklist_input.clone();
            input.update(cx, |state, cx| state.set_value("", window, cx));
            cx.notify();
            return true;
        }
        if self.search.read(cx).value().is_empty() {
            return false;
        }
        let search = self.search.clone();
        search.update(cx, |state, cx| state.set_value("", window, cx));
        self.expanded_row = None;
        self.selected_row = None;
        self.hovered_row = None;
        self.rebuild_rows(cx);
        cx.notify();
        true
    }

    fn hide_panel(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.recording_hotkey = false;
        self.about_open = false;
        cx.hide();
    }

    /// 打开设置页。
    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(ext) = paste::remember_external_frontmost() {
            self.prev_app = Some(ext);
        }
        self.paste_trusted = paste::has_paste_permission();
        self.visible = true;
        self.about_open = false;
        self.refresh_storage_info();
        self.mode = ViewMode::Settings;
        self.recording_hotkey = false;
        let handle = self.window_handle;
        crate::platform::unhide_app();
        cx.activate(true);
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
        cx.notify();
    }

    /// 从设置页返回主面板。
    pub(crate) fn back_to_main(&mut self, cx: &mut Context<Self>) {
        self.mode = ViewMode::Main;
        self.recording_hotkey = false;
        let focus = self.search.read(cx).focus_handle(cx).clone();
        if let Some(handle) = self.window_handle {
            let _ = handle.update(cx, move |_, window, cx| {
                window.focus(&focus, cx);
            });
        }
        cx.notify();
    }

    /// 保存设置并应用副作用（主题、窗口尺寸、捕获线程、保留策略）。
    pub(crate) fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let _ = self.config.save();

        theme::apply(&self.config, None, cx);
        crate::platform::apply_autostart(self.config.autostart);

        let target = size(px(self.config.panel_width), px(self.config.panel_height));
        if let Some(handle) = self.window_handle {
            let _ = handle.update(cx, move |_, window, _| window.resize(target));
        }

        self.restart_capture();
        let (prev_selected_id, prev_expanded_id) = self.selection_ids();
        let mut removed = Vec::new();
        match self.store.purge_older_than_ids(self.config.retention_days) {
            Ok(ids) => removed.extend(ids),
            Err(err) => log_line(&format!("清理过期记录失败: {err:#}")),
        }
        match self.store.trim_to_ids(self.config.max_entries) {
            Ok(ids) => removed.extend(ids),
            Err(err) => log_line(&format!("裁剪历史失败: {err:#}")),
        }
        self.forget_entries(&removed);
        self.refresh_storage_info();
        self.rebuild_rows_with_ids(prev_selected_id, prev_expanded_id, cx);
        cx.notify();
    }

    /// 用最新配置重启捕获线程（用于让内容类型开关立即生效）。
    fn restart_capture(&mut self) {
        if let Some(old) = self.capture.take() {
            drop(old);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        match CaptureHandle::spawn(CaptureConfig::from_app_config(&self.config), tx) {
            Ok(handle) => {
                self.capture = Some(handle);
                self.capture_rx = rx;
            }
            Err(err) => log_line(&format!("重启捕获线程失败: {err:#}")),
        }
    }

    /// 从存储重新载入内存索引（导入后调用）。
    pub(crate) fn reload_index(&mut self, cx: &mut Context<Self>) {
        let metas = self
            .store
            .load_recent_metas(INDEX_LOAD_LIMIT)
            .unwrap_or_default();
        self.index.rebuild(metas);
        self.image_cache.borrow_mut().clear();
        *self.expand_text_cache.borrow_mut() = None;
        self.selected_row = None;
        self.expanded_row = None;
        self.refresh_storage_info();
        self.rebuild_rows(cx);
        cx.notify();
    }

    /// 重新统计存储信息（数据库大小、图片缓存大小等）。
    pub(crate) fn refresh_storage_info(&mut self) {
        let db_path = storage::db_path().ok();
        let db_bytes = db_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0);

        let blobs = self.store.blobs_dir().to_path_buf();
        let mut blob_bytes = 0u64;
        let mut blob_count = 0usize;
        if let Ok(entries) = std::fs::read_dir(&blobs) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                {
                    blob_bytes += meta.len();
                    blob_count += 1;
                }
            }
        }

        self.storage = StorageInfo {
            db_path: db_path
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            db_bytes,
            blob_bytes,
            blob_count,
            count: self.store.count().unwrap_or(0),
        };
    }

    /// 读取并缓存图片缩略图（PNG 字节）。
    fn image_for(&self, meta: &ClipboardEntryMeta) -> Option<Arc<Image>> {
        if let Some(img) = self.image_cache.borrow().get(&meta.id) {
            return Some(img.clone());
        }
        let path = meta.blob_path.as_ref()?;
        let bytes = std::fs::read(path).ok()?;
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
        self.image_cache
            .borrow_mut()
            .insert(meta.id.clone(), image.clone());
        Some(image)
    }

    /// 展开态图片的原始尺寸与文件大小。
    fn image_detail(&self, meta: &ClipboardEntryMeta) -> Option<list_item::ImageDetail> {
        let path = meta.blob_path.as_ref()?;
        let bytes = std::fs::metadata(path).ok()?.len();
        let (width, height) = image::image_dimensions(path).ok()?;
        Some(list_item::ImageDetail {
            width,
            height,
            bytes,
        })
    }

    /// 展开态长文本/富文本的全文（带缓存，避免每帧读库）。
    fn expanded_text(&self, meta: &ClipboardEntryMeta) -> Option<SharedString> {
        if let Some((id, text)) = self.expand_text_cache.borrow().as_ref()
            && id == &meta.id
        {
            return Some(text.clone());
        }
        let entry = self.store.get(&meta.id).ok().flatten()?;
        let text = SharedString::from(entry.content);
        *self.expand_text_cache.borrow_mut() = Some((meta.id.clone(), text.clone()));
        Some(text)
    }

    /// 找到某个条目 id 对应的行下标。
    fn row_of_meta(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Entry(mi) => self
                .index
                .meta_at(*mi)
                .map(|meta| meta.id == id)
                .unwrap_or(false),
            Row::Group(_) => false,
        })
    }

    /// 从 `from` 起向后（再向前）找最近的条目行，用于删除后落到相邻项。
    fn nearest_entry_row(&self, from: usize) -> Option<usize> {
        (from..self.rows.len())
            .find(|&i| matches!(self.rows[i], Row::Entry(_)))
            .or_else(|| {
                (0..from.min(self.rows.len()))
                    .rev()
                    .find(|&i| matches!(self.rows[i], Row::Entry(_)))
            })
    }

    /// 当前选中项（若选中行是条目行）。
    fn selected_meta(&self) -> Option<ClipboardEntryMeta> {
        let row = self.selected_row?;
        match self.rows.get(row) {
            Some(Row::Entry(mi)) => self.index.meta_at(*mi).cloned(),
            _ => None,
        }
    }

    // ---- 动作处理器 ----

    fn on_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        // 按住 ⌥ 且预览可滚动时，↑/↓ 用于滚动预览。
        if self.scroll_preview(PREVIEW_LINE_STEP) {
            return;
        }
        self.move_selection(1, cx);
    }

    fn on_select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll_preview(-PREVIEW_LINE_STEP) {
            return;
        }
        self.move_selection(-1, cx);
    }

    fn on_preview_page_up(
        &mut self,
        _: &PreviewScrollPageUp,
        _: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let step = crate::ui::EXPAND_TEXT_BODY_HEIGHT;
        let _ = self.scroll_preview(-step);
    }

    fn on_preview_page_down(
        &mut self,
        _: &PreviewScrollPageDown,
        _: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let step = crate::ui::EXPAND_TEXT_BODY_HEIGHT;
        let _ = self.scroll_preview(step);
    }

    fn on_preview_top(&mut self, _: &PreviewScrollTop, _: &mut Window, _cx: &mut Context<Self>) {
        if self.preview_is_scrollable() {
            self.preview_scroll.set_offset(point(px(0.0), px(0.0)));
        }
    }

    fn on_preview_bottom(
        &mut self,
        _: &PreviewScrollBottom,
        _: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.preview_is_scrollable() {
            let max = self.preview_scroll.max_offset();
            self.preview_scroll.set_offset(point(px(0.0), max.y));
        }
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.confirm_selected(cx);
    }

    fn on_dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            self.close_about(cx);
        } else if self.mode == ViewMode::Settings {
            self.back_to_main(cx);
        } else {
            self.hide_panel(cx);
        }
    }

    fn on_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(cx);
    }

    fn on_toggle_pin(&mut self, _: &TogglePin, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode != ViewMode::Main || self.about_open {
            return;
        }
        let Some(meta) = self.selected_meta() else {
            return;
        };
        let pinned = !meta.pinned;
        let id = meta.id.clone();
        if let Err(err) = self.store.set_pinned(&id, pinned) {
            log_line(&format!("更新固定状态失败: {err:#}"));
            return;
        }
        let (prev_selected_id, prev_expanded_id) = self.selection_ids();
        self.index.set_pinned(&id, pinned);
        // 固定会移动分组，重建后按 id 重新定位选中/展开项。
        self.rebuild_rows_with_ids(prev_selected_id, prev_expanded_id, cx);
        self.selected_row = self.row_of_meta(&id);
        cx.notify();
    }

    fn on_delete_selected(&mut self, _: &DeleteSelected, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode != ViewMode::Main || self.about_open {
            return;
        }
        let Some(meta) = self.selected_meta() else {
            return;
        };
        let old_row = self.selected_row.unwrap_or(0);
        if let Err(err) = self.store.delete(&meta.id) {
            log_line(&format!("删除条目失败: {err:#}"));
            return;
        }
        let (_, prev_expanded_id) = self.selection_ids();
        self.index.remove(&meta.id);
        self.forget_entries(std::slice::from_ref(&meta.id));
        self.rebuild_rows_with_ids(None, prev_expanded_id, cx);
        // 删除后落到相邻条目，方便连续删除。
        self.selected_row = self.nearest_entry_row(old_row);
        cx.notify();
    }

    fn on_clear_history(&mut self, _: &ClearHistory, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode != ViewMode::Main || self.about_open {
            return;
        }
        self.clear_history(false, cx);
    }

    /// 清空历史。`include_pinned = true` 时连固定项一起删除。
    pub(crate) fn clear_history(&mut self, include_pinned: bool, cx: &mut Context<Self>) {
        if let Err(err) = self.store.clear(!include_pinned) {
            log_line(&format!("清空历史失败: {err:#}"));
            return;
        }
        let remaining: Vec<ClipboardEntryMeta> = self
            .index
            .metas()
            .iter()
            .filter(|m| m.pinned && !include_pinned)
            .cloned()
            .collect();
        self.index.rebuild(remaining);
        self.image_cache.borrow_mut().clear();
        *self.expand_text_cache.borrow_mut() = None;
        self.selected_row = None;
        self.expanded_row = None;
        self.refresh_storage_info();
        self.rebuild_rows(cx);
        cx.notify();
    }

    fn render_row(
        &mut self,
        index: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(index) else {
            return div().into_any_element();
        };
        let height = self.row_h_px.get(index).copied().unwrap_or(52.0);
        match row {
            Row::Group(group) => list_item::group_row(*group, height, cx).into_any_element(),
            Row::Entry(mi) => {
                let mi = *mi;
                let Some(meta) = self.index.meta_at(mi).cloned() else {
                    return div().into_any_element();
                };
                let selected = self.selected_row == Some(index);
                let hovered = self.hovered_row == Some(index);
                let expanded = self.expanded_row == Some(index) && meta.is_expandable();
                let compact_height = item_base_height(meta.class, self.config.density);
                let image = if matches!(meta.class, ContentClass::Image) {
                    self.image_for(&meta)
                } else {
                    None
                };
                let image_detail = if expanded && matches!(meta.class, ContentClass::Image) {
                    self.image_detail(&meta)
                } else {
                    None
                };
                let expand_text = if expanded
                    && matches!(meta.class, ContentClass::Text | ContentClass::RichText)
                {
                    self.expanded_text(&meta)
                } else {
                    None
                };
                let show_source = self.config.show_source;
                let interactive = self.alt_held;

                list_item::entry_row(
                    &meta,
                    selected,
                    hovered,
                    expanded,
                    compact_height,
                    height,
                    image,
                    image_detail,
                    expand_text,
                    interactive,
                    &self.preview_scroll,
                    show_source,
                    cx,
                )
                .id(("clipmate-row", index))
                .on_hover(cx.listener(move |this, hovered, _window, cx| {
                    if *hovered {
                        this.hovered_row = Some(index);
                        // 延迟 180ms 后展开；用代数计数丢弃过期的延迟任务。
                        this.hover_gen = this.hover_gen.wrapping_add(1);
                        let token = this.hover_gen;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(HOVER_EXPAND_DELAY).await;
                            let _ = this.update(cx, |this, cx| {
                                if this.hover_gen == token && this.hovered_row == Some(index) {
                                    this.sync_expanded_to(index, cx);
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                        return;
                    }
                    // 只清除“正是本行”的悬停标记；立即收起/展开统一由目标行的
                    // 延迟逻辑处理，行与行之间移动不会触发列表重排。
                    if this.hovered_row == Some(index) {
                        this.hovered_row = None;
                        // 延迟后若仍未悬停到任何条目（例如停在分组分隔行或空隙），
                        // 则收起预览。若期间进入了别的行，代数计数会取消这次收起。
                        let token = this.hover_gen;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(HOVER_EXPAND_DELAY).await;
                            let _ = this.update(cx, |this, cx| {
                                if this.hover_gen == token && this.hovered_row.is_none() {
                                    this.collapse_expanded(cx);
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                    }
                }))
                // 右键先选中并按目标行同步展开态，再弹出菜单。
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _event, _window, cx| {
                        this.selected_row = Some(index);
                        this.sync_expanded_to(index, cx);
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.selected_row = Some(index);
                    this.confirm_selected(cx);
                }))
                .context_menu(|menu, _window, _cx| {
                    menu.menu("固定 / 取消固定", Box::new(TogglePin))
                        .separator()
                        .menu("删除", Box::new(DeleteSelected))
                        .separator()
                        .menu("清空历史", Box::new(ClearHistory))
                })
                .into_any_element()
            }
        }
    }

    /// 主面板内容（搜索 + 列表 + 状态栏）。
    fn render_main(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;

        let search_bar = h_flex()
            .h(px(SEARCH_BAR_HEIGHT))
            .flex_shrink_0()
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .child(div().text_color(colors.muted_foreground).child("🔍"))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.search)
                        .id("clipmate-search")
                        .appearance(false)
                        .bordered(false)
                        .h(px(34.0))
                        .w_full(),
                ),
            );

        let list_area: AnyElement = if self.rows.is_empty() {
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .child(div().text_2xl().opacity(0.4).child("🔍"))
                .child(div().text_sm().text_color(colors.muted_foreground).child(
                    if self.total_count == 0 {
                        "还没有剪贴板记录"
                    } else {
                        "没有匹配的内容"
                    },
                ))
                .into_any_element()
        } else {
            div()
                .id("clipmate-list-area")
                .flex_1()
                .min_h_0()
                // 光标离开整个列表区域时才收起预览；在行与行之间移动不收起，
                // 避免“收起旧行 → 目标行被顶走 → 又悬停回旧行”的抖动。
                .on_hover(cx.listener(|this, hovered: &bool, _window, cx| {
                    if !*hovered {
                        this.collapse_expanded(cx);
                    }
                }))
                .child(
                    v_virtual_list(
                        cx.entity(),
                        "clipmate-list",
                        self.row_sizes.clone(),
                        move |this: &mut ClipMate, range, window, cx| {
                            range
                                .map(|i| this.render_row(i, window, cx))
                                .collect::<Vec<_>>()
                        },
                    )
                    .track_scroll(&self.scroll),
                )
                .into_any_element()
        };

        // 状态栏：仅右侧记录计数。
        let status_bar = h_flex()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .px_4()
            .justify_end()
            .border_t_1()
            .border_color(colors.border)
            .child(
                div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(format!("{} 条记录", self.total_count))),
            );

        let mut page = v_flex().size_full().child(search_bar);
        if !self.about_open {
            if let Some(banner) = self.render_update_banner(false, cx) {
                page = page.child(banner);
            }
            if let Some(perm_banner) = self.render_permission_banner(cx) {
                page = page.child(perm_banner);
            }
        }
        page.child(list_area).child(status_bar).into_any_element()
    }
}

impl Render for ClipMate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;

        // 以窗口的实时修饰键为准：即使修饰键事件丢失，下一次渲染也会把交互态
        // 纠正回来，避免预览卡在“可交互”状态而拦截/影响列表的鼠标事件。
        self.alt_held = window.modifiers().alt;

        let body: AnyElement = match self.mode {
            ViewMode::Main => self.render_main(cx),
            ViewMode::Settings => self.render_settings(window, cx),
        };

        let mut root = v_flex()
            .id("clipmate-root")
            .key_context("ClipMate")
            .size_full()
            .bg(colors.background)
            .text_color(colors.foreground)
            .rounded(px(CORNER_RADIUS))
            .border_1()
            .border_color(colors.window_border)
            .overflow_hidden()
            .relative()
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_prev))
            .on_action(cx.listener(Self::on_confirm))
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_toggle_pin))
            .on_action(cx.listener(Self::on_delete_selected))
            .on_action(cx.listener(Self::on_clear_history))
            .on_action(cx.listener(Self::on_preview_page_up))
            .on_action(cx.listener(Self::on_preview_page_down))
            .on_action(cx.listener(Self::on_preview_top))
            .on_action(cx.listener(Self::on_preview_bottom))
            // 修饰键变化会改变预览的交互态；重渲染即可（render 读取实时修饰键）。
            .on_modifiers_changed(cx.listener(
                |_this, _event: &ModifiersChangedEvent, _window, cx| {
                    cx.notify();
                },
            ))
            .on_action(cx.listener(|this, _: &QuickPaste1, _w, cx| this.paste_nth(0, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste2, _w, cx| this.paste_nth(1, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste3, _w, cx| this.paste_nth(2, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste4, _w, cx| this.paste_nth(3, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste5, _w, cx| this.paste_nth(4, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste6, _w, cx| this.paste_nth(5, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste7, _w, cx| this.paste_nth(6, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste8, _w, cx| this.paste_nth(7, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste9, _w, cx| this.paste_nth(8, cx)))
            .child(body);

        if self.about_open {
            let about = self.render_about(cx);
            root = root.child(about);
        }
        root
    }
}

/// 当前 Unix 毫秒时间戳。
fn now_ms() -> i64 {
    storage::now_millis()
}

/// 用系统默认浏览器打开 URL。
fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// 在文件管理器中打开数据目录。
fn open_data_dir() {
    if let Ok(dir) = storage::data_dir() {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(&dir).spawn();
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn log_line(msg: &str) {
    eprintln!("[clipmate] {msg}");
}
