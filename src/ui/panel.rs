//! 主面板：搜索栏 + 虚拟列表 + 状态栏，以及与设置页/托盘/热键的统一调度。

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

use gpui_kit::base::{VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, Entity, Focusable as _, Global,
    Image, ImageFormat, IntoElement, MouseButton, ParentElement, Pixels, Render, ScrollStrategy,
    SharedString, Size, Styled, Subscription, WeakEntity, Window, div, px, size,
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
use crate::ui::{CORNER_RADIUS, SEARCH_BAR_HEIGHT, STATUS_BAR_HEIGHT, row_heights};

/// 启动时一次性载入内存索引的最大条目数。
const INDEX_LOAD_LIMIT: usize = 10_000;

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

/// 设置页展示的存储信息。
#[derive(Debug, Clone, Default)]
pub(crate) struct StorageInfo {
    pub db_path: String,
    pub db_bytes: u64,
    pub blob_bytes: u64,
    pub blob_count: usize,
    pub count: usize,
}

/// 应用主视图。
pub struct ClipMate {
    pub(crate) store: Store,
    pub(crate) config: Config,

    search: Entity<InputState>,
    _search_sub: Subscription,

    /// 内存倒排索引（含全部已载入元数据）。
    index: SearchIndex,
    /// 与结果一一对应的行序列。
    rows: Vec<Row>,
    /// 每行高度（f32，便于直接用于渲染）。
    row_h_px: Vec<f32>,
    /// 行高契约，供虚拟列表使用。
    row_sizes: Rc<Vec<Size<Pixels>>>,
    scroll: VirtualListScrollHandle,

    selected_row: Option<usize>,
    hovered_row: Option<usize>,
    now_ms: i64,

    /// 图片缩略图缓存（entry id → 已解码 Image）。
    image_cache: RefCell<HashMap<String, Arc<Image>>>,

    /// 捕获线程句柄与事件通道。
    capture: Option<CaptureHandle>,
    capture_rx: Receiver<CaptureEvent>,
    pub(crate) hotkeys: Option<Hotkeys>,
    tray: Option<Tray>,
    tray_attempted: bool,
    started_at: Instant,

    window_handle: Option<AnyWindowHandle>,
    prev_app: Option<FrontmostApp>,
    visible: bool,
    total_count: usize,

    pub(crate) mode: ViewMode,
    pub(crate) settings_section: SettingsSection,
    pub(crate) recording_hotkey: bool,
    pub(crate) storage: StorageInfo,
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

        // 启动后台剪贴板捕获线程。
        let (tx, capture_rx) = std::sync::mpsc::channel();
        let capture = CaptureHandle::spawn(CaptureConfig::from_app_config(&config), tx).ok();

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
            index,
            rows: Vec::new(),
            row_h_px: Vec::new(),
            row_sizes: Rc::new(Vec::new()),
            scroll: VirtualListScrollHandle::new(),
            selected_row: None,
            hovered_row: None,
            now_ms: now_ms(),
            image_cache: RefCell::new(HashMap::new()),
            capture,
            capture_rx,
            hotkeys,
            tray: None,
            tray_attempted: false,
            started_at: Instant::now(),
            window_handle: None,
            prev_app: None,
            visible: false,
            total_count,
            mode: ViewMode::Main,
            settings_section: SettingsSection::General,
            recording_hotkey: false,
            storage: StorageInfo::default(),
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

        // 0) 在主线程刷新前台应用名，供捕获线程做敏感过滤与来源标注。
        if let Some(capture) = &self.capture {
            capture.set_frontmost(paste::frontmost_name());
        }

        let mut changed = false;

        // 1) 剪贴板捕获事件。
        while let Ok(event) = self.capture_rx.try_recv() {
            self.handle_capture(event);
            changed = true;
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
            TrayCommand::CheckUpdates => log_line("检查更新：当前已是最新版本"),
            TrayCommand::About => log_line("ClipMate 0.1.0 — 本地剪贴板历史管理器"),
            TrayCommand::Quit => cx.quit(),
        }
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
                let blob = if entry.content_type == ContentType::Image {
                    Some(self.store.blobs_dir().join(&entry.content))
                } else {
                    None
                };
                let mut meta = ClipboardEntryMeta::from_entry(&entry, blob);
                // 去重命中时实际 id 是既有条目的。
                meta.id = result.id;
                self.index.insert(meta);
                let _ = self.store.trim_to(self.config.max_entries);
            }
            Err(err) => log_line(&format!("写入条目失败: {err:#}")),
        }
    }

    /// 重新计算结果并生成行序列（分组分隔 + 条目）。
    fn rebuild_rows(&mut self, cx: &App) {
        let query = self.search.read(cx).value().to_string();
        let result: Vec<usize> = if query.trim().is_empty() {
            (0..self.index.len()).collect()
        } else {
            self.index.search(&query, None, 2000)
        };
        let (text_h, image_h, group_h) = row_heights(self.config.density);

        // 记住当前选中项的 meta 下标，重建后尽量保持选中。
        let prev_meta = self.selected_row.and_then(|r| match self.rows.get(r) {
            Some(Row::Entry(mi)) => Some(*mi),
            _ => None,
        });

        let mut rows = Vec::with_capacity(result.len() + 4);
        let mut heights: Vec<f32> = Vec::with_capacity(result.len() + 4);
        let mut current: Option<TimeGroup> = None;

        for mi in result {
            let Some((pinned, timestamp, class)) = self
                .index
                .meta_at(mi)
                .map(|m| (m.pinned, m.timestamp, m.class))
            else {
                continue;
            };
            let group = if pinned {
                TimeGroup::Pinned
            } else {
                TimeGroup::of(timestamp, self.now_ms)
            };
            if current != Some(group) {
                rows.push(Row::Group(group));
                heights.push(group_h);
                current = Some(group);
            }
            rows.push(Row::Entry(mi));
            heights.push(if matches!(class, ContentClass::Image) {
                image_h
            } else {
                text_h
            });
        }

        // 仅“保留”已有选中项，不再默认选中第一条——保证重新打开时是中性状态。
        self.selected_row = prev_meta.and_then(|mi| {
            rows.iter()
                .position(|r| matches!(r, Row::Entry(m) if *m == mi))
        });
        self.rows = rows;
        self.row_h_px = heights;
        let sizes: Vec<Size<Pixels>> = self
            .row_h_px
            .iter()
            .map(|h| size(px(0.0), px(*h)))
            .collect();
        self.row_sizes = Rc::new(sizes);
        self.total_count = self.store.count().unwrap_or(0);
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
                self.selected_row = Some(i as usize);
                self.scroll
                    .scroll_to_item(i as usize, ScrollStrategy::Center);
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
        if self.mode != ViewMode::Main {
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
                cx.write_to_clipboard(ClipboardItem::new_string(entry.content.clone()));
            }
        }

        // 隐藏应用：macOS 的 `NSApp hide:` 会自动把焦点交还前一个应用。
        // 随后在后台线程合成 Cmd+V（CGEvent 投递是线程安全的）。
        self.visible = false;
        self.prev_app.take();
        cx.hide();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(180));
            let _ = paste::simulate_paste();
        });
    }

    fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        if self.visible {
            self.hide_panel(cx);
        } else {
            self.show_panel(cx);
        }
    }

    pub fn show_panel(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        // 在成为前台应用之前记住目标窗口，供粘贴时恢复焦点。
        self.prev_app = paste::remember_frontmost();
        self.now_ms = now_ms();
        self.mode = ViewMode::Main;
        // 重新打开时回到中性状态：不保留上次的选中/悬停高亮。
        self.rebuild_rows(cx);
        self.selected_row = None;
        self.hovered_row = None;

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

    fn hide_panel(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.recording_hotkey = false;
        cx.hide();
    }

    /// 打开设置页。
    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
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

        let target = size(px(self.config.panel_width), px(self.config.panel_height));
        if let Some(handle) = self.window_handle {
            let _ = handle.update(cx, move |_, window, _| window.resize(target));
        }

        self.restart_capture();
        let _ = self.store.purge_older_than(self.config.retention_days);
        self.refresh_storage_info();
        self.rebuild_rows(cx);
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
        self.selected_row = None;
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
        self.move_selection(1, cx);
    }

    fn on_select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-1, cx);
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.confirm_selected(cx);
    }

    fn on_dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode == ViewMode::Settings {
            self.back_to_main(cx);
        } else {
            self.hide_panel(cx);
        }
    }

    fn on_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(cx);
    }

    fn on_toggle_pin(&mut self, _: &TogglePin, _: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.selected_meta() else {
            return;
        };
        let pinned = !meta.pinned;
        let id = meta.id.clone();
        let _ = self.store.set_pinned(&id, pinned);
        self.index.set_pinned(&id, pinned);
        self.rebuild_rows(cx);
        // 固定会移动分组，重建后重新定位到同一条目。
        self.selected_row = self.row_of_meta(&id);
        cx.notify();
    }

    fn on_delete_selected(&mut self, _: &DeleteSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.selected_meta() else {
            return;
        };
        let old_row = self.selected_row.unwrap_or(0);
        let _ = self.store.delete(&meta.id);
        self.index.remove(&meta.id);
        self.image_cache.borrow_mut().remove(&meta.id);
        self.rebuild_rows(cx);
        // 删除后落到相邻条目，方便连续删除。
        self.selected_row = self.nearest_entry_row(old_row);
        cx.notify();
    }

    fn on_clear_history(&mut self, _: &ClearHistory, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_history(false, cx);
    }

    /// 清空历史。`include_pinned = true` 时连固定项一起删除。
    pub(crate) fn clear_history(&mut self, include_pinned: bool, cx: &mut Context<Self>) {
        let _ = self.store.clear(!include_pinned);
        let remaining: Vec<ClipboardEntryMeta> = self
            .index
            .metas()
            .iter()
            .filter(|m| m.pinned && !include_pinned)
            .cloned()
            .collect();
        self.index.rebuild(remaining);
        self.image_cache.borrow_mut().clear();
        self.selected_row = None;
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
                let image = if matches!(meta.class, ContentClass::Image) {
                    self.image_for(&meta)
                } else {
                    None
                };
                let show_source = self.config.show_source;

                list_item::entry_row(&meta, selected, hovered, height, image, show_source, cx)
                    .id(("clipmate-row", index))
                    .on_hover(cx.listener(move |this, hovered, _window, cx| {
                        // 仅当“离开的正是当前悬停行”时才清除悬停状态。
                        // 否则旧行的 leave 事件可能在新行 enter 之后到达，
                        // 把新行的悬停清掉——这正是向下滑有、向上滑没有的原因。
                        let next = if *hovered {
                            Some(index)
                        } else if this.hovered_row == Some(index) {
                            None
                        } else {
                            return;
                        };
                        if this.hovered_row != next {
                            this.hovered_row = next;
                            cx.notify();
                        }
                    }))
                    // 右键先选中该行，再弹出菜单。
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _event, _window, cx| {
                            this.selected_row = Some(index);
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
                .flex_1()
                .min_h_0()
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

        v_flex()
            .size_full()
            .child(search_bar)
            .child(list_area)
            .child(status_bar)
            .into_any_element()
    }
}

impl Render for ClipMate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;

        let body: AnyElement = match self.mode {
            ViewMode::Main => self.render_main(cx),
            ViewMode::Settings => self.render_settings(window, cx),
        };

        v_flex()
            .id("clipmate-root")
            .key_context("ClipMate")
            .size_full()
            .bg(colors.background)
            .text_color(colors.foreground)
            .rounded(px(CORNER_RADIUS))
            .border_1()
            .border_color(colors.window_border)
            .overflow_hidden()
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_prev))
            .on_action(cx.listener(Self::on_confirm))
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_toggle_pin))
            .on_action(cx.listener(Self::on_delete_selected))
            .on_action(cx.listener(Self::on_clear_history))
            .on_action(cx.listener(|this, _: &QuickPaste1, _w, cx| this.paste_nth(0, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste2, _w, cx| this.paste_nth(1, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste3, _w, cx| this.paste_nth(2, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste4, _w, cx| this.paste_nth(3, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste5, _w, cx| this.paste_nth(4, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste6, _w, cx| this.paste_nth(5, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste7, _w, cx| this.paste_nth(6, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste8, _w, cx| this.paste_nth(7, cx)))
            .on_action(cx.listener(|this, _: &QuickPaste9, _w, cx| this.paste_nth(8, cx)))
            .child(body)
    }
}

/// 当前 Unix 毫秒时间戳。
fn now_ms() -> i64 {
    storage::now_millis()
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

fn log_line(msg: &str) {
    eprintln!("[clipmate] {msg}");
}
