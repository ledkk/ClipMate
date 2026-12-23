//! 内存倒排索引 + 模糊搜索。
//!
//! 目标：十万级条目下搜索 < 30ms（纯内存、无分配热点）。
//!
//! 策略：
//! - 每条元数据保存一份小写、截断后的可搜索文本；
//! - 建立 `token -> [entry_index]` 倒排表，token 为按非字母数字切分后的词；
//! - 查询词精确命中走 posting list；前缀命中在排序好的 token 集合上做范围扫描；
//! - 多个词取交集；交集为空时对单个查询词做子序列模糊回退。
//! - 固定项获得巨大加分，其次按时间倒序。

use std::collections::{BTreeSet, HashMap};

use crate::models::{ClipboardEntryMeta, ContentClass};

/// 可搜索文本的最大字符数（超过部分回退到 SQLite 全文 LIKE 搜索，控制常驻内存）。
const MAX_INDEX_CHARS: usize = ClipboardEntryMeta::SEARCH_TEXT_CHARS;

/// 倒排索引。
pub struct SearchIndex {
    metas: Vec<ClipboardEntryMeta>,
    /// 与小写搜索文本一一对应。
    texts: Vec<String>,
    /// token -> 升序的条目下标。
    tokens: HashMap<String, Vec<u32>>,
    /// 所有 token，用于前缀范围扫描。
    token_set: BTreeSet<String>,
}

impl Default for SearchIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchIndex {
    pub fn new() -> Self {
        Self {
            metas: Vec::new(),
            texts: Vec::new(),
            tokens: HashMap::new(),
            token_set: BTreeSet::new(),
        }
    }

    /// 用一批元数据整体重建索引（启动时或清空后调用）。
    pub fn rebuild(&mut self, metas: Vec<ClipboardEntryMeta>) {
        self.metas = metas;
        self.texts.clear();
        self.tokens.clear();
        self.token_set.clear();
        for (i, meta) in self.metas.iter().enumerate() {
            let text = searchable_text(meta);
            for token in tokenize(&text) {
                self.tokens.entry(token.clone()).or_default().push(i as u32);
                self.token_set.insert(token);
            }
            self.texts.push(text);
        }
    }

    /// 增量插入一条，并保持“固定优先 + 时间倒序”的列表顺序。
    pub fn insert(&mut self, meta: ClipboardEntryMeta) {
        // 若已存在同 id，先移除旧副本。
        if let Some(pos) = self.metas.iter().position(|m| m.id == meta.id) {
            self.metas.remove(pos);
            self.texts.remove(pos);
        }
        self.metas.push(meta);
        self.resort();
    }

    /// 更新某条的固定状态，并重新按“固定优先 + 时间倒序”排序。
    pub fn set_pinned(&mut self, id: &str, pinned: bool) {
        if let Some(meta) = self.metas.iter_mut().find(|m| m.id == id) {
            meta.pinned = pinned;
        }
        self.resort();
    }

    /// 按固定优先、其次时间倒序重新排序并重建 token 位置。
    fn resort(&mut self) {
        self.metas.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.timestamp.cmp(&a.timestamp))
        });
        self.texts = self.metas.iter().map(searchable_text).collect();
        self.reindex_token_positions();
    }

    /// 清空索引。
    pub fn clear(&mut self) {
        self.metas.clear();
        self.texts.clear();
        self.tokens.clear();
        self.token_set.clear();
    }

    /// 删除某条。
    pub fn remove(&mut self, id: &str) {
        if let Some(pos) = self.metas.iter().position(|m| m.id == id) {
            self.remove_at(pos);
        }
    }

    fn remove_at(&mut self, pos: usize) {
        self.metas.remove(pos);
        self.texts.remove(pos);
        self.reindex_token_positions();
    }

    /// 位置变化后重建 token 列表（条目量级不大，重建成本可接受）。
    fn reindex_token_positions(&mut self) {
        self.tokens.clear();
        self.token_set.clear();
        for (i, text) in self.texts.iter().enumerate() {
            for token in tokenize(text) {
                self.tokens.entry(token.clone()).or_default().push(i as u32);
                self.token_set.insert(token);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.metas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.metas.is_empty()
    }

    pub fn metas(&self) -> &[ClipboardEntryMeta] {
        &self.metas
    }

    pub fn meta_at(&self, i: usize) -> Option<&ClipboardEntryMeta> {
        self.metas.get(i)
    }

    /// 执行搜索，返回按相关度排序的条目下标。
    ///
    /// `filter` 为 `None` 表示“全部”。
    pub fn search(&self, query: &str, filter: Option<ContentClass>, limit: usize) -> Vec<usize> {
        let terms = tokenize_query(query);
        if terms.is_empty() {
            // 无查询：按现有顺序（已按固定 + 时间排好）返回。
            return (0..self.metas.len())
                .filter(|&i| self.passes_filter(i, filter))
                .take(limit)
                .collect();
        }

        // 每个词命中的候选集合。
        let mut candidate: Option<Vec<u32>> = None;
        for term in &terms {
            let mut hits = self.term_hits(term);
            if hits.is_empty() && terms.len() == 1 {
                // 单查询词时启用子序列模糊回退。
                hits = self.subsequence_hits(term);
            }
            hits.sort_unstable();
            hits.dedup();
            candidate = Some(match candidate {
                None => hits,
                Some(prev) => intersect_sorted(&prev, &hits),
            });
            if candidate.as_ref().is_some_and(|c| c.is_empty()) {
                break;
            }
        }

        let mut scored: Vec<(i64, usize)> = candidate
            .unwrap_or_default()
            .into_iter()
            .map(|idx| idx as usize)
            .filter(|&i| self.passes_filter(i, filter))
            .map(|i| (self.score(i, &terms), i))
            .collect();

        // 相关度降序，其次时间降序。
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| self.metas[b.1].timestamp.cmp(&self.metas[a.1].timestamp))
        });
        scored.into_iter().take(limit).map(|(_, i)| i).collect()
    }

    /// 在无查询时按筛选器返回全部（供虚拟列表使用）。
    pub fn filtered_order(&self, filter: Option<ContentClass>) -> Vec<usize> {
        (0..self.metas.len())
            .filter(|&i| self.passes_filter(i, filter))
            .collect()
    }

    fn passes_filter(&self, i: usize, filter: Option<ContentClass>) -> bool {
        self.metas[i].class.matches_filter(filter)
    }

    /// 单个查询词的候选集合。
    fn term_hits(&self, term: &str) -> Vec<u32> {
        let mut out = Vec::new();
        if let Some(list) = self.tokens.get(term) {
            out.extend_from_slice(list);
        }
        // 前缀命中：token 以 term 开头（单字符查询同样适用）。
        if !term.is_empty() {
            for token in self.token_set.range(term.to_string()..) {
                if !token.starts_with(term) {
                    break;
                }
                if token == term {
                    continue; // 已加过
                }
                if let Some(list) = self.tokens.get(token) {
                    out.extend_from_slice(list);
                }
            }
        }
        out
    }

    /// 子序列模糊匹配（fzf 风格的小范围回退）。
    fn subsequence_hits(&self, term: &str) -> Vec<u32> {
        let needle: Vec<char> = term.chars().collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, text) in self.texts.iter().enumerate() {
            if is_subsequence(&needle, text) {
                out.push(i as u32);
            }
        }
        out
    }

    /// 相关度打分：固定 > 整词命中 > 前缀 > 子串 > 子序列。
    fn score(&self, i: usize, terms: &[String]) -> i64 {
        let text = &self.texts[i];
        let mut score: i64 = 0;
        if self.metas[i].pinned {
            score += 1_000_000;
        }
        for term in terms {
            let mut words = text.split(|c: char| !c.is_alphanumeric());
            if words.clone().any(|w| w == term) {
                score += 40;
            } else if words.any(|w| w.starts_with(term.as_str())) {
                score += 25;
            } else if text.contains(term.as_str()) {
                score += 12;
            } else {
                score += 3; // 子序列命中
            }
        }
        score
    }
}

/// 生成用于索引的小写文本。
fn searchable_text(meta: &ClipboardEntryMeta) -> String {
    let source = if meta.search_text.is_empty() {
        meta.preview.as_str()
    } else {
        meta.search_text.as_str()
    };
    let mut s = String::with_capacity(source.len().min(MAX_INDEX_CHARS * 2) + 32);
    if let Some(app) = &meta.source_app {
        s.push_str(&app.to_lowercase());
        s.push(' ');
    }
    let truncated: String = source
        .chars()
        .take(MAX_INDEX_CHARS)
        .collect::<String>()
        .to_lowercase();
    s.push_str(&truncated);
    s
}

/// 分词：按非字母数字切分；同时拆 camelCase / snake_case 便于命中。
fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        out.push(raw.to_lowercase());
        // camelCase: fooBar -> foo, bar（CJK 不受影响）。
        let mut current = String::new();
        let mut prev_lower = false;
        for ch in raw.chars() {
            if ch.is_uppercase() && prev_lower && !current.is_empty() {
                out.push(current.to_lowercase());
                current.clear();
            }
            prev_lower = ch.is_lowercase() || ch.is_numeric();
            current.push(ch);
        }
        if current.len() != raw.len() && !current.is_empty() {
            out.push(current.to_lowercase());
        }
    }
    out
}

/// 查询分词：在 [`tokenize`] 基础上过滤空词。
fn tokenize_query(query: &str) -> Vec<String> {
    tokenize(query)
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect()
}

/// 两个升序 u32 数组求交集。
fn intersect_sorted(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// `needle` 是否为 `haystack` 的子序列。
fn is_subsequence(needle: &[char], haystack: &str) -> bool {
    let mut it = haystack.chars();
    for &n in needle {
        loop {
            match it.next() {
                Some(c) if c == n => break,
                Some(_) => continue,
                None => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ClipboardEntry, ContentType};

    fn meta(content: &str, ts: i64, pinned: bool) -> ClipboardEntryMeta {
        let mut e = ClipboardEntry::new_text(content.to_string(), None, ts);
        e.pinned = pinned;
        ClipboardEntryMeta::from_entry(&e, None)
    }

    #[test]
    fn empty_query_returns_all_in_order() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("b", 2, false), meta("a", 1, false)]);
        let r = idx.search("", None, 10);
        assert_eq!(r, vec![0, 1]);
    }

    #[test]
    fn finds_exact_token() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![
            meta("hello world", 1, false),
            meta("goodbye", 2, false),
        ]);
        let r = idx.search("world", None, 10);
        assert_eq!(r, vec![0]);
    }

    #[test]
    fn prefix_search_matches() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("hydrogen", 1, false)]);
        let r = idx.search("hydr", None, 10);
        assert_eq!(r, vec![0]);
    }

    #[test]
    fn fuzzy_subsequence_fallback() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("configuration", 1, false)]);
        let r = idx.search("cfgr", None, 10);
        assert_eq!(r, vec![0], "应命中子序列");
    }

    #[test]
    fn multi_term_intersection() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![
            meta("red apple", 1, false),
            meta("red car", 2, false),
            meta("green apple", 3, false),
        ]);
        let r = idx.search("red apple", None, 10);
        assert_eq!(r, vec![0]);
    }

    #[test]
    fn pinned_ranks_first() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("note", 100, false), meta("note", 1, true)]);
        let r = idx.search("note", None, 10);
        assert_eq!(r[0], 1, "固定项优先");
    }

    #[test]
    fn filter_applies() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![
            meta("https://example.com", 2, false),
            meta("plain text", 1, false),
        ]);
        let r = idx.search("", Some(ContentClass::Link), 10);
        assert_eq!(r, vec![0]);
    }

    #[test]
    fn incremental_insert_and_remove() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("one", 1, false)]);
        idx.insert(meta("two", 2, false));
        assert_eq!(idx.len(), 2);
        let r = idx.search("two", None, 10);
        assert_eq!(idx.meta_at(r[0]).map(|m| m.preview.as_str()), Some("two"));
        let id = idx.meta_at(0).map(|m| m.id.clone()).unwrap();
        idx.remove(&id);
        assert_eq!(idx.len(), 1);
    }

    #[test]
    fn incremental_insert_keeps_pinned_first() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("pinned note", 1, true), meta("old", 2, false)]);
        idx.insert(meta("fresh", 3, false));
        let order = idx.filtered_order(None);
        assert_eq!(idx.meta_at(order[0]).map(|m| m.pinned), Some(true));
        assert_eq!(
            idx.meta_at(order[0]).map(|m| m.preview.as_str()),
            Some("pinned note")
        );
    }

    #[test]
    fn single_char_prefix_matches() {
        let mut idx = SearchIndex::new();
        idx.rebuild(vec![meta("abcdef", 1, false), meta("xyz", 2, false)]);
        let r = idx.search("a", None, 10);
        assert_eq!(r, vec![0]);
    }

    #[test]
    fn tokenize_splits_camel_case() {
        let toks = tokenize("fooBarBaz");
        assert!(toks.contains(&"foo".to_string()));
        assert!(toks.contains(&"bar".to_string()));
    }

    #[test]
    fn image_meta_classifies_and_indexes() {
        let e = ClipboardEntry {
            id: "x".into(),
            content: "img.png".into(),
            content_type: ContentType::Image,
            timestamp: 1,
            pinned: false,
            source_app: Some("Preview".into()),
            ocr_text: None,
            hash: "h".into(),
        };
        let m = ClipboardEntryMeta::from_entry(&e, None);
        assert_eq!(m.class, ContentClass::Image);
    }

    #[test]
    fn unicode_case_insensitive_and_long_text_search() {
        let mut idx = SearchIndex::new();
        let long_doc = format!("{} Café Δέλτα tailKeywordHere", "padding ".repeat(120));
        idx.rebuild(vec![meta(&long_doc, 1, false)]);
        // Unicode 非 ASCII 大小写不敏感匹配。
        assert_eq!(idx.search("CAFÉ", None, 10), vec![0]);
        assert_eq!(idx.search("δέλτα", None, 10), vec![0]);
        // 超过 400 字符展示预览长度的关键字也能在内存索引命中。
        assert_eq!(idx.search("tailkeywordhere", None, 10), vec![0]);
    }
}
