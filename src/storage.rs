//! 存储层：SQLite（rusqlite）+ 文件系统 Blob + LRU 元数据缓存。
//!
//! 设计要点：
//! - 正文与元数据都在 `entries` 表；图片的二进制放在 `blobs/` 目录，
//!   表中只存相对文件名，避免把大 BLOB 塞进数据库。
//! - `hash` 上有 UNIQUE 约束，配合 `insert` 的“先查后写”实现 O(1) 去重。
//! - [`MetaCache`] 是最近 200 条元数据的 LRU，用于列表滚动时的零查询渲染。

use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::models::{ClipboardEntry, ClipboardEntryMeta, ContentType};

/// 最近元数据缓存的默认容量。
pub const META_CACHE_CAPACITY: usize = 200;

/// 计算内容的 SHA-256 十六进制摘要，用于去重。
pub fn hash_content(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 当前 Unix 毫秒时间戳。
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 计算任意字节的 SHA-256，图片 Blob 使用。
pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 应用数据根目录：`<user data>/ClipMate`。
pub fn data_dir() -> Result<PathBuf> {
    let base = dirs::data_dir().ok_or_else(|| anyhow!("无法定位用户数据目录"))?;
    Ok(base.join("ClipMate"))
}

/// SQLite 数据库文件路径。
pub fn db_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("clipmate.db"))
}

/// 图片 Blob 目录。
pub fn blobs_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("blobs"))
}

/// 一次插入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertResult {
    pub id: String,
    /// true 表示新插入，false 表示命中已有 hash 并刷新了时间。
    pub inserted: bool,
}

/// 最近 N 条元数据的 LRU 缓存。
///
/// - 访问命中会把对应 id 提到队首。
/// - 超出容量时淘汰队尾（最久未使用）。
pub struct MetaCache {
    capacity: usize,
    map: HashMap<String, ClipboardEntryMeta>,
    /// 队首 = 最近使用。
    order: VecDeque<String>,
}

impl MetaCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// 命中并提升热度。
    pub fn get(&mut self, id: &str) -> Option<&ClipboardEntryMeta> {
        if self.map.contains_key(id) {
            self.touch(id);
            self.map.get(id)
        } else {
            None
        }
    }

    /// 只读，不改变热度。
    pub fn peek(&self, id: &str) -> Option<&ClipboardEntryMeta> {
        self.map.get(id)
    }

    /// 插入/更新并维护 LRU 顺序。
    pub fn insert(&mut self, meta: ClipboardEntryMeta) {
        let id = meta.id.clone();
        if self.map.contains_key(&id) {
            self.map.insert(id.clone(), meta);
            self.touch(&id);
            return;
        }
        self.map.insert(id.clone(), meta);
        self.order.push_front(id);
        while self.order.len() > self.capacity {
            if let Some(evicted) = self.order.pop_back() {
                self.map.remove(&evicted);
            }
        }
    }

    /// 删除某条。
    pub fn remove(&mut self, id: &str) {
        self.map.remove(id);
        if let Some(pos) = self.order.iter().position(|x| x == id) {
            self.order.remove(pos);
        }
    }

    /// 清空（可保留固定项，用于“清空历史”）。
    pub fn clear_keeping_pinned(&mut self) {
        self.order.retain(|id| {
            let keep = self.map.get(id).map(|m| m.pinned).unwrap_or(false);
            if !keep {
                self.map.remove(id);
            }
            keep
        });
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// 按 LRU 顺序（近 → 远）遍历。
    pub fn iter(&self) -> impl Iterator<Item = &ClipboardEntryMeta> {
        self.order.iter().filter_map(|id| self.map.get(id))
    }

    fn touch(&mut self, id: &str) {
        if let Some(pos) = self.order.iter().position(|x| x == id)
            && pos != 0
        {
            self.order.remove(pos);
            self.order.push_front(id.to_string());
        }
    }
}

/// SQLite 存储句柄。
pub struct Store {
    conn: Connection,
    blobs: PathBuf,
    cache: MetaCache,
}

impl Store {
    /// 打开（必要时创建）指定路径的数据库，并初始化 schema。
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建数据目录失败: {}", parent.display()))?;
        }
        // Blob 目录与数据库放在同一数据目录下，便于自定义数据库路径与测试隔离。
        let blobs = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join("blobs");
        std::fs::create_dir_all(&blobs)
            .with_context(|| format!("创建 Blob 目录失败: {}", blobs.display()))?;

        let conn = Connection::open(path)
            .with_context(|| format!("打开数据库失败: {}", path.display()))?;
        Self::from_conn(conn, blobs)
    }

    /// 内存数据库，供单元测试使用。
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let blobs = std::env::temp_dir().join("clipmate-test-blobs");
        std::fs::create_dir_all(&blobs)?;
        Self::from_conn(conn, blobs)
    }

    fn from_conn(conn: Connection, blobs: PathBuf) -> Result<Self> {
        // WAL + NORMAL：写入快，崩溃时最多丢最后几条，符合剪贴板场景。
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL").ok();
        let mut store = Self {
            conn,
            blobs,
            cache: MetaCache::new(META_CACHE_CAPACITY),
        };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&mut self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS entries (
              id TEXT PRIMARY KEY,
              content TEXT NOT NULL,
              content_type TEXT NOT NULL,
              timestamp INTEGER NOT NULL,
              pinned INTEGER DEFAULT 0,
              source_app TEXT,
              ocr_text TEXT,
              hash TEXT UNIQUE
            );
            CREATE INDEX IF NOT EXISTS idx_timestamp ON entries(timestamp DESC);
            CREATE INDEX IF NOT EXISTS idx_pinned ON entries(pinned);
            "#,
        )?;
        Ok(())
    }

    /// Blob 根目录。
    pub fn blobs_dir(&self) -> &Path {
        &self.blobs
    }

    /// 写入一个条目。命中已存在的 hash 时只刷新时间戳并返回既有 id。
    pub fn insert(&mut self, entry: &ClipboardEntry) -> Result<InsertResult> {
        let existing: Option<(String, bool)> = self
            .conn
            .query_row(
                "SELECT id, pinned FROM entries WHERE hash = ?1",
                params![entry.hash],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)? != 0)),
            )
            .optional()?;

        if let Some((id, pinned)) = existing {
            // 去重命中：保留原有固定状态，仅把时间提前。
            self.conn.execute(
                "UPDATE entries SET timestamp = ?2, source_app = COALESCE(?3, source_app)
                 WHERE id = ?1",
                params![id, entry.timestamp, entry.source_app],
            )?;
            // 同步缓存中的时间与来源。
            if let Some(meta) = self.cache.peek(&id).cloned() {
                let mut meta = meta;
                meta.timestamp = entry.timestamp;
                if entry.source_app.is_some() {
                    meta.source_app = entry.source_app.clone();
                }
                self.cache.insert(meta);
            }
            let _ = pinned;
            return Ok(InsertResult {
                id,
                inserted: false,
            });
        }

        self.conn.execute(
            "INSERT INTO entries
               (id, content, content_type, timestamp, pinned, source_app, ocr_text, hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.id,
                entry.content,
                entry.content_type.as_str(),
                entry.timestamp,
                entry.pinned as i64,
                entry.source_app,
                entry.ocr_text,
                entry.hash,
            ],
        )?;

        let blob = self.resolve_blob(entry);
        self.cache
            .insert(ClipboardEntryMeta::from_entry(entry, blob));
        Ok(InsertResult {
            id: entry.id.clone(),
            inserted: true,
        })
    }

    /// 为图片条目写入 Blob 文件，返回可写入 `content` 字段的相对文件名。
    pub fn write_blob(&self, hash: &str, bytes: &[u8]) -> Result<String> {
        let name = format!("{hash}.png");
        let path = self.blobs.join(&name);
        std::fs::write(&path, bytes)
            .with_context(|| format!("写入图片 Blob 失败: {}", path.display()))?;
        Ok(name)
    }

    /// 把条目里存的图片文件名解析为绝对路径。
    fn resolve_blob(&self, entry: &ClipboardEntry) -> Option<PathBuf> {
        if entry.content_type == ContentType::Image {
            let p = self.blobs.join(&entry.content);
            Some(p)
        } else {
            None
        }
    }

    /// 读取完整条目。
    pub fn get(&self, id: &str) -> Result<Option<ClipboardEntry>> {
        let entry = self
            .conn
            .query_row(
                "SELECT id, content, content_type, timestamp, pinned, source_app, ocr_text, hash
                 FROM entries WHERE id = ?1",
                params![id],
                row_to_entry,
            )
            .optional()?;
        Ok(entry)
    }

    /// 读取最近 `limit` 条元数据（固定项优先），用于启动时预热缓存与索引。
    pub fn load_recent_metas(&mut self, limit: usize) -> Result<Vec<ClipboardEntryMeta>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, content, content_type, timestamp, pinned, source_app, ocr_text, hash
             FROM entries
             ORDER BY pinned DESC, timestamp DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], row_to_entry)?;
        let mut metas = Vec::new();
        for row in rows {
            let entry = row?;
            let blob = self.resolve_blob(&entry);
            metas.push(ClipboardEntryMeta::from_entry(&entry, blob));
        }
        for meta in &metas {
            self.cache.insert(meta.clone());
        }
        Ok(metas)
    }

    /// 列表查询：支持类型筛选与置顶优先。
    pub fn list(
        &self,
        filter: Option<ContentType>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ClipboardEntryMeta>> {
        let (sql, type_arg) = match filter {
            Some(ct) => (
                "SELECT id, content, content_type, timestamp, pinned, source_app, ocr_text, hash
                 FROM entries WHERE content_type = ?3
                 ORDER BY pinned DESC, timestamp DESC LIMIT ?1 OFFSET ?2",
                Some(ct.as_str().to_string()),
            ),
            None => (
                "SELECT id, content, content_type, timestamp, pinned, source_app, ocr_text, hash
                 FROM entries
                 ORDER BY pinned DESC, timestamp DESC LIMIT ?1 OFFSET ?2",
                None,
            ),
        };
        let mut stmt = self.conn.prepare(sql)?;
        let map_row = |row: &rusqlite::Row<'_>| row_to_entry(row);
        let entries = match type_arg {
            Some(t) => stmt
                .query_map(params![limit as i64, offset as i64, t], map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => stmt
                .query_map(params![limit as i64, offset as i64], map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(entries
            .into_iter()
            .map(|e| {
                let blob = self.resolve_blob(&e);
                ClipboardEntryMeta::from_entry(&e, blob)
            })
            .collect())
    }

    /// SQL 侧模糊搜索（内存索引未命中时的兜底）。
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<ClipboardEntryMeta>> {
        let escaped = escape_like(query);
        let mut stmt = self.conn.prepare(
            "SELECT id, content, content_type, timestamp, pinned, source_app, ocr_text, hash
             FROM entries
             WHERE content LIKE ?1 ESCAPE '\\'
                OR hash LIKE ?1 ESCAPE '\\'
                OR source_app LIKE ?1 ESCAPE '\\'
                OR ocr_text LIKE ?1 ESCAPE '\\'
             ORDER BY pinned DESC, timestamp DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![format!("%{escaped}%"), limit as i64], row_to_entry)?;
        let mut out = Vec::new();
        for row in rows {
            let entry = row?;
            let blob = self.resolve_blob(&entry);
            out.push(ClipboardEntryMeta::from_entry(&entry, blob));
        }
        Ok(out)
    }

    /// 设置固定状态。
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE entries SET pinned = ?2 WHERE id = ?1",
            params![id, pinned as i64],
        )?;
        if let Some(meta) = self.cache.peek(id).cloned() {
            let mut meta = meta;
            meta.pinned = pinned;
            self.cache.insert(meta);
        }
        Ok(())
    }

    /// 删除单条，并在无其它条目引用时清理其图片 Blob。
    pub fn delete(&mut self, id: &str) -> Result<()> {
        let blob: Option<String> = self
            .conn
            .query_row(
                "SELECT content FROM entries WHERE id = ?1 AND content_type = ?2",
                params![id, ContentType::Image.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        self.conn
            .execute("DELETE FROM entries WHERE id = ?1", params![id])?;
        self.cache.remove(id);
        if let Some(name) = blob
            && !self.is_blob_referenced(&name)?
        {
            let _ = std::fs::remove_file(self.blobs.join(name));
        }
        Ok(())
    }

    /// 清空历史。`keep_pinned = true` 时保留固定项。
    pub fn clear(&mut self, keep_pinned: bool) -> Result<usize> {
        // 收集被删除条目引用到的图片 Blob。
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT content FROM entries WHERE content_type = 'Image' AND (?1 = 0 OR pinned = 0)",
        )?;
        let blobs = stmt
            .query_map(params![keep_pinned as i64], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        let removed = if keep_pinned {
            self.conn
                .execute("DELETE FROM entries WHERE pinned = 0", [])?
        } else {
            self.conn.execute("DELETE FROM entries", [])?
        };

        for name in blobs {
            if !keep_pinned || !self.is_blob_referenced(&name)? {
                let _ = std::fs::remove_file(self.blobs.join(name));
            }
        }

        if keep_pinned {
            self.cache.clear_keeping_pinned();
        } else {
            self.cache.clear();
        }
        Ok(removed)
    }

    /// 判断某个图片 Blob 文件名是否仍被数据库中的图片条目引用。
    fn is_blob_referenced(&self, name: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM entries WHERE content_type = 'Image' AND content = ?1",
            params![name],
            |row| row.get(0),
        )?;
        Ok(n > 0)
    }

    /// 总条目数。
    pub fn count(&self) -> Result<usize> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM entries", [], |row| row.get(0))?;
        Ok(n as usize)
    }

    /// 把历史裁剪到最多 `max` 条：优先删除最旧的**非固定**条目。
    ///
    /// 返回删除的数量。
    pub fn trim_to(&mut self, max: usize) -> Result<usize> {
        Ok(self.trim_to_ids(max)?.len())
    }

    /// 与 [`Store::trim_to`] 相同，但返回被删除条目的 id，供内存索引同步移除。
    pub fn trim_to_ids(&mut self, max: usize) -> Result<Vec<String>> {
        let count = self.count()?;
        if count <= max {
            return Ok(Vec::new());
        }
        let over = count - max;
        let ids: Vec<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM entries WHERE pinned = 0 ORDER BY timestamp ASC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![over as i64], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut deleted = Vec::with_capacity(ids.len());
        for id in ids {
            self.delete(&id)?;
            deleted.push(id);
        }
        Ok(deleted)
    }

    /// 删除超过 `days` 天且未固定的记录。`days == 0` 表示永久保留。
    pub fn purge_older_than(&mut self, days: u32) -> Result<usize> {
        Ok(self.purge_older_than_ids(days)?.len())
    }

    /// 与 [`Store::purge_older_than`] 相同，但返回被删除条目的 id。
    pub fn purge_older_than_ids(&mut self, days: u32) -> Result<Vec<String>> {
        if days == 0 {
            return Ok(Vec::new());
        }
        let cutoff = now_millis() - days as i64 * 86_400_000;
        let ids: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM entries WHERE pinned = 0 AND timestamp < ?1")?;
            let rows = stmt.query_map(params![cutoff], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut deleted = Vec::with_capacity(ids.len());
        for id in ids {
            self.delete(&id)?;
            deleted.push(id);
        }
        Ok(deleted)
    }

    /// 读取全部条目（用于导出）。
    pub fn all_entries(&self) -> Result<Vec<ClipboardEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, content, content_type, timestamp, pinned, source_app, ocr_text, hash
             FROM entries ORDER BY timestamp DESC",
        )?;
        let rows = stmt.query_map([], row_to_entry)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 导出为 JSON 文件，返回导出的条目数。
    pub fn export_to_json(&self, path: &Path) -> Result<usize> {
        let entries = self.all_entries()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&entries)?;
        std::fs::write(path, text)
            .with_context(|| format!("写入导出文件失败: {}", path.display()))?;
        Ok(entries.len())
    }

    /// 从 JSON 文件导入（命中 hash 的条目会被合并），返回导入的条目数。
    pub fn import_from_json(&mut self, path: &Path) -> Result<usize> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("读取导入文件失败: {}", path.display()))?;
        let entries: Vec<ClipboardEntry> =
            serde_json::from_str(&text).context("解析导入 JSON 失败")?;
        let mut imported = 0;
        for entry in &entries {
            // 跨设备导入图片记录时，若本地不存在对应的 Blob 文件则跳过，避免产生坏记录。
            if entry.content_type == ContentType::Image
                && !self.blobs.join(&entry.content).is_file()
            {
                continue;
            }
            let existing: Option<(String, i64, bool, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT id, timestamp, pinned, source_app FROM entries WHERE hash = ?1",
                    params![entry.hash],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get::<_, i64>(2)? != 0,
                            row.get(3)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((id, ts, pinned, source_app)) = existing {
                // 合并已有条目：不把较新的本地记录时间回退到旧备份时间，
                // 同时保留双边的固定状态与已有来源应用。
                let merged_ts = ts.max(entry.timestamp);
                let merged_pinned = pinned || entry.pinned;
                let merged_source = source_app.or_else(|| entry.source_app.clone());
                self.conn.execute(
                    "UPDATE entries SET timestamp = ?2, pinned = ?3, source_app = ?4 WHERE id = ?1",
                    params![id, merged_ts, merged_pinned as i64, merged_source],
                )?;
                if let Some(meta) = self.cache.peek(&id).cloned() {
                    let mut meta = meta;
                    meta.timestamp = merged_ts;
                    meta.pinned = merged_pinned;
                    meta.source_app = merged_source;
                    self.cache.insert(meta);
                }
            } else {
                self.insert(entry)?;
            }
            imported += 1;
        }
        Ok(imported)
    }

    /// 只读访问缓存。
    pub fn cache(&self) -> &MetaCache {
        &self.cache
    }

    /// 可变访问缓存（UI 需要提升热度时）。
    pub fn cache_mut(&mut self) -> &mut MetaCache {
        &mut self.cache
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipboardEntry> {
    let content_type: String = row.get(2)?;
    Ok(ClipboardEntry {
        id: row.get(0)?,
        content: row.get(1)?,
        content_type: ContentType::from_db(&content_type),
        timestamp: row.get(3)?,
        pinned: row.get::<_, i64>(4)? != 0,
        source_app: row.get(5)?,
        ocr_text: row.get(6)?,
        hash: row.get(7)?,
    })
}

/// 转义 LIKE 通配符，避免用户输入 `%`/`_` 影响查询。
fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_entry(content: &str, ts: i64) -> ClipboardEntry {
        ClipboardEntry::new_text(content.to_string(), Some("TestApp".into()), ts)
    }

    #[test]
    fn insert_and_get_roundtrip() {
        let mut store = Store::open_in_memory().expect("store");
        let e = text_entry("hello", 1);
        let res = store.insert(&e).expect("insert");
        assert!(res.inserted);
        let got = store.get(&e.id).expect("get").expect("some");
        assert_eq!(got.content, "hello");
        assert_eq!(got.source_app.as_deref(), Some("TestApp"));
    }

    #[test]
    fn dedup_by_hash_refreshes_timestamp() {
        let mut store = Store::open_in_memory().expect("store");
        let a = text_entry("same", 1);
        let r1 = store.insert(&a).expect("insert");
        assert!(r1.inserted);

        let mut b = text_entry("same", 999);
        b.id = "different-id".into();
        let r2 = store.insert(&b).expect("insert");
        assert!(!r2.inserted);
        assert_eq!(r2.id, r1.id, "应命中同一条");
        assert_eq!(store.count().expect("count"), 1);
        assert_eq!(
            store.get(&r1.id).expect("get").expect("some").timestamp,
            999
        );
    }

    #[test]
    fn dedup_keeps_pinned_state() {
        let mut store = Store::open_in_memory().expect("store");
        let a = text_entry("pin me", 1);
        store.insert(&a).expect("insert");
        store.set_pinned(&a.id, true).expect("pin");

        let b = text_entry("pin me", 100);
        store.insert(&b).expect("insert");
        let got = store.get(&a.id).expect("get").expect("some");
        assert!(got.pinned, "重复内容不应丢失固定状态");
        assert_eq!(got.timestamp, 100);
    }

    #[test]
    fn list_orders_pinned_first() {
        let mut store = Store::open_in_memory().expect("store");
        let old = text_entry("old", 1);
        let new = text_entry("new", 5);
        store.insert(&old).expect("insert");
        store.insert(&new).expect("insert");
        store.set_pinned(&old.id, true).expect("pin");

        let list = store.list(None, 10, 0).expect("list");
        assert_eq!(list[0].id, old.id, "固定项应在最前");
        assert_eq!(list[1].id, new.id);
    }

    #[test]
    fn filter_by_type() {
        let mut store = Store::open_in_memory().expect("store");
        store.insert(&text_entry("t", 1)).expect("insert");
        let img = ClipboardEntry {
            id: uuid::Uuid::new_v4().to_string(),
            content: "abc.png".into(),
            content_type: ContentType::Image,
            timestamp: 2,
            pinned: false,
            source_app: None,
            ocr_text: None,
            hash: hash_bytes(b"abc"),
        };
        store.insert(&img).expect("insert");

        let only_img = store.list(Some(ContentType::Image), 10, 0).expect("list");
        assert_eq!(only_img.len(), 1);
        assert_eq!(only_img[0].content_type, ContentType::Image);
    }

    #[test]
    fn delete_removes_row() {
        let mut store = Store::open_in_memory().expect("store");
        let e = text_entry("bye", 1);
        store.insert(&e).expect("insert");
        store.delete(&e.id).expect("delete");
        assert!(store.get(&e.id).expect("get").is_none());
        assert_eq!(store.count().expect("count"), 0);
    }

    #[test]
    fn clear_can_keep_pinned() {
        let mut store = Store::open_in_memory().expect("store");
        let a = text_entry("keep", 1);
        let b = text_entry("drop", 2);
        store.insert(&a).expect("insert");
        store.insert(&b).expect("insert");
        store.set_pinned(&a.id, true).expect("pin");

        let removed = store.clear(true).expect("clear");
        assert_eq!(removed, 1);
        assert_eq!(store.count().expect("count"), 1);
        assert!(store.get(&a.id).expect("get").is_some());
    }

    #[test]
    fn search_matches_substring_and_escapes_wildcards() {
        let mut store = Store::open_in_memory().expect("store");
        store.insert(&text_entry("hello world", 1)).expect("insert");
        store.insert(&text_entry("100% sure", 2)).expect("insert");
        let r = store.search("world", 10).expect("search");
        assert_eq!(r.len(), 1);
        // `%` 被转义，只当作普通字符。
        let r2 = store.search("0%", 10).expect("search");
        assert_eq!(r2.len(), 1);
    }

    #[test]
    fn trim_returns_removed_ids_and_keeps_pinned() {
        let mut store = Store::open_in_memory().expect("store");
        let old = text_entry("old", 1);
        let mid = text_entry("mid", 2);
        let new = text_entry("new", 3);
        store.insert(&old).expect("insert");
        store.insert(&mid).expect("insert");
        store.insert(&new).expect("insert");
        store.set_pinned(&old.id, true).expect("pin");

        let removed = store.trim_to_ids(2).expect("trim");
        assert_eq!(removed, vec![mid.id.clone()]);
        assert_eq!(store.count().expect("count"), 2);
        assert!(store.get(&old.id).expect("get").is_some());
    }

    #[test]
    fn import_merges_without_rolling_back_newer_timestamp() {
        let mut store = Store::open_in_memory().expect("store");
        let mut current = text_entry("same", 500);
        store.insert(&current).expect("insert");
        store.set_pinned(&current.id, false).expect("pin");

        let mut imported = text_entry("same", 100);
        imported.pinned = true;
        let path = std::env::temp_dir().join(format!(
            "clipmate-import-test-{}.json",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&path, serde_json::to_string(&vec![imported]).unwrap()).unwrap();
        let n = store.import_from_json(&path).expect("import");
        let _ = std::fs::remove_file(&path);
        assert_eq!(n, 1);
        let got = store.get(&current.id).expect("get").expect("some");
        assert_eq!(got.timestamp, 500, "导入旧备份不应让本地较新记录时间回退");
        assert!(got.pinned, "导入应合并固定状态");
        current.pinned = true;
    }

    #[test]
    fn lru_cache_evicts_lru_entry() {
        let mut cache = MetaCache::new(2);
        let mk = |id: &str| {
            let mut meta = ClipboardEntryMeta::from_entry(&text_entry(id, 0), None);
            meta.id = id.to_string();
            meta
        };
        cache.insert(mk("a"));
        cache.insert(mk("b"));
        // 访问 a，使 b 成为最久未使用。
        assert!(cache.get("a").is_some());
        cache.insert(mk("c"));
        assert!(cache.peek("a").is_some());
        assert!(cache.peek("b").is_none(), "b 应被淘汰");
        assert!(cache.peek("c").is_some());
    }

    #[test]
    fn shared_image_blob_survives_until_last_reference_removed() {
        let dir = tempfile::tempdir().expect("tmp");
        let db = dir.path().join("clipmate.db");
        let mut store = Store::open(&db).expect("store");
        let name = store.write_blob("imgsha", b"fakepng").expect("write_blob");
        let blob_file = store.blobs_dir().join(&name);
        assert!(blob_file.exists());

        let first = ClipboardEntry {
            id: uuid::Uuid::new_v4().to_string(),
            content: name.clone(),
            content_type: ContentType::Image,
            timestamp: 1,
            pinned: true,
            source_app: None,
            ocr_text: None,
            hash: "imgsha:1".into(),
        };
        let second = ClipboardEntry {
            id: uuid::Uuid::new_v4().to_string(),
            content: name,
            content_type: ContentType::Image,
            timestamp: 2,
            pinned: false,
            source_app: None,
            ocr_text: None,
            hash: "imgsha:2".into(),
        };
        store.insert(&first).expect("insert 1");
        store.insert(&second).expect("insert 2");

        // 删除或清空非固定项后，被固定项引用的共享 Blob 必须保留。
        store.clear(true).expect("clear non-pinned");
        assert!(blob_file.exists(), "仍有固定条目引用时不应删除共享 Blob");

        // 删除最后一条引用后，Blob 文件才被清理。
        store.delete(&first.id).expect("delete last");
        assert!(!blob_file.exists(), "无引用后应清理图片 Blob");
    }

    #[test]
    fn import_skips_image_entries_without_local_blob() {
        let dir = tempfile::tempdir().expect("tmp");
        let mut store = Store::open(&dir.path().join("clipmate.db")).expect("store");
        let orphan_img = ClipboardEntry {
            id: uuid::Uuid::new_v4().to_string(),
            content: "missing.png".into(),
            content_type: ContentType::Image,
            timestamp: 10,
            pinned: false,
            source_app: None,
            ocr_text: None,
            hash: "missing-hash".into(),
        };
        let json_path = dir.path().join("import.json");
        std::fs::write(
            &json_path,
            serde_json::to_string(&vec![orphan_img]).unwrap(),
        )
        .unwrap();
        let n = store.import_from_json(&json_path).expect("import");
        assert_eq!(n, 0, "缺失本地 Blob 的图片记录应跳过");
        assert_eq!(store.count().expect("count"), 0);
    }
}
