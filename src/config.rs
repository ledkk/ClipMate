//! 应用配置：持久化到 `<data>/ClipMate/config.json`。
//!
//! 与 UI 解耦，方便测试与导入导出。字段与设置页一一对应。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// 主题选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeChoice {
    Light,
    Dark,
    #[default]
    System,
}

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    #[default]
    Zh,
    En,
    Ja,
}

impl Language {
    /// 在设置页循环切换时的下一项。
    pub fn next(self) -> Self {
        match self {
            Language::Zh => Language::En,
            Language::En => Language::Ja,
            Language::Ja => Language::Zh,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Language::Zh => "简体中文",
            Language::En => "English",
            Language::Ja => "日本語",
        }
    }

    /// 切换为某个语言；未知值保持不变。
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "简体中文" => Some(Language::Zh),
            "English" => Some(Language::En),
            "日本語" => Some(Language::Ja),
            _ => None,
        }
    }
}

/// 列表密度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Comfortable,
}

impl Density {
    pub fn label(self) -> &'static str {
        match self {
            Density::Compact => "紧凑",
            Density::Normal => "标准",
            Density::Comfortable => "宽松",
        }
    }
}

/// 应用配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub theme: ThemeChoice,

    // ── 通用 ──
    #[serde(default)]
    pub autostart: bool,
    #[serde(default = "default_true")]
    pub start_hidden: bool,
    #[serde(default)]
    pub language: Language,

    // ── 记录 ──
    #[serde(default = "default_max_entries")]
    pub max_entries: usize,
    /// 保留天数，0 表示永久保留。
    #[serde(default = "default_retention")]
    pub retention_days: u32,
    #[serde(default = "default_true")]
    pub dedup: bool,
    #[serde(default = "default_true")]
    pub capture_text: bool,
    #[serde(default = "default_true")]
    pub capture_image: bool,
    #[serde(default)]
    pub capture_richtext: bool,
    #[serde(default = "default_true")]
    pub capture_file: bool,

    // ── 隐私 ──
    #[serde(default = "default_true")]
    pub password_filter: bool,
    #[serde(default = "crate::capture::default_sensitive_apps")]
    pub sensitive_apps: Vec<String>,
    #[serde(default)]
    pub blacklist_apps: Vec<String>,

    // ── 快捷键 ──
    #[serde(default = "default_hotkey")]
    pub hotkey: String,

    // ── 外观 ──
    #[serde(default = "default_width")]
    pub panel_width: f32,
    #[serde(default = "default_height")]
    pub panel_height: f32,
    #[serde(default)]
    pub density: Density,
    #[serde(default = "default_true")]
    pub show_source: bool,
    /// 是否在 Dock / 程序坞显示图标（macOS）。默认 `false`：纯后台常驻，
    /// 不出现在 Dock 与 Cmd+Tab，仅通过热键/托盘唤出。
    #[serde(default)]
    pub show_in_dock: bool,
}

fn default_true() -> bool {
    true
}

fn default_max_entries() -> usize {
    500
}

fn default_retention() -> u32 {
    30
}

fn default_hotkey() -> String {
    "super+shift+KeyV".to_string()
}

fn default_width() -> f32 {
    760.0
}

fn default_height() -> f32 {
    560.0
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            autostart: false,
            start_hidden: true,
            language: Language::Zh,
            max_entries: default_max_entries(),
            retention_days: default_retention(),
            dedup: true,
            capture_text: true,
            capture_image: true,
            capture_richtext: false,
            capture_file: true,
            password_filter: true,
            sensitive_apps: crate::capture::default_sensitive_apps(),
            blacklist_apps: Vec::new(),
            hotkey: default_hotkey(),
            panel_width: default_width(),
            panel_height: default_height(),
            density: Density::Normal,
            show_source: true,
            show_in_dock: false,
        }
    }
}

impl Config {
    pub fn path() -> Result<PathBuf> {
        Ok(crate::storage::data_dir()?.join("config.json"))
    }

    /// 从默认位置加载；文件不存在或解析失败时回退到默认配置。
    pub fn load() -> Self {
        match Self::path() {
            Ok(p) => Self::load_from(&p).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("读取配置失败: {}", path.display()))?;
        let cfg = serde_json::from_str(&text).context("解析配置 JSON 失败")?;
        Ok(cfg)
    }

    /// 保存到默认位置。
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path()?)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(path, text).with_context(|| format!("写入配置失败: {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("config.json");
        let cfg = Config {
            theme: ThemeChoice::Dark,
            language: Language::En,
            density: Density::Compact,
            blacklist_apps: vec!["Terminal".to_string()],
            ..Config::default()
        };
        cfg.save_to(&path).expect("save");
        let loaded = Config::load_from(&path).expect("load");
        assert_eq!(loaded.theme, ThemeChoice::Dark);
        assert_eq!(loaded.language, Language::En);
        assert_eq!(loaded.density, Density::Compact);
        assert_eq!(loaded.blacklist_apps, vec!["Terminal".to_string()]);
    }

    #[test]
    fn missing_file_falls_back_to_default() {
        let cfg = Config::load_from(Path::new("/nonexistent/clipmate.json"));
        assert!(cfg.is_err());
    }

    #[test]
    fn language_cycles() {
        assert_eq!(Language::Zh.next(), Language::En);
        assert_eq!(Language::Ja.next(), Language::Zh);
    }

    #[test]
    fn defaults_match_prototype() {
        let c = Config::default();
        assert_eq!(c.panel_width, 760.0);
        assert_eq!(c.panel_height, 560.0);
        assert!(c.password_filter);
        assert!(c.dedup);
    }
}
