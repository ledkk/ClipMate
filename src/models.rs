//! 领域模型：剪贴板条目、内容类型、时间分组。
//!
//! 本模块刻意保持与 UI / 存储层解耦，只依赖标准库与 serde，
//! 因此可以被单元测试直接覆盖，也方便后续做 JSON 导入导出。

use serde::{Deserialize, Serialize};

/// 数据库中 `content_type` 列的取值。
///
/// 注意：`Code` / `Link` 并不是独立的存储类型，它们是 `Text` 在展示层的
/// 细分（见 [`ContentClass`]）。这样既满足数据库 schema，又能驱动 UI 的
/// 左侧色条。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentType {
    Text,
    Image,
    RichText,
    File,
}

impl ContentType {
    /// 序列化到 SQLite 的字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            ContentType::Text => "Text",
            ContentType::Image => "Image",
            ContentType::RichText => "RichText",
            ContentType::File => "File",
        }
    }

    /// 从 SQLite 字符串反序列化，未知值按 `Text` 处理。
    pub fn from_db(s: &str) -> Self {
        match s {
            "Image" => ContentType::Image,
            "RichText" => ContentType::RichText,
            "File" => ContentType::File,
            _ => ContentType::Text,
        }
    }
}

/// 展示层的内容分类，决定列表项左侧 3px 色条的颜色。
///
/// 颜色映射（主题 token 由 UI 层决定）：
/// - `Text`  → 蓝
/// - `Image` → 绿
/// - `Code`  → 紫
/// - `Link`  → 橙
/// - `File` / `RichText` 复用文本色系。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentClass {
    Text,
    Image,
    Code,
    Link,
    RichText,
    File,
}

impl ContentClass {
    /// 筛选栏使用的四个主分类。
    pub const FILTERS: [ContentClass; 4] = [
        ContentClass::Text,
        ContentClass::Image,
        ContentClass::Code,
        ContentClass::Link,
    ];

    /// 根据存储类型与正文内容推断展示分类。
    pub fn detect(content_type: ContentType, content: &str) -> Self {
        match content_type {
            ContentType::Image => ContentClass::Image,
            ContentType::RichText => ContentClass::RichText,
            ContentType::File => ContentClass::File,
            ContentType::Text => {
                if looks_like_url(content) {
                    ContentClass::Link
                } else if looks_like_code(content) {
                    ContentClass::Code
                } else {
                    ContentClass::Text
                }
            }
        }
    }

    /// 该分类是否命中给定的筛选器（`None` 表示“全部”）。
    pub fn matches_filter(self, filter: Option<ContentClass>) -> bool {
        match filter {
            None => true,
            Some(want) => {
                // 代码/链接底层都是 Text，因此“文本”筛选同时包含它们。
                match want {
                    ContentClass::Text => matches!(
                        self,
                        ContentClass::Text | ContentClass::Code | ContentClass::Link
                    ),
                    other => self == other,
                }
            }
        }
    }
}

/// 单行、无空白且带协议（或 www）前缀，判定为链接。
fn looks_like_url(content: &str) -> bool {
    let t = content.trim();
    if t.is_empty() || t.contains('\n') || t.split_whitespace().count() != 1 {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("mailto:")
        || lower.starts_with("www.")
}

/// 一个保守的代码启发式：命中若干代码特征即认为可能是代码。
///
/// 误判成本很低（只影响色条颜色），因此宁可用多信号投票。
fn looks_like_code(content: &str) -> bool {
    let t = content.trim();
    if t.is_empty() {
        return false;
    }

    let mut score: i32 = 0;

    // 关键字 / 语法特征。
    const MARKERS: [&str; 14] = [
        "fn ",
        "def ",
        "class ",
        "import ",
        "use ",
        "const ",
        "let ",
        "var ",
        "function ",
        "=>",
        "#include",
        "public ",
        "private ",
        "return ",
    ];
    for m in MARKERS {
        if t.contains(m) {
            score += 1;
        }
    }

    // 成对括号 / 分号在代码里高频出现。
    if t.contains('{') && t.contains('}') {
        score += 1;
    }
    if t.contains(';') && t.contains('(') {
        score += 1;
    }
    if t.contains("</") && t.contains('>') {
        score += 1;
    }

    // 大量缩进行也倾向于是代码。
    let indented = t
        .lines()
        .filter(|l| l.starts_with("    ") || l.starts_with('\t'))
        .count();
    if indented >= 2 {
        score += 1;
    }

    // 单行短文本即使含 "use "/"let " 也不容易凑够分。
    score >= 2
}

/// 一条完整的剪贴板条目（与 `entries` 表一一对应）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: String,
    /// 文本内容；图片条目中存放的是 blob 相对路径。
    pub content: String,
    pub content_type: ContentType,
    /// Unix 毫秒时间戳。
    pub timestamp: i64,
    pub pinned: bool,
    pub source_app: Option<String>,
    pub ocr_text: Option<String>,
    /// 内容 SHA-256 十六进制摘要，用于去重。
    pub hash: String,
}

impl ClipboardEntry {
    /// 构造文本条目。`source_app` 用于敏感应用过滤与徽标展示。
    pub fn new_text(content: String, source_app: Option<String>, now_ms: i64) -> Self {
        let hash = crate::storage::hash_content(&content);
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            content,
            content_type: ContentType::Text,
            timestamp: now_ms,
            pinned: false,
            source_app,
            ocr_text: None,
            hash,
        }
    }
}

/// 供虚拟列表与 LRU 缓存使用的轻量元数据。
///
/// 不包含完整正文，只保留渲染首屏所需的信息 + 预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntryMeta {
    pub id: String,
    pub preview: String,
    /// 供内存索引使用的可搜索正文快照（容量大于单行展示预览，避免长文本后半段无法搜索）。
    pub search_text: String,
    pub content_type: ContentType,
    pub class: ContentClass,
    pub timestamp: i64,
    pub pinned: bool,
    pub source_app: Option<String>,
    pub hash: String,
    /// 图片条目的 blob 绝对路径（若存在）。
    pub blob_path: Option<std::path::PathBuf>,
    /// 正文字符数，用于“超长文本”边界处理。
    pub char_count: usize,
}

impl ClipboardEntryMeta {
    /// 内存索引单条保留的最大字符数。
    pub const SEARCH_TEXT_CHARS: usize = 4_096;

    /// 从完整条目构造元数据。`blob_path` 由存储层解析后注入。
    pub fn from_entry(entry: &ClipboardEntry, blob_path: Option<std::path::PathBuf>) -> Self {
        // 图片条目的 `content` 是 blob 文件名，不能直接当预览文本；
        // 有 OCR 结果就用它，否则用占位。
        let (preview, search_text) = match entry.content_type {
            ContentType::Image => {
                let ocr = entry.ocr_text.as_deref().filter(|t| !t.trim().is_empty());
                let p = ocr
                    .map(|t| make_preview(t, 200))
                    .unwrap_or_else(|| "图片".to_string());
                let s = ocr
                    .map(|t| make_preview(t, Self::SEARCH_TEXT_CHARS))
                    .unwrap_or_default();
                (p, s)
            }
            _ => (
                make_preview(&entry.content, 400),
                make_preview(&entry.content, Self::SEARCH_TEXT_CHARS),
            ),
        };
        Self {
            id: entry.id.clone(),
            preview,
            search_text,
            content_type: entry.content_type,
            class: ContentClass::detect(entry.content_type, &entry.content),
            timestamp: entry.timestamp,
            pinned: entry.pinned,
            source_app: entry.source_app.clone(),
            hash: entry.hash.clone(),
            blob_path,
            char_count: entry.content.chars().count(),
        }
    }

    /// 用于 UI 单行截断展示的预览文本。
    pub fn display_preview(&self, max_chars: usize) -> String {
        make_preview(&self.preview, max_chars)
    }

    /// 超过该字符数的纯文本才值得展开（短文本保持紧凑）。
    pub const LONG_TEXT_CHARS: usize = 140;

    /// 是否为“长文本”条目。只有纯文本类会据此可展开。
    pub fn is_long_text(&self) -> bool {
        self.class == ContentClass::Text && self.char_count > Self::LONG_TEXT_CHARS
    }

    /// 该条目是否支持展开预览（需求一）。
    ///
    /// 可展开：图片、富文本、长文本。
    /// 保持紧凑：短文本、代码、链接、文件路径。
    pub fn is_expandable(&self) -> bool {
        matches!(self.class, ContentClass::Image | ContentClass::RichText) || self.is_long_text()
    }
}

/// 把任意文本压成单行预览：折叠空白、去掉多余控制字符、按字符截断。
pub fn make_preview(content: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut collapsed = String::with_capacity(content.len());
    let mut last_was_space = false;
    for ch in content.chars() {
        let ch = match ch {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if ch == ' ' {
            if last_was_space {
                continue;
            }
            last_was_space = true;
        } else {
            last_was_space = false;
        }
        collapsed.push(ch);
    }
    let collapsed = collapsed.trim();
    let count = collapsed.chars().count();
    if count <= max_chars {
        return collapsed.to_string();
    }
    let kept: String = collapsed.chars().take(max_chars).collect();
    format!("{}…", kept.trim_end())
}

/// 列表中的时间分组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeGroup {
    /// 固定（置顶）条目，永远排在列表最前。
    Pinned,
    Today,
    Yesterday,
    Earlier,
}

impl TimeGroup {
    /// 分组顺序，供列表渲染时插入分隔行。
    pub const ORDER: [TimeGroup; 4] = [
        TimeGroup::Pinned,
        TimeGroup::Today,
        TimeGroup::Yesterday,
        TimeGroup::Earlier,
    ];

    /// 根据条目时间戳（毫秒）与“现在”进行归类。
    ///
    /// 这里用本地日历天边界，而不是“距今 24 小时”，
    /// 更符合用户对“今天/昨天”的直觉，也能正确处理夏令时切换日。
    pub fn of(timestamp_ms: i64, now_ms: i64) -> Self {
        let Some(ts_date) = local_date(timestamp_ms) else {
            return TimeGroup::Today;
        };
        let Some(now_date) = local_date(now_ms) else {
            return TimeGroup::Today;
        };
        let days = now_date.signed_duration_since(ts_date).num_days();
        if days <= 0 {
            TimeGroup::Today
        } else if days == 1 {
            TimeGroup::Yesterday
        } else {
            TimeGroup::Earlier
        }
    }

    /// 分组在 UI 中对应的语义键（用于主题取色，不直接展示文字）。
    pub fn key(self) -> &'static str {
        match self {
            TimeGroup::Pinned => "pinned",
            TimeGroup::Today => "today",
            TimeGroup::Yesterday => "yesterday",
            TimeGroup::Earlier => "earlier",
        }
    }
}

/// 把 Unix 毫秒时间戳转换为本地时区下的日历日期。
fn local_date(timestamp_ms: i64) -> Option<chrono::NaiveDate> {
    use chrono::{DateTime, Local};
    DateTime::from_timestamp_millis(timestamp_ms).map(|dt| dt.with_timezone(&Local).date_naive())
}

/// 返回给定 Unix 毫秒时间戳所在“本地日”的零点毫秒值。
pub fn local_day_start(timestamp_ms: i64) -> i64 {
    use chrono::{Local, TimeZone};
    let Some(date) = local_date(timestamp_ms) else {
        let secs = timestamp_ms.div_euclid(1000);
        return secs.div_euclid(86_400) * 86_400_000;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return timestamp_ms;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(timestamp_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_urls() {
        assert_eq!(
            ContentClass::detect(ContentType::Text, "https://example.com/a?b=1"),
            ContentClass::Link
        );
        assert_eq!(
            ContentClass::detect(ContentType::Text, "www.example.com"),
            ContentClass::Link
        );
        assert_eq!(
            ContentClass::detect(ContentType::Text, "just some text"),
            ContentClass::Text
        );
    }

    #[test]
    fn detects_code() {
        let snippet = "fn main() {\n    let x = 1;\n    return;\n}";
        assert_eq!(
            ContentClass::detect(ContentType::Text, snippet),
            ContentClass::Code
        );
    }

    #[test]
    fn plain_text_is_not_code() {
        assert_eq!(
            ContentClass::detect(ContentType::Text, "Hello world, how are you?"),
            ContentClass::Text
        );
    }

    #[test]
    fn text_filter_includes_code_and_link() {
        assert!(ContentClass::Code.matches_filter(Some(ContentClass::Text)));
        assert!(ContentClass::Link.matches_filter(Some(ContentClass::Text)));
        assert!(!ContentClass::Image.matches_filter(Some(ContentClass::Text)));
        assert!(ContentClass::Image.matches_filter(None));
    }

    #[test]
    fn preview_collapses_whitespace_and_truncates() {
        let p = make_preview("a\n\n b\tc", 100);
        assert_eq!(p, "a b c");
        let p2 = make_preview("abcdef", 3);
        assert_eq!(p2, "abc…");
        // 恰好等于上限时不应追加省略号。
        assert_eq!(make_preview("abc", 3), "abc");
        assert_eq!(make_preview("  abc  ", 3), "abc");
        assert_eq!(make_preview("abc", 0), "");
        // 末尾空白不参与截断计数。
        assert_eq!(make_preview("ab   ", 2), "ab");
    }

    #[test]
    fn time_groups_by_calendar_day() {
        let now = local_day_start(1_700_000_000_000) + 10 * 3_600_000;
        assert_eq!(TimeGroup::of(now, now), TimeGroup::Today);
        assert_eq!(TimeGroup::of(now - 86_400_000, now), TimeGroup::Yesterday);
        assert_eq!(TimeGroup::of(now - 3 * 86_400_000, now), TimeGroup::Earlier);
    }

    #[test]
    fn expandable_predicate_matches_spec() {
        // 短文本：不展开。
        let short = ClipboardEntry::new_text("hello".into(), None, 0);
        assert!(!ClipboardEntryMeta::from_entry(&short, None).is_expandable());

        // 长文本：展开。
        let long = ClipboardEntry::new_text("x".repeat(200), None, 0);
        assert!(ClipboardEntryMeta::from_entry(&long, None).is_expandable());

        // 链接 / 代码：即便较长也保持紧凑。
        let link =
            ClipboardEntry::new_text(format!("https://example.com/{}", "a".repeat(200)), None, 0);
        assert!(!ClipboardEntryMeta::from_entry(&link, None).is_expandable());

        // 图片：展开。
        let image = ClipboardEntry {
            id: "img".into(),
            content: "blob.png".into(),
            content_type: ContentType::Image,
            timestamp: 0,
            pinned: false,
            source_app: None,
            ocr_text: None,
            hash: "h".into(),
        };
        assert!(ClipboardEntryMeta::from_entry(&image, None).is_expandable());
    }
}
