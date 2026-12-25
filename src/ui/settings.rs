//! 设置页面：通用 / 记录 / 隐私 / 快捷键 / 外观 / 数据。
//!
//! 控件（开关、分段选择、步进器、按钮、应用标签）都以轻量 div 组合实现，
//! 视觉与设计原型一致，交互全部落在 `ClipMate` 的状态与 `config` 上。

use std::rc::Rc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Keystroke, ParentElement, SharedString, Styled, Window, div, px,
};

use crate::config::{Config, Density, ThemeChoice};
use crate::storage;
use crate::theme;
use crate::ui::panel::ClipMate;

/// 设置页左侧导航的分区。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsSection {
    General,
    Capture,
    Privacy,
    Hotkey,
    Appearance,
    Data,
}

impl SettingsSection {
    /// (分区, 图标, 名称)
    const ALL: [(SettingsSection, &'static str, &'static str); 6] = [
        (SettingsSection::General, "⚙️", "通用"),
        (SettingsSection::Capture, "📋", "记录"),
        (SettingsSection::Privacy, "🔒", "隐私"),
        (SettingsSection::Hotkey, "⌨️", "快捷键"),
        (SettingsSection::Appearance, "🎨", "外观"),
        (SettingsSection::Data, "💾", "数据"),
    ];
}

impl ClipMate {
    /// 渲染设置页。
    pub(crate) fn render_settings(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;

        // 顶部：返回 + 标题。
        let header = h_flex()
            .h(px(52.0))
            .flex_shrink_0()
            .px_4()
            .gap_3()
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("settings-back")
                    .px_2()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(6.0))
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .hover(|s| s.bg(colors.list_hover).text_color(colors.foreground))
                    .child("← 返回")
                    .on_click(cx.listener(|this, _e, _w, cx| this.back_to_main(cx))),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child("设置"),
            );

        // 左侧导航。
        let mut nav_items = Vec::with_capacity(SettingsSection::ALL.len());
        for (idx, (section, icon, label)) in SettingsSection::ALL.into_iter().enumerate() {
            let active = self.settings_section == section;
            nav_items.push(
                div()
                    .id(("settings-nav", idx))
                    .h(px(34.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.0))
                    .text_sm()
                    .when(active, |d| d.bg(colors.list_active))
                    .text_color(if active {
                        colors.primary
                    } else {
                        colors.muted_foreground
                    })
                    .child(icon)
                    .child(label)
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.settings_section = section;
                        this.recording_hotkey = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let nav = v_flex()
            .w(px(160.0))
            .flex_shrink_0()
            .h_full()
            .p_2()
            .gap_1()
            .border_r_1()
            .border_color(colors.border)
            .children(nav_items);

        // 右侧内容。
        let content: Vec<AnyElement> = match self.settings_section {
            SettingsSection::General => self.section_general(cx),
            SettingsSection::Capture => self.section_capture(cx),
            SettingsSection::Privacy => self.section_privacy(cx),
            SettingsSection::Hotkey => self.section_hotkey(cx),
            SettingsSection::Appearance => self.section_appearance(cx),
            SettingsSection::Data => self.section_data(cx),
        };

        let content_pane = div()
            .id("settings-content")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px_6()
            .py_4()
            .child(v_flex().w_full().gap_1().children(content));

        let mut page = v_flex().size_full().child(header);
        if let Some(banner) = self.render_update_banner(false, cx) {
            page = page.child(banner);
        }
        page.child(h_flex().flex_1().min_h_0().child(nav).child(content_pane))
            .into_any_element()
    }

    // ───────────────────────── 通用 ─────────────────────────

    fn section_general(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let mut out = Vec::new();

        out.push(self.title("启动", false, cx));
        out.push(self.row(
            "开机自启",
            Some("系统启动时自动运行 ClipMate"),
            self.switch(cx, "sw-autostart", self.config.autostart, |this, v, cx| {
                this.config.autostart = v;
                this.apply_settings(cx);
            }),
            cx,
        ));
        out.push(self.row(
            "启动时隐藏窗口",
            Some("仅常驻托盘，不显示主面板"),
            self.switch(
                cx,
                "sw-start-hidden",
                self.config.start_hidden,
                |this, v, cx| {
                    this.config.start_hidden = v;
                    let _ = this.config.save();
                    cx.notify();
                },
            ),
            cx,
        ));

        let lang = self.config.language;
        out.push(
            self.row(
                "界面语言",
                Some("切换应用显示语言"),
                div()
                    .id("lang-cycle")
                    .h(px(28.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .text_xs()
                    .text_color(colors.foreground)
                    .child(lang.label())
                    .child("▾")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.config.language = this.config.language.next();
                        let _ = this.config.save();
                        cx.notify();
                    }))
                    .into_any_element(),
                cx,
            ),
        );

        out.push(self.title("版本与更新", true, cx));
        let version_desc = format!("当前版本 v{}", env!("CARGO_PKG_VERSION"));
        out.push(self.row_dynamic(
            "检查更新",
            Some(version_desc),
            self.button(cx, "检查更新", false, |this, cx| this.check_updates(cx)),
            cx,
        ));
        out
    }

    // ───────────────────────── 记录 ─────────────────────────

    fn section_capture(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        out.push(self.title("历史记录", false, cx));

        let max_entries = self.config.max_entries;
        out.push(self.row(
            "最大历史条数",
            Some("超出后自动删除最旧的非固定记录"),
            self.stepper(
                cx,
                "step-max",
                format!("{max_entries}"),
                move |this, delta, cx| {
                    let next = (this.config.max_entries as i64 + delta as i64 * 50)
                        .clamp(50, 10_000) as usize;
                    this.config.max_entries = next;
                    this.apply_settings(cx);
                },
            ),
            cx,
        ));

        let retention = self.config.retention_days;
        out.push(self.row(
            "保留天数",
            Some("超过天数的记录自动清理，0 表示永久保留"),
            self.stepper(
                cx,
                "step-retention",
                format!("{retention}"),
                move |this, delta, cx| {
                    let next =
                        (this.config.retention_days as i64 + delta as i64 * 5).clamp(0, 365) as u32;
                    this.config.retention_days = next;
                    this.apply_settings(cx);
                },
            ),
            cx,
        ));

        out.push(self.row(
            "去重合并",
            Some("重复内容合并为一条，更新时间戳"),
            self.switch(cx, "sw-dedup", self.config.dedup, |this, v, cx| {
                this.config.dedup = v;
                let _ = this.config.save();
                cx.notify();
            }),
            cx,
        ));

        out.push(self.title("内容类型", true, cx));
        let types = [
            ("记录纯文本", "capture_text", self.config.capture_text),
            ("记录图片", "capture_image", self.config.capture_image),
            (
                "记录富文本",
                "capture_richtext",
                self.config.capture_richtext,
            ),
            ("记录文件路径", "capture_file", self.config.capture_file),
        ];
        for (label, key, checked) in types {
            out.push(self.row(
                label,
                None,
                self.switch(cx, key, checked, move |this, v, cx| {
                    match key {
                        "capture_text" => this.config.capture_text = v,
                        "capture_image" => this.config.capture_image = v,
                        "capture_richtext" => this.config.capture_richtext = v,
                        "capture_file" => this.config.capture_file = v,
                        _ => {}
                    }
                    this.apply_settings(cx);
                }),
                cx,
            ));
        }
        out
    }

    // ───────────────────────── 隐私 ─────────────────────────

    fn section_privacy(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let mut out = Vec::new();

        out.push(self.title("过滤", false, cx));
        #[cfg(target_os = "macos")]
        {
            let trusted = self.paste_trusted;
            let (status_desc, btn_label) = if trusted {
                ("已授权：选中记录后可自动合成 ⌘V 粘贴到目标窗口", "打开设置")
            } else {
                (
                    "未授权（或更新后签名变更失效）：请在系统设置中删除并重新添加 ClipMate",
                    "去开启权限",
                )
            };
            out.push(self.row(
                "辅助功能权限（自动粘贴）",
                Some(status_desc),
                self.button(cx, btn_label, !trusted, |_this, _cx| {
                    crate::paste::request_paste_permission();
                }),
                cx,
            ));
        }
        out.push(self.row(
            "密码管理器过滤",
            Some("自动跳过 1Password / Bitwarden 等来源"),
            self.switch(
                cx,
                "sw-password-filter",
                self.config.password_filter,
                |this, v, cx| {
                    this.config.password_filter = v;
                    this.apply_settings(cx);
                },
            ),
            cx,
        ));

        out.push(self.title("应用黑名单", true, cx));
        out.push(
            div()
                .text_xs()
                .text_color(colors.muted_foreground)
                .mb_1()
                .child("以下应用的剪贴板内容不会被记录")
                .into_any_element(),
        );

        let mut chips = Vec::new();
        for (idx, app) in self.config.blacklist_apps.iter().enumerate() {
            chips.push(self.app_chip(cx, idx, app.clone()));
        }
        out.push(v_flex().w_full().gap_1().children(chips).into_any_element());

        let input_row = h_flex()
            .mt_2()
            .w_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.input)
                    .child(
                        Input::new(&self.blacklist_input)
                            .id("blacklist-input")
                            .appearance(false)
                            .bordered(false)
                            .h(px(24.0))
                            .w_full(),
                    ),
            )
            .child(
                div()
                    .id("add-blacklist")
                    .h(px(28.0))
                    .px_4()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .hover(|s| s.border_color(colors.primary).text_color(colors.primary))
                    .child("+ 添加应用")
                    .on_click(
                        cx.listener(|this, _e, window, cx| this.submit_blacklist_input(window, cx)),
                    ),
            );
        out.push(input_row.into_any_element());
        out
    }

    /// 将黑名单输入框中的文本加入应用黑名单（忽略空白与大小写不敏感重复项）。
    pub(crate) fn submit_blacklist_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.blacklist_input.read(cx).value().to_string();
        let name = raw.trim();
        if name.is_empty() {
            return;
        }
        let lower = name.to_lowercase();
        let exists = self
            .config
            .blacklist_apps
            .iter()
            .any(|a| a.to_lowercase() == lower);
        if !exists {
            self.config.blacklist_apps.push(name.to_string());
        }
        let input = self.blacklist_input.clone();
        input.update(cx, |state, cx| state.set_value("", window, cx));
        if !exists {
            self.apply_settings(cx);
        } else {
            cx.notify();
        }
    }

    // ───────────────────────── 快捷键 ─────────────────────────

    fn section_hotkey(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let mut out = Vec::new();
        out.push(self.title("快捷键配置", false, cx));

        let recording = self.recording_hotkey;
        out.push(
            self.row(
                "唤出主面板",
                Some("点击后按下新的组合键（需含修饰键）"),
                div()
                    .id("hotkey-recorder")
                    .h(px(28.0))
                    .px_4()
                    .min_w(px(120.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if recording {
                        colors.primary
                    } else {
                        colors.border
                    })
                    .bg(colors.muted)
                    .text_xs()
                    .text_color(if recording {
                        colors.primary
                    } else {
                        colors.foreground
                    })
                    .child(if recording {
                        "按下快捷键...".to_string()
                    } else {
                        format_hotkey_display(&self.config.hotkey)
                    })
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.recording_hotkey = !this.recording_hotkey;
                        cx.notify();
                    }))
                    .into_any_element(),
                cx,
            ),
        );

        out.push(self.row(
            "快速粘贴",
            Some("直接粘贴最近第 N 条记录"),
            readonly_hint(cx, quick_paste_hint()),
            cx,
        ));
        out.push(self.row(
            "清空历史",
            Some("一键清空所有非固定记录"),
            readonly_hint(cx, clear_history_hint()),
            cx,
        ));
        out
    }

    // ───────────────────────── 外观 ─────────────────────────

    fn section_appearance(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let mut out = Vec::new();

        out.push(self.title("主题", false, cx));
        let theme_now = self.config.theme;
        out.push(self.row(
            "主题模式",
            Some("跟随系统或手动指定"),
            {
                let options = vec![
                    ("浅色", theme_now == ThemeChoice::Light),
                    ("深色", theme_now == ThemeChoice::Dark),
                    ("跟随系统", theme_now == ThemeChoice::System),
                ];
                self.segmented(cx, "seg-theme", options, |this, idx, cx| {
                    this.config.theme = match idx {
                        0 => ThemeChoice::Light,
                        1 => ThemeChoice::Dark,
                        _ => ThemeChoice::System,
                    };
                    this.apply_settings(cx);
                })
            },
            cx,
        ));

        out.push(self.title("面板尺寸", true, cx));
        let w = self.config.panel_width;
        out.push(self.row(
            "面板宽度",
            None,
            self.stepper(
                cx,
                "step-width",
                format!("{} px", w as i32),
                |this, delta, cx| {
                    this.config.panel_width =
                        (this.config.panel_width + delta as f32 * 20.0).clamp(600.0, 900.0);
                    this.apply_settings(cx);
                },
            ),
            cx,
        ));
        let hgt = self.config.panel_height;
        out.push(self.row(
            "面板高度",
            None,
            self.stepper(
                cx,
                "step-height",
                format!("{} px", hgt as i32),
                |this, delta, cx| {
                    this.config.panel_height =
                        (this.config.panel_height + delta as f32 * 20.0).clamp(400.0, 800.0);
                    this.apply_settings(cx);
                },
            ),
            cx,
        ));

        out.push(self.title("列表", true, cx));
        let density = self.config.density;
        out.push(self.row(
            "列表密度",
            Some("控制列表项的行高与信息密度"),
            {
                let options = vec![
                    ("紧凑", density == Density::Compact),
                    ("标准", density == Density::Normal),
                    ("宽松", density == Density::Comfortable),
                ];
                self.segmented(cx, "seg-density", options, |this, idx, cx| {
                    this.config.density = match idx {
                        0 => Density::Compact,
                        1 => Density::Normal,
                        _ => Density::Comfortable,
                    };
                    this.apply_settings(cx);
                })
            },
            cx,
        ));
        out.push(self.row(
            "显示来源应用",
            Some("在列表项右侧显示来源徽标"),
            self.switch(
                cx,
                "sw-show-source",
                self.config.show_source,
                |this, v, cx| {
                    this.config.show_source = v;
                    let _ = this.config.save();
                    cx.notify();
                },
            ),
            cx,
        ));
        let _ = colors;
        out
    }

    // ───────────────────────── 数据 ─────────────────────────

    fn section_data(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let mut out = Vec::new();

        out.push(self.title("存储信息", false, cx));
        let info = &self.storage;
        let rows = [
            ("数据库路径", shorten_path(&info.db_path)),
            ("数据库大小", human_bytes(info.db_bytes)),
            (
                "图片缓存",
                format!("{} / {} 张", human_bytes(info.blob_bytes), info.blob_count),
            ),
            ("记录总数", format!("{} 条", info.count)),
        ];
        out.push(
            v_flex()
                .w_full()
                .p_4()
                .gap_1()
                .rounded(px(8.0))
                .border_1()
                .border_color(colors.border)
                .bg(colors.muted)
                .children(rows.into_iter().map(|(label, value)| {
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .child(label),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(colors.secondary_foreground)
                                .font_family(cx.theme().mono_font_family.clone())
                                .child(value),
                        )
                        .into_any_element()
                }))
                .into_any_element(),
        );

        out.push(self.title("导入导出", true, cx));
        out.push(self.row(
            "导出数据",
            Some("将历史记录导出到下载目录的 clipmate-export.json"),
            self.button(cx, "导出...", false, |this, cx| this.export_data(cx)),
            cx,
        ));
        out.push(self.row(
            "导入数据",
            Some("从下载目录的 clipmate-import.json 恢复历史记录"),
            self.button(cx, "导入...", false, |this, cx| this.import_data(cx)),
            cx,
        ));

        out.push(self.title("危险操作", true, cx));
        out.push(self.row(
            "清空所有历史",
            Some("删除全部记录，包括已固定的条目"),
            self.button(cx, "清空...", true, |this, cx| {
                this.clear_history(true, cx)
            }),
            cx,
        ));
        out.push(self.row(
            "重置所有设置",
            Some("恢复默认配置，不影响历史记录"),
            self.button(cx, "重置", true, |this, cx| {
                this.config = Config::default();
                this.apply_settings(cx);
                // 配置恢复默认后同步重新注册默认全局热键，避免“界面显示默认、实际仍是旧键”。
                let default_hotkey = this.config.hotkey.clone();
                let _ = this.apply_hotkey(&default_hotkey);
            }),
            cx,
        ));
        out
    }

    // ───────────────────────── 控件 ─────────────────────────

    /// 分区小标题。
    fn title(&self, text: &'static str, spaced: bool, cx: &App) -> AnyElement {
        div()
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(cx.theme().colors.muted_foreground)
            .when(spaced, |d| d.mt_5())
            .mb_1()
            .child(text)
            .into_any_element()
    }

    /// 一行设置：左标签(+描述)，右控件。
    fn row(
        &self,
        name: &'static str,
        desc: Option<&'static str>,
        control: AnyElement,
        cx: &App,
    ) -> AnyElement {
        self.row_dynamic(name, desc.map(str::to_string), control, cx)
    }

    /// 一行设置（支持动态描述文案）。
    fn row_dynamic(
        &self,
        name: &'static str,
        desc: Option<String>,
        control: AnyElement,
        cx: &App,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let mut label = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_sm().text_color(colors.foreground).child(name));
        if let Some(desc) = desc {
            label = label.child(
                div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(desc)),
            );
        }
        h_flex()
            .w_full()
            .justify_between()
            .gap_4()
            .py_3()
            .border_b_1()
            .border_color(colors.border)
            .child(label)
            .child(div().flex_shrink_0().child(control))
            .into_any_element()
    }

    /// 开关控件。
    fn switch(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        checked: bool,
        on_change: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let cb = Rc::new(on_change);
        Switch::new(id)
            .checked(checked)
            .on_change(cx.listener(move |this, value, _window, cx| {
                cb(this, *value, cx);
            }))
            .into_any_element()
    }

    /// 分段选择控件。
    fn segmented(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        options: Vec<(&'static str, bool)>,
        on_select: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let cb = Rc::new(on_select);
        let mut buttons = Vec::with_capacity(options.len());
        for (idx, (label, active)) in options.into_iter().enumerate() {
            let cb = cb.clone();
            buttons.push(
                div()
                    .id((id, idx))
                    .h(px(24.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(5.0))
                    .text_xs()
                    .when(active, |d| d.bg(colors.primary))
                    .text_color(if active {
                        colors.primary_foreground
                    } else {
                        colors.muted_foreground
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _e, _w, cx| cb(this, idx, cx)))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .gap_1()
            .p_1()
            .rounded(px(8.0))
            .bg(colors.muted)
            .children(buttons)
            .into_any_element()
    }

    /// 步进器控件（− 值 +）。`on_step` 收到 +1 / -1。
    fn stepper(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        display: String,
        on_step: impl Fn(&mut Self, i32, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let cb = Rc::new(on_step);

        let cb_minus = cb.clone();
        let minus = div()
            .id((id, 0usize))
            .w(px(26.0))
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(colors.muted)
            .text_sm()
            .text_color(colors.foreground)
            .hover(|s| s.bg(colors.list_hover))
            .child("−")
            .on_click(cx.listener(move |this, _e, _w, cx| cb_minus(this, -1, cx)));

        let cb_plus = cb.clone();
        let plus = div()
            .id((id, 1usize))
            .w(px(26.0))
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(colors.muted)
            .text_sm()
            .text_color(colors.foreground)
            .hover(|s| s.bg(colors.list_hover))
            .child("+")
            .on_click(cx.listener(move |this, _e, _w, cx| cb_plus(this, 1, cx)));

        h_flex()
            .gap_2()
            .child(minus)
            .child(
                div()
                    .min_w(px(64.0))
                    .text_sm()
                    .text_color(colors.foreground)
                    .child(display),
            )
            .child(plus)
            .into_any_element()
    }

    /// 文本按钮。
    fn button(
        &self,
        cx: &mut Context<Self>,
        label: &'static str,
        danger: bool,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let color = if danger {
            colors.red
        } else {
            colors.secondary_foreground
        };
        let cb = Rc::new(on_click);
        div()
            .id(label)
            .h(px(28.0))
            .px_4()
            .flex()
            .items_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.muted)
            .text_xs()
            .text_color(color)
            .hover(|s| s.border_color(color))
            .child(label)
            .on_click(cx.listener(move |this, _e, _w, cx| cb(this, cx)))
            .into_any_element()
    }

    /// 应用黑名单标签。
    fn app_chip(&self, cx: &mut Context<Self>, idx: usize, name: String) -> AnyElement {
        let colors = cx.theme().colors;
        let initial = name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let badge_color = theme::source_color(cx, &name);
        h_flex()
            .w_full()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.muted)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(18.0))
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .bg(badge_color)
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(colors.primary_foreground)
                            .child(SharedString::from(initial)),
                    )
                    .child(div().text_xs().text_color(colors.foreground).child(name)),
            )
            .child(
                div()
                    .id(("chip-remove", idx))
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .hover(|s| s.text_color(colors.red))
                    .child("✕")
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        if idx < this.config.blacklist_apps.len() {
                            this.config.blacklist_apps.remove(idx);
                            this.apply_settings(cx);
                        }
                    })),
            )
            .into_any_element()
    }

    // ───────────────────────── 快捷键录制 ─────────────────────────

    /// 应用一个热键字符串并注册，返回是否成功。
    ///
    /// 复用已存在的 manager（macOS 上不能创建第二个）；只有在初始注册失败
    /// （`hotkeys` 为 `None`）时才新建一个。
    fn apply_hotkey(&mut self, hotkey_str: &str) -> bool {
        use crate::hotkey::Hotkeys;
        use global_hotkey::hotkey::HotKey;
        let Ok(hotkey) = hotkey_str.parse::<HotKey>() else {
            log_line(&format!("热键格式无法解析: {hotkey_str}"));
            return false;
        };
        match &mut self.hotkeys {
            Some(handles) => match handles.set_toggle(hotkey) {
                Ok(()) => true,
                Err(err) => {
                    log_line(&format!("注册新热键失败: {err:#}"));
                    false
                }
            },
            None => match Hotkeys::with_toggle(hotkey) {
                Ok(handles) => {
                    self.hotkeys = Some(handles);
                    true
                }
                Err(err) => {
                    log_line(&format!("注册新热键失败: {err:#}"));
                    false
                }
            },
        }
    }

    /// 导出历史到下载目录的 `clipmate-export.json`。
    pub(crate) fn export_data(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = dirs::download_dir().or_else(|| storage::data_dir().ok()) {
            let path = dir.join("clipmate-export.json");
            match self.store.export_to_json(&path) {
                Ok(n) => log_line(&format!("已导出 {n} 条记录到 {}", path.display())),
                Err(err) => log_line(&format!("导出失败: {err:#}")),
            }
        }
        cx.notify();
    }

    /// 从下载目录的 `clipmate-import.json` 导入历史。
    pub(crate) fn import_data(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = dirs::download_dir().or_else(|| storage::data_dir().ok()) {
            let path = dir.join("clipmate-import.json");
            match self.store.import_from_json(&path) {
                Ok(n) => {
                    let _ = self.store.purge_older_than_ids(self.config.retention_days);
                    let _ = self.store.trim_to_ids(self.config.max_entries);
                    self.refresh_storage_info();
                    self.reload_index(cx);
                    log_line(&format!("已导入 {n} 条记录"));
                }
                Err(err) => log_line(&format!("导入失败: {err:#}")),
            }
        }
        cx.notify();
    }

    /// 尝试把一次原始按键录制为新的全局热键，返回是否成功录制。
    ///
    /// 由全局按键拦截器在**键位绑定解析之前**调用，因此不受搜索框或其它控件
    /// 自身绑定（如 `⌘P`、方向键）影响。
    pub(crate) fn try_record_hotkey(
        &mut self,
        keystroke: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = keystroke.key.to_ascii_lowercase();
        let mods = keystroke.modifiers;
        // 无修饰的 Esc 取消录制。
        if key == "escape" && !mods.platform && !mods.control && !mods.alt && !mods.shift {
            self.recording_hotkey = false;
            cx.notify();
            return false;
        }
        // 纯修饰键无法作为热键主键，等待真正的按键。
        if matches!(
            key.as_str(),
            "shift" | "control" | "alt" | "platform" | "function" | "cmd" | "super" | "meta"
        ) {
            return false;
        }
        let mut parts = Vec::new();
        if mods.platform {
            parts.push("super");
        }
        if mods.control {
            parts.push("control");
        }
        if mods.alt {
            parts.push("alt");
        }
        if mods.shift {
            parts.push("shift");
        }
        if parts.is_empty() {
            return false; // 至少需要一个修饰键
        }
        let Some(code) = key_code_name(&key) else {
            return false;
        };
        parts.push(code.as_str());

        let candidate = parts.join("+");
        let previous = self.config.hotkey.clone();
        self.recording_hotkey = false;
        self.config.hotkey = candidate.clone();
        if self.apply_hotkey(&candidate) {
            let _ = self.config.save();
            cx.notify();
            true
        } else {
            // 注册失败（例如被其它应用占用）：回滚为原热键，避免界面与实际不一致。
            self.config.hotkey = previous;
            cx.notify();
            false
        }
    }
}

fn log_line(msg: &str) {
    eprintln!("[clipmate] {msg}");
}

/// 只读的快捷键提示控件。
fn readonly_hint(cx: &App, text: &'static str) -> AnyElement {
    let colors = cx.theme().colors;
    div()
        .h(px(28.0))
        .px_4()
        .min_w(px(120.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.muted)
        .text_xs()
        .text_color(colors.muted_foreground)
        .font_family(cx.theme().mono_font_family.clone())
        .child(text)
        .into_any_element()
}

/// 快捷粘贴提示（跟随平台主修饰键）。
fn quick_paste_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘ 1-9"
    } else {
        "Ctrl 1-9"
    }
}

/// 清空历史提示（跟随平台主修饰键）。
fn clear_history_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘ ⇧ ⌫"
    } else {
        "Ctrl Shift ⌫"
    }
}

/// 把 `super+shift+KeyV` 显示为平台习惯的按键名。
///
/// macOS 使用符号（⌘ ⇧ V）；Windows / Linux 使用文字（Win Shift V / Ctrl ...）。
fn format_hotkey_display(hotkey: &str) -> String {
    let macos = cfg!(target_os = "macos");
    hotkey
        .split('+')
        .map(|token| match token {
            "super" | "cmd" | "meta" => {
                if macos {
                    "⌘"
                } else {
                    "Win"
                }
            }
            "control" | "ctrl" => {
                if macos {
                    "⌃"
                } else {
                    "Ctrl"
                }
            }
            "alt" | "option" => {
                if macos {
                    "⌥"
                } else {
                    "Alt"
                }
            }
            "shift" => {
                if macos {
                    "⇧"
                } else {
                    "Shift"
                }
            }
            other => other
                .strip_prefix("Key")
                .or_else(|| other.strip_prefix("Digit"))
                .unwrap_or(other),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// GPUI keystroke 的 `key` 转换为 global-hotkey / keyboard-types 的 `Code` 名称。
fn key_code_name(key: &str) -> Option<String> {
    let named = match key {
        "space" => "Space",
        "enter" => "Enter",
        "escape" => "Escape",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "insert" => "Insert",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        _ => {
            if key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic()) {
                return Some(format!("Key{}", key.to_ascii_uppercase()));
            }
            if key.len() == 1 && key.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("Digit{key}"));
            }
            if let Some(num) = key.strip_prefix('f')
                && num.parse::<u8>().is_ok()
                && !num.is_empty()
            {
                return Some(key.to_ascii_uppercase());
            }
            return None;
        }
    };
    Some(named.to_string())
}

/// 人类可读的字节大小。
fn human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// 缩短路径，仅保留末两级（同时兼容 `/` 与 `\` 分隔符）。
fn shorten_path(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 {
        path.to_string()
    } else {
        format!("…/{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_hotkey_for_display() {
        #[cfg(target_os = "macos")]
        {
            assert_eq!(format_hotkey_display("super+shift+KeyV"), "⌘ ⇧ V");
            assert_eq!(format_hotkey_display("super+Digit1"), "⌘ 1");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(format_hotkey_display("super+shift+KeyV"), "Win Shift V");
            assert_eq!(format_hotkey_display("super+Digit1"), "Win 1");
        }
    }

    #[test]
    fn maps_key_codes() {
        assert_eq!(key_code_name("v"), Some("KeyV".to_string()));
        assert_eq!(key_code_name("1"), Some("Digit1".to_string()));
        assert_eq!(key_code_name("space"), Some("Space".to_string()));
        assert_eq!(key_code_name("f5"), Some("F5".to_string()));
        assert_eq!(key_code_name("::"), None);
    }

    #[test]
    fn human_bytes_scales() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(3 * 1024 * 1024), "3.0 MB");
    }
}
