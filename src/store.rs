use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::{params, params_from_iter, types::Value, Connection, OpenFlags, OptionalExtension};

use crate::error::{Error, Result};
use crate::model::{IngestStats, ItemOrigin, RawItem, StoredItem};
use crate::timeutil::{parse_rfc3339, sort_key};
use crate::util::normalize_url;

#[derive(Clone, Debug, Default)]
pub struct ItemFilter {
    pub query: Option<String>,
    pub tag: Option<String>,
    pub tags: Vec<String>,
    pub sources: Vec<String>,
    pub lang: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub limit: Option<usize>,
}

pub struct Store {
    conn: Connection,
    /// 旧归档索引库可能没有 llm_summary / llm_at 列；查询时用 NULL 占位。
    llm_cols: bool,
    /// 旧归档索引库可能没有 full_text / full_text_at 列。
    ft_cols: bool,
    /// 旧归档索引库可能没有 translated_title / translated_summary 等列。
    tr_cols: bool,
}

#[derive(Clone, Debug)]
pub struct PendingEnrich {
    pub id: i64,
    pub source_id: String,
    pub title: String,
    pub summary: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct PendingFulltext {
    pub id: i64,
    pub source_id: String,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct PendingTranslate {
    pub id: i64,
    pub source_id: String,
    pub language: String,
    pub title: String,
    pub summary: Option<String>,
}

/// SQLite 打开参数：查询走只读，写入用 WAL；mmap/缓存有上限，不把整个库读进内存。
#[derive(Clone, Debug)]
pub struct OpenOpts {
    pub readonly: bool,
    pub busy_timeout_ms: u64,
    pub mmap_size: i64,
    pub cache_size_kib: i64,
}

impl OpenOpts {
    pub fn write() -> Self {
        Self {
            readonly: false,
            busy_timeout_ms: 8_000,
            mmap_size: 64 * 1024 * 1024,
            cache_size_kib: 8_192,
        }
    }

    pub fn read_only() -> Self {
        Self {
            readonly: true,
            busy_timeout_ms: 8_000,
            mmap_size: 64 * 1024 * 1024,
            cache_size_kib: 8_192,
        }
    }

    pub fn archive_write() -> Self {
        let mut o = Self::write();
        o.busy_timeout_ms = 30_000;
        o
    }
}

/// 小型只读连接池，供 HTTP 查询使用。不是一把全局 Mutex 包一个连接。
pub struct ReadPool {
    path: PathBuf,
    max: usize,
    idle: std::sync::Mutex<Vec<Store>>,
}

impl ReadPool {
    pub fn new(path: PathBuf, max: usize) -> Self {
        Self {
            path,
            max: max.max(1),
            idle: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn with<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        let store = {
            let mut idle = self
                .idle
                .lock()
                .map_err(|e| Error::Msg(format!("连接池锁损坏: {e}")))?;
            idle.pop()
        };
        let store = match store {
            Some(s) => s,
            None => Store::open_readonly(&self.path)?,
        };
        let result = f(&store);
        if let Ok(mut idle) = self.idle.lock() {
            if idle.len() < self.max {
                idle.push(store);
            }
        }
        result
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, OpenOpts::write())
    }

    pub fn open_readonly(path: &Path) -> Result<Self> {
        Self::open_with(path, OpenOpts::read_only())
    }

    pub fn open_with(path: &Path, opts: OpenOpts) -> Result<Self> {
        if !opts.readonly {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
        }
        let conn = if opts.readonly {
            Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
            )?
        } else {
            Connection::open(path)?
        };
        conn.busy_timeout(std::time::Duration::from_millis(opts.busy_timeout_ms))?;
        if !opts.readonly {
            let has_items: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='items'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if has_items == 0 {
                let _ = conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;");
            }
            conn.execute_batch(
                r#"
                PRAGMA journal_mode = WAL;
                PRAGMA synchronous = NORMAL;
                "#,
            )?;
        }
        conn.execute_batch(&format!(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA temp_store = MEMORY;
            PRAGMA mmap_size = {};
            PRAGMA cache_size = -{};
            ",
            opts.mmap_size, opts.cache_size_kib
        ))?;
        if opts.readonly {
            let _ = conn.execute_batch("PRAGMA query_only = ON;");
        }
        let mut store = Self { conn, llm_cols: false, ft_cols: false, tr_cols: false };
        if !opts.readonly {
            store.migrate()?;
        }
        store.llm_cols = store.has_column("items", "llm_summary").unwrap_or(false);
        store.ft_cols = store.has_column("items", "full_text").unwrap_or(false);
        store.tr_cols = store.has_column("items", "translated_title").unwrap_or(false);
        Ok(store)
    }

    fn extra_select(&self, prefix: &str) -> String {
        let (llm_s, llm_at, ft, ft_at) = (
            if self.llm_cols { format!("{prefix}llm_summary") } else { "NULL AS llm_summary".into() },
            if self.llm_cols { format!("{prefix}llm_at") } else { "NULL AS llm_at".into() },
            if self.ft_cols { format!("{prefix}full_text") } else { "NULL AS full_text".into() },
            if self.ft_cols { format!("{prefix}full_text_at") } else { "NULL AS full_text_at".into() },
        );
        let (tt, ts, ta, te) = (
            if self.tr_cols { format!("{prefix}translated_title") } else { "NULL AS translated_title".into() },
            if self.tr_cols { format!("{prefix}translated_summary") } else { "NULL AS translated_summary".into() },
            if self.tr_cols { format!("{prefix}translate_at") } else { "NULL AS translate_at".into() },
            if self.tr_cols { format!("{prefix}translate_error") } else { "NULL AS translate_error".into() },
        );
        format!("{llm_s}, {llm_at}, {ft}, {ft_at}, {tt}, {ts}, {ta}, {te}")
    }

    pub fn set_busy_timeout_ms(&self, ms: u64) -> Result<()> {
        self.conn
            .busy_timeout(std::time::Duration::from_millis(ms))?;
        Ok(())
    }

    /// 偶发回收已删除页；不要在 HTTP 请求路径调用，也不要每次归档后全库 VACUUM。
    pub fn incremental_vacuum(&self, pages: i64) -> Result<()> {
        self.conn
            .execute_batch(&format!("PRAGMA incremental_vacuum({pages});"))?;
        Ok(())
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS items (
                id            INTEGER PRIMARY KEY,
                source_id     TEXT NOT NULL,
                source_name   TEXT NOT NULL,
                title         TEXT NOT NULL,
                url           TEXT NOT NULL,
                published_at  TEXT,
                ingested_at   TEXT NOT NULL,
                summary       TEXT,
                language      TEXT,
                tags          TEXT,
                content_hash  TEXT NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_items_url ON items(url);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_items_hash ON items(content_hash);
            CREATE INDEX IF NOT EXISTS idx_items_published ON items(published_at);
            CREATE INDEX IF NOT EXISTS idx_items_source ON items(source_id);
            CREATE INDEX IF NOT EXISTS idx_items_tags ON items(tags);

            CREATE VIRTUAL TABLE IF NOT EXISTS items_fts USING fts5(
                title,
                summary,
                source_name,
                tags,
                content='items',
                content_rowid='id',
                tokenize='trigram'
            );

            CREATE TRIGGER IF NOT EXISTS items_ai AFTER INSERT ON items BEGIN
                INSERT INTO items_fts(rowid, title, summary, source_name, tags)
                VALUES (new.id, new.title, new.summary, new.source_name, new.tags);
            END;
            CREATE TRIGGER IF NOT EXISTS items_ad AFTER DELETE ON items BEGIN
                INSERT INTO items_fts(items_fts, rowid, title, summary, source_name, tags)
                VALUES ('delete', old.id, old.title, old.summary, old.source_name, old.tags);
            END;
            CREATE TRIGGER IF NOT EXISTS items_au AFTER UPDATE ON items BEGIN
                INSERT INTO items_fts(items_fts, rowid, title, summary, source_name, tags)
                VALUES ('delete', old.id, old.title, old.summary, old.source_name, old.tags);
                INSERT INTO items_fts(rowid, title, summary, source_name, tags)
                VALUES (new.id, new.title, new.summary, new.source_name, new.tags);
            END;
            "#,
        )?;
        self.ensure_sort_at()?;
        self.ensure_llm_columns()?;
        self.ensure_fulltext_columns()?;
        self.ensure_translate_columns()?;
        self.ensure_fts_columns()?;
        Ok(())
    }

    fn ensure_translate_columns(&self) -> Result<()> {
        if !self.has_column("items", "translated_title")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN translated_title TEXT;")?;
        }
        if !self.has_column("items", "translated_summary")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN translated_summary TEXT;")?;
        }
        if !self.has_column("items", "translate_at")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN translate_at TEXT;")?;
        }
        if !self.has_column("items", "translate_error")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN translate_error TEXT;")?;
        }
        self.conn
            .execute_batch("CREATE INDEX IF NOT EXISTS idx_items_translate_at ON items(translate_at);")?;
        Ok(())
    }

    /// 旧库的 FTS 只索引 title/summary；补上译文列后重建，让中文查询能命中译文。
    /// 注意：只读打开的旧归档 sidecar 不做迁移，继续使用原有 FTS 列。
    fn ensure_fts_columns(&self) -> Result<()> {
        if self.has_column("items_fts", "translated_title").unwrap_or(false) {
            return Ok(());
        }
        self.conn.execute_batch(
            r#"
            DROP TRIGGER IF EXISTS items_ai;
            DROP TRIGGER IF EXISTS items_ad;
            DROP TRIGGER IF EXISTS items_au;
            DROP TABLE IF EXISTS items_fts;
            CREATE VIRTUAL TABLE items_fts USING fts5(
                title,
                summary,
                translated_title,
                translated_summary,
                source_name,
                tags,
                content='items',
                content_rowid='id',
                tokenize='trigram'
            );
            CREATE TRIGGER items_ai AFTER INSERT ON items BEGIN
                INSERT INTO items_fts(rowid, title, summary, translated_title, translated_summary, source_name, tags)
                VALUES (new.id, new.title, new.summary, new.translated_title, new.translated_summary, new.source_name, new.tags);
            END;
            CREATE TRIGGER items_ad AFTER DELETE ON items BEGIN
                INSERT INTO items_fts(items_fts, rowid, title, summary, translated_title, translated_summary, source_name, tags)
                VALUES ('delete', old.id, old.title, old.summary, old.translated_title, old.translated_summary, old.source_name, old.tags);
            END;
            CREATE TRIGGER items_au AFTER UPDATE ON items BEGIN
                INSERT INTO items_fts(items_fts, rowid, title, summary, translated_title, translated_summary, source_name, tags)
                VALUES ('delete', old.id, old.title, old.summary, old.translated_title, old.translated_summary, old.source_name, old.tags);
                INSERT INTO items_fts(rowid, title, summary, translated_title, translated_summary, source_name, tags)
                VALUES (new.id, new.title, new.summary, new.translated_title, new.translated_summary, new.source_name, new.tags);
            END;
            INSERT INTO items_fts(items_fts) VALUES('rebuild');
            "#,
        )?;
        Ok(())
    }

    fn ensure_fulltext_columns(&self) -> Result<()> {
        if !self.has_column("items", "full_text")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN full_text TEXT;")?;
        }
        if !self.has_column("items", "full_text_at")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN full_text_at TEXT;")?;
        }
        if !self.has_column("items", "full_text_error")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN full_text_error TEXT;")?;
        }
        Ok(())
    }

    fn ensure_llm_columns(&self) -> Result<()> {
        if !self.has_column("items", "llm_summary")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN llm_summary TEXT;")?;
        }
        if !self.has_column("items", "llm_at")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN llm_at TEXT;")?;
        }
        if !self.has_column("items", "llm_error")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN llm_error TEXT;")?;
        }
        self.conn
            .execute_batch("CREATE INDEX IF NOT EXISTS idx_items_llm_at ON items(llm_at);")?;
        Ok(())
    }

    fn has_column(&self, table: &str, col: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
            params![table, col],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    fn ensure_sort_at(&self) -> Result<()> {
        if !self.has_column("items", "sort_at")? {
            self.conn
                .execute_batch("ALTER TABLE items ADD COLUMN sort_at TEXT;")?;
        }
        self.conn
            .execute_batch("CREATE INDEX IF NOT EXISTS idx_items_sort_at ON items(sort_at);")?;
        let mut stmt = self
            .conn
            .prepare("SELECT id, published_at, ingested_at, sort_at FROM items")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut updates = Vec::new();
        for row in rows {
            let (id, published, ingested, existing) = row?;
            let ts = published
                .as_deref()
                .and_then(parse_rfc3339)
                .or_else(|| parse_rfc3339(&ingested))
                .unwrap_or_else(Utc::now);
            let key = sort_key(ts);
            if existing.as_deref() != Some(key.as_str()) {
                updates.push((id, key));
            }
        }
        drop(stmt);
        if !updates.is_empty() {
            let tx = self.conn.unchecked_transaction()?;
            {
                let mut u = tx.prepare("UPDATE items SET sort_at = ?1 WHERE id = ?2")?;
                for (id, key) in &updates {
                    u.execute(params![key, id])?;
                }
            }
            tx.commit()?;
        }
        Ok(())
    }

    pub fn upsert_many(&mut self, items: &[RawItem]) -> Result<IngestStats> {
        let mut stats = IngestStats {
            fetched: items.len(),
            inserted: 0,
            duplicates: 0,
        };
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                r#"
                INSERT OR IGNORE INTO items
                    (source_id, source_name, title, url, published_at, ingested_at,
                     summary, language, tags, content_hash, sort_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                "#,
            )?;
            let now = Utc::now();
            let now_s = now.to_rfc3339();
            for it in items {
                let published = it.published_at.map(|t| t.to_rfc3339());
                let tags = it.tags.join(",");
                let sort_at = sort_key(it.published_at.unwrap_or(now));
                let n = stmt.execute(params![
                    it.source_id,
                    it.source_name,
                    it.title,
                    it.url,
                    published,
                    now_s,
                    it.summary,
                    it.language,
                    tags,
                    it.content_hash,
                    sort_at,
                ])?;
                if n == 0 {
                    stats.duplicates += 1;
                } else {
                    stats.inserted += 1;
                }
            }
        }
        tx.commit()?;
        Ok(stats)
    }

    pub fn search(&self, filter: &ItemFilter) -> Result<Vec<StoredItem>> {
        let mut sql = format!(
            r#"
            SELECT items.id, items.source_id, items.source_name, items.title, items.url,
                   items.published_at, items.ingested_at, items.summary, items.language,
                   items.tags, items.content_hash, {}
            FROM items
            "#,
            self.extra_select("items.")
        );
        let mut conds: Vec<String> = Vec::new();
        let mut vals: Vec<Value> = Vec::new();

        let groups = filter
            .query
            .as_deref()
            .map(crate::aliases::query_groups)
            .unwrap_or_default();
        if !groups.is_empty() {
            // FTS5 trigram 对少于 3 个字符的词无法匹配；含短词的别名组改用 LIKE，组内 OR。
            let fts_ok: Vec<&Vec<String>> = groups
                .iter()
                .filter(|g| crate::aliases::group_is_fts_safe(g))
                .collect();
            let like_groups: Vec<&Vec<String>> = groups
                .iter()
                .filter(|g| !crate::aliases::group_is_fts_safe(g))
                .collect();
            if !fts_ok.is_empty() {
                let owned: Vec<Vec<String>> = fts_ok.iter().map(|g| (*g).clone()).collect();
                sql.push_str(" JOIN items_fts ON items.id = items_fts.rowid ");
                vals.push(Value::Text(crate::aliases::fts_groups(&owned)));
                conds.push(format!("items_fts MATCH ?{}", vals.len()));
            }
            for g in like_groups {
                let mut marks = Vec::new();
                for t in g {
                    vals.push(Value::Text(like_contains(t)));
                    marks.push(format!(
                        "(IFNULL(items.title,'') || ' ' || IFNULL(items.summary,'') || ' ' || IFNULL(items.translated_title,'') || ' ' || IFNULL(items.translated_summary,'') LIKE ?{} ESCAPE '\\')",
                        vals.len()
                    ));
                }
                if marks.len() == 1 {
                    conds.push(marks.pop().unwrap());
                } else if !marks.is_empty() {
                    conds.push(format!("({})", marks.join(" OR ")));
                }
            }
        }
        let mut tag_list: Vec<String> = filter.tags.clone();
        if let Some(tag) = filter.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !tag_list.iter().any(|t| t == tag) {
                tag_list.push(tag.to_string());
            }
        }
        if !tag_list.is_empty() {
            let mut marks = Vec::new();
            for tag in &tag_list {
                vals.push(Value::Text(format!("%,{tag},%")));
                marks.push(format!(
                    "',' || IFNULL(items.tags,'') || ',' LIKE ?{}",
                    vals.len()
                ));
            }
            conds.push(format!("({})", marks.join(" OR ")));
        }
        if !filter.sources.is_empty() {
            let mut marks = Vec::new();
            for s in &filter.sources {
                let id = s.trim();
                if id.is_empty() {
                    continue;
                }
                vals.push(Value::Text(id.to_string()));
                marks.push(format!("?{}", vals.len()));
            }
            if !marks.is_empty() {
                conds.push(format!("items.source_id IN ({})", marks.join(",")));
            }
        }
        if let Some(lang) = filter.lang.as_deref().filter(|s| !s.is_empty()) {
            let prefix = lang.to_ascii_lowercase();
            vals.push(Value::Text(format!("{prefix}%")));
            conds.push(format!(
                "lower(IFNULL(items.language,'')) LIKE ?{}",
                vals.len()
            ));
        }
        if let Some(since) = filter.since {
            vals.push(Value::Text(sort_key(since)));
            conds.push(format!("items.sort_at >= ?{}", vals.len()));
        }
        if let Some(until) = filter.until {
            vals.push(Value::Text(sort_key(until)));
            conds.push(format!("items.sort_at < ?{}", vals.len()));
        }
        if !conds.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conds.join(" AND "));
        }
        sql.push_str(" ORDER BY items.sort_at DESC, items.id DESC");
        if let Some(limit) = filter.limit {
            vals.push(Value::Integer(limit as i64));
            sql.push_str(&format!(" LIMIT ?{}", vals.len()));
        }

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(vals.iter()), map_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_by_id(&self, id: i64) -> Result<Option<StoredItem>> {
        let sql = format!(
            r#"
            SELECT id, source_id, source_name, title, url,
                   published_at, ingested_at, summary, language, tags, content_hash,
                   {}
            FROM items WHERE id = ?1
            "#,
            self.extra_select("")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let item = stmt.query_row(params![id], map_row).optional()?;
        Ok(item)
    }

    pub fn get_by_url(&self, url: &str) -> Result<Option<StoredItem>> {
        let norm = normalize_url(url);
        let sql = format!(
            r#"
            SELECT id, source_id, source_name, title, url,
                   published_at, ingested_at, summary, language, tags, content_hash,
                   {}
            FROM items WHERE url = ?1 OR url = ?2
            "#,
            self.extra_select("")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let item = stmt.query_row(params![url, norm], map_row).optional()?;
        Ok(item)
    }

    pub fn count(&self) -> Result<i64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
        Ok(n)
    }

    pub fn source_counts(&self) -> Result<Vec<(String, i64, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT source_id, COUNT(*), MAX(sort_at)
            FROM items GROUP BY source_id ORDER BY 2 DESC
            "#,
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn lang_counts(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT IFNULL(language,'?'), COUNT(*) FROM items GROUP BY 1 ORDER BY 2 DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn tag_counts(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT tags FROM items WHERE tags IS NOT NULL AND tags != ''")?;
        let mut map: BTreeMap<String, i64> = BTreeMap::new();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for tags in rows {
            for t in tags?.split(',') {
                let t = t.trim();
                if !t.is_empty() {
                    *map.entry(t.to_string()).or_insert(0) += 1;
                }
            }
        }
        let mut out: Vec<_> = map.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(out)
    }

    pub fn latest_published(&self) -> Result<Option<DateTime<Utc>>> {
        self.max_time("SELECT MAX(published_at) FROM items WHERE published_at IS NOT NULL")
    }

    pub fn latest_ingested(&self) -> Result<Option<DateTime<Utc>>> {
        self.max_time("SELECT MAX(ingested_at) FROM items")
    }

    fn max_time(&self, sql: &str) -> Result<Option<DateTime<Utc>>> {
        let s: Option<String> = self
            .conn
            .query_row(sql, [], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(s.as_deref().and_then(parse_rfc3339))
    }

    pub fn count_before(&self, cutoff: DateTime<Utc>) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM items WHERE sort_at < ?1",
            params![sort_key(cutoff)],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    pub fn items_before(&self, cutoff: DateTime<Utc>) -> Result<Vec<StoredItem>> {
        self.search(&ItemFilter {
            until: Some(cutoff),
            ..Default::default()
        })
    }

    /// 分批删除并提交，避免一次超大事务长时间锁写。FTS 由触发器维护。
    pub fn delete_ids_batched(&mut self, ids: &[i64], batch: usize) -> Result<usize> {
        let batch = batch.max(1);
        let mut total = 0;
        for chunk in ids.chunks(batch) {
            let tx = self.conn.transaction()?;
            {
                let mut stmt = tx.prepare("DELETE FROM items WHERE id = ?1")?;
                for id in chunk {
                    total += stmt.execute(params![id])?;
                }
            }
            tx.commit()?;
        }
        Ok(total)
    }

    /// 写入完整条目（含原始时间），用于周切片 sidecar 索引库。
    pub fn insert_stored_items(&mut self, rows: &[StoredItem]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                r#"
                INSERT OR IGNORE INTO items
                    (id, source_id, source_name, title, url, published_at, ingested_at,
                     summary, language, tags, content_hash, sort_at, llm_summary, llm_at,
                     full_text, full_text_at, translated_title, translated_summary, translate_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                "#,
            )?;
            let mut stmt_noid = tx.prepare(
                r#"
                INSERT OR IGNORE INTO items
                    (source_id, source_name, title, url, published_at, ingested_at,
                     summary, language, tags, content_hash, sort_at, llm_summary, llm_at,
                     full_text, full_text_at, translated_title, translated_summary, translate_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
                "#,
            )?;
            for it in rows {
                let published = it.published_at.map(|t| t.to_rfc3339());
                let ingested = it.ingested_at.to_rfc3339();
                let tags = it.tags.join(",");
                let sk = sort_key(it.published_at.unwrap_or(it.ingested_at));
                let llm_at = it.llm_at.map(|t| t.to_rfc3339());
                let ft_at = it.full_text_at.map(|t| t.to_rfc3339());
                let tr_at = it.translate_at.map(|t| t.to_rfc3339());
                if it.id > 0 {
                    stmt.execute(params![
                        it.id,
                        it.source_id,
                        it.source_name,
                        it.title,
                        it.url,
                        published,
                        ingested,
                        it.summary,
                        it.language,
                        tags,
                        it.content_hash,
                        sk,
                        it.llm_summary,
                        llm_at,
                        it.full_text,
                        ft_at,
                        it.translated_title,
                        it.translated_summary,
                        tr_at,
                    ])?;
                } else {
                    stmt_noid.execute(params![
                        it.source_id,
                        it.source_name,
                        it.title,
                        it.url,
                        published,
                        ingested,
                        it.summary,
                        it.language,
                        tags,
                        it.content_hash,
                        sk,
                        it.llm_summary,
                        llm_at,
                        it.full_text,
                        ft_at,
                        it.translated_title,
                        it.translated_summary,
                        tr_at,
                    ])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn urls_and_hashes(&self) -> Result<std::collections::HashSet<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT url, content_hash FROM items")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::HashSet::new();
        for r in rows {
            out.insert(r?);
        }
        Ok(out)
    }

    /// 待模型增强的条目（热库）。默认只取未处理且尚无关键词标签的。
    pub fn pending_enrich(
        &self,
        sources: &[String],
        only_untagged: bool,
        redo: bool,
        limit: Option<usize>,
    ) -> Result<Vec<PendingEnrich>> {
        let mut sql = String::from(
            "SELECT id, source_id, title, summary, tags FROM items WHERE 1=1",
        );
        let mut vals: Vec<Value> = Vec::new();
        if !redo {
            sql.push_str(" AND llm_at IS NULL");
        }
        if only_untagged {
            sql.push_str(" AND (tags IS NULL OR tags = '')");
        }
        if !sources.is_empty() {
            let marks: Vec<String> = sources
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", vals.len() + i + 1))
                .collect();
            for s in sources {
                vals.push(Value::Text(s.clone()));
            }
            sql.push_str(&format!(" AND source_id IN ({})", marks.join(",")));
        }
        sql.push_str(" ORDER BY sort_at DESC, id DESC");
        if let Some(n) = limit {
            vals.push(Value::Integer(n as i64));
            sql.push_str(&format!(" LIMIT ?{}", vals.len()));
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(vals.iter()), |r| {
            let tags: String = r.get::<_, Option<String>>(4)?.unwrap_or_default();
            Ok(PendingEnrich {
                id: r.get(0)?,
                source_id: r.get(1)?,
                title: r.get(2)?,
                summary: r.get(3)?,
                tags: if tags.is_empty() {
                    Vec::new()
                } else {
                    tags.split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect()
                },
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// 批量写入模型结果：标签合并进 tags（去重），写入 llm_summary 与 llm_at。
    pub fn apply_enrich_batch(
        &mut self,
        rows: &[(i64, Vec<String>, Option<String>)],
        now: DateTime<Utc>,
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut updated = 0usize;
        {
            let mut sel = tx.prepare("SELECT tags FROM items WHERE id = ?1")?;
            let mut upd = tx.prepare(
                "UPDATE items SET tags = ?1, llm_summary = ?2, llm_at = ?3, llm_error = NULL WHERE id = ?4",
            )?;
            let now_s = now.to_rfc3339();
            for (id, new_tags, summary) in rows {
                let cur: Option<String> = sel
                    .query_row(params![id], |r| r.get::<_, Option<String>>(0))
                    .optional()?
                    .flatten();
                let mut merged: Vec<String> = cur
                    .unwrap_or_default()
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .collect();
                for t in new_tags {
                    if !merged.iter().any(|x| x == t) {
                        merged.push(t.clone());
                    }
                }
                let tags = merged.join(",");
                let n = upd.execute(params![tags, summary, now_s, id])?;
                if n > 0 {
                    updated += 1;
                }
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn mark_llm_error(&self, ids: &[i64], msg: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare("UPDATE items SET llm_error = ?1 WHERE id = ?2")?;
        let short: String = msg.chars().take(300).collect();
        for id in ids {
            stmt.execute(params![short, id])?;
        }
        Ok(())
    }

    /// 待抓取原文的条目（热库）。默认跳过已成功或已记录不支持/失败错误的条目。
    pub fn pending_fulltext(
        &self,
        sources: &[String],
        retry: bool,
        limit: Option<usize>,
    ) -> Result<Vec<PendingFulltext>> {
        let mut sql = String::from(
            "SELECT id, source_id, title, url FROM items WHERE full_text IS NULL",
        );
        if !retry {
            sql.push_str(" AND full_text_error IS NULL");
        }
        let mut vals: Vec<Value> = Vec::new();
        if !sources.is_empty() {
            let marks: Vec<String> = sources
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", vals.len() + i + 1))
                .collect();
            for s in sources {
                vals.push(Value::Text(s.clone()));
            }
            sql.push_str(&format!(" AND source_id IN ({})", marks.join(",")));
        }
        sql.push_str(" ORDER BY sort_at DESC, id DESC");
        if let Some(n) = limit {
            vals.push(Value::Integer(n as i64));
            sql.push_str(&format!(" LIMIT ?{}", vals.len()));
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(vals.iter()), |r| {
            Ok(PendingFulltext {
                id: r.get(0)?,
                source_id: r.get(1)?,
                title: r.get(2)?,
                url: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn apply_fulltext_batch(
        &mut self,
        rows: &[(i64, String)],
        now: DateTime<Utc>,
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut updated = 0usize;
        {
            let mut upd = tx.prepare(
                "UPDATE items SET full_text = ?1, full_text_at = ?2, full_text_error = NULL WHERE id = ?3",
            )?;
            let now_s = now.to_rfc3339();
            for (id, text) in rows {
                let n = upd.execute(params![text, now_s, id])?;
                if n > 0 {
                    updated += 1;
                }
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn mark_fulltext_error(&self, ids: &[i64], msg: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare("UPDATE items SET full_text_error = ?1 WHERE id = ?2")?;
        let short: String = msg.chars().take(300).collect();
        for id in ids {
            stmt.execute(params![short, id])?;
        }
        Ok(())
    }

    /// 待翻译的条目（热库）。默认跳过已成功、已记录错误以及已经是目标语言的条目。
    /// `force=true` 时重新处理已处理过或失败过的条目。
    pub fn pending_translate(
        &self,
        sources: &[String],
        force: bool,
        limit: Option<usize>,
        target_lang: &str,
    ) -> Result<Vec<PendingTranslate>> {
        let mut sql = String::from(
            "SELECT id, source_id, IFNULL(language,''), title, summary FROM items WHERE 1=1",
        );
        let mut vals: Vec<Value> = Vec::new();
        if !force {
            sql.push_str(" AND translate_at IS NULL AND translate_error IS NULL");
        }
        // 目标语言本身不需要翻译（如 zh / zh-CN / Chinese）。
        let target = target_lang.trim().to_ascii_lowercase();
        let primary = target
            .split(|c| c == '-' || c == '_')
            .next()
            .unwrap_or("")
            .to_string();
        let names: Vec<String> = match primary.as_str() {
            "zh" => vec!["zh%".into(), "chinese%".into()],
            "en" => vec!["en%".into(), "english%".into()],
            "ja" => vec!["ja%".into(), "japanese%".into()],
            "ko" => vec!["ko%".into(), "korean%".into()],
            "" => Vec::new(),
            p => vec![format!("{p}%")],
        };
        for pat in names {
            vals.push(Value::Text(pat));
            sql.push_str(&format!(
                " AND lower(IFNULL(language,'')) NOT LIKE ?{}",
                vals.len()
            ));
        }
        if !sources.is_empty() {
            let marks: Vec<String> = sources
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", vals.len() + i + 1))
                .collect();
            for s in sources {
                vals.push(Value::Text(s.clone()));
            }
            sql.push_str(&format!(" AND source_id IN ({})", marks.join(",")));
        }
        sql.push_str(" ORDER BY sort_at DESC, id DESC");
        if let Some(n) = limit {
            vals.push(Value::Integer(n as i64));
            sql.push_str(&format!(" LIMIT ?{}", vals.len()));
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(vals.iter()), |r| {
            Ok(PendingTranslate {
                id: r.get(0)?,
                source_id: r.get(1)?,
                language: r.get(2)?,
                title: r.get(3)?,
                summary: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// 批量写入译文并清除错误标记。
    pub fn apply_translate_batch(
        &mut self,
        rows: &[(i64, Option<String>, Option<String>)],
        now: DateTime<Utc>,
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut updated = 0usize;
        {
            let mut upd = tx.prepare(
                "UPDATE items SET translated_title = ?1, translated_summary = ?2, translate_at = ?3, translate_error = NULL WHERE id = ?4",
            )?;
            let now_s = now.to_rfc3339();
            for (id, title, summary) in rows {
                let n = upd.execute(params![title, summary, now_s, id])?;
                if n > 0 {
                    updated += 1;
                }
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn mark_translate_error(&self, ids: &[i64], msg: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare("UPDATE items SET translate_error = ?1 WHERE id = ?2")?;
        let short: String = msg.chars().take(300).collect();
        for id in ids {
            stmt.execute(params![short, id])?;
        }
        Ok(())
    }

    pub fn prune(&mut self, before: DateTime<Utc>, dry_run: bool) -> Result<usize> {
        let cutoff = sort_key(before);
        if dry_run {
            let n: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM items WHERE sort_at < ?1",
                params![cutoff],
                |r| r.get(0),
            )?;
            return Ok(n as usize);
        }
        let n = self
            .conn
            .execute("DELETE FROM items WHERE sort_at < ?1", params![cutoff])?;
        Ok(n)
    }

    pub fn vacuum(&self) -> Result<()> {
        self.conn.execute_batch("VACUUM;")?;
        Ok(())
    }
}

fn map_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredItem> {
    let published: Option<String> = r.get(5)?;
    let ingested: String = r.get(6)?;
    let tags: String = r.get::<_, Option<String>>(9)?.unwrap_or_default();
    Ok(StoredItem {
        id: r.get(0)?,
        source_id: r.get(1)?,
        source_name: r.get(2)?,
        title: r.get(3)?,
        url: r.get(4)?,
        published_at: published.as_deref().and_then(parse_rfc3339),
        ingested_at: parse_rfc3339(&ingested).unwrap_or_else(Utc::now),
        summary: r.get(7)?,
        language: r.get(8)?,
        tags: if tags.is_empty() {
            Vec::new()
        } else {
            tags.split(',')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect()
        },
        content_hash: r.get(10)?,
        llm_summary: r.get(11)?,
        llm_at: r
            .get::<_, Option<String>>(12)?
            .as_deref()
            .and_then(parse_rfc3339),
        full_text: r.get(13)?,
        full_text_at: r
            .get::<_, Option<String>>(14)?
            .as_deref()
            .and_then(parse_rfc3339),
        translated_title: r.get(15)?,
        translated_summary: r.get(16)?,
        translate_at: r
            .get::<_, Option<String>>(17)?
            .as_deref()
            .and_then(parse_rfc3339),
        translate_error: r.get(18)?,
        origin: ItemOrigin::Live,
    })
}

/// 把用户查询拆成词，去掉 FTS 特殊符号。
pub fn query_terms(q: &str) -> Vec<String> {
    q.split_whitespace()
        .map(|t| t.replace('"', " ").replace('\'', " "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t != "*" && t != "AND" && t != "OR" && t != "NOT")
        .collect()
}

/// 把用户查询收成对 FTS5 trigram 安全的短语列表（AND）。
pub fn sanitize_fts(q: &str) -> String {
    fts_and(&query_terms(q))
}

fn fts_and(terms: &[String]) -> String {
    terms.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(" AND ")
}

fn like_contains(term: &str) -> String {
    let escaped = term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}



/// 与热库 SQL 过滤等价的内存判断，供归档 sidecar 结果再过滤或测试使用。
pub fn item_matches(it: &StoredItem, filter: &ItemFilter) -> bool {
    let event = it.published_at.unwrap_or(it.ingested_at);
    if let Some(since) = filter.since {
        if event < since {
            return false;
        }
    }
    if let Some(until) = filter.until {
        if event >= until {
            return false;
        }
    }
    if !filter.sources.is_empty()
        && !filter.sources.iter().any(|s| s.trim() == it.source_id)
    {
        return false;
    }
    if let Some(lang) = filter.lang.as_deref().filter(|s| !s.is_empty()) {
        if !it
            .language
            .to_ascii_lowercase()
            .starts_with(&lang.to_ascii_lowercase())
        {
            return false;
        }
    }
    let mut tags = filter.tags.clone();
    if let Some(t) = filter.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !tags.iter().any(|x| x == t) {
            tags.push(t.to_string());
        }
    }
    if !tags.is_empty() && !tags.iter().any(|t| it.tags.iter().any(|x| x == t)) {
        return false;
    }
    if let Some(q) = filter.query.as_deref() {
        let groups = crate::aliases::query_groups(q);
        if !groups.is_empty() {
            let hay = format!(
                "{} {} {} {}",
                it.title,
                it.summary.as_deref().unwrap_or(""),
                it.translated_title.as_deref().unwrap_or(""),
                it.translated_summary.as_deref().unwrap_or("")
            );
            if !crate::aliases::haystack_matches(&hay, &groups) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RawItem;
    use chrono::{DateTime, TimeZone, Utc};

    fn item(title: &str, url: &str, tags: &[&str], lang: &str, source: &str) -> RawItem {
        RawItem {
            source_id: source.into(),
            source_name: "测试源".into(),
            title: title.into(),
            url: url.into(),
            published_at: Some(Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap()),
            summary: Some("一条测试摘要".into()),
            language: lang.into(),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            content_hash: format!("h-{url}"),
        }
    }

    #[test]
    fn dedup_fts_filters_and_prune() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("t.db")).unwrap();
        let a = item("WTI 原油大涨", "https://ex.com/a", &["oil"], "zh", "oilprice");
        let b = a.clone();
        let c = item("黄金下跌", "https://ex.com/c", &["gold"], "zh", "wgc");
        let d = item("Nasdaq droops", "https://ex.com/d", &["tech"], "en", "cnbc_top");
        let s1 = store.upsert_many(&[a, b, c, d]).unwrap();
        assert_eq!(s1.inserted, 3);
        assert_eq!(s1.duplicates, 1);

        let hits = store
            .search(&ItemFilter { query: Some("原油".into()), limit: Some(10), ..Default::default() })
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].title.contains("原油"));

        let gold = store
            .search(&ItemFilter { tag: Some("gold".into()), limit: Some(10), ..Default::default() })
            .unwrap();
        assert_eq!(gold.len(), 1);

        let en = store
            .search(&ItemFilter { lang: Some("en".into()), limit: Some(10), ..Default::default() })
            .unwrap();
        assert_eq!(en.len(), 1);
        assert_eq!(en[0].source_id, "cnbc_top");

        let one = store
            .search(&ItemFilter {
                sources: vec!["wgc".into()],
                limit: Some(10),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(one.len(), 1);

        let by_id = store.get_by_id(hits[0].id).unwrap().unwrap();
        assert_eq!(by_id.url, "https://ex.com/a");
        let by_url = store.get_by_url("https://ex.com/c").unwrap().unwrap();
        assert_eq!(by_url.title, "黄金下跌");

        let tags = store.tag_counts().unwrap();
        assert!(tags.iter().any(|(t, n)| t == "oil" && *n == 1));

        let cut = Utc.with_ymd_and_hms(2026, 12, 2, 0, 0, 0).unwrap();
        let dry = store.prune(cut, true).unwrap();
        assert_eq!(dry, 3);
        let gone = store.prune(cut, false).unwrap();
        assert_eq!(gone, 3);
        assert_eq!(store.count().unwrap(), 0);
    }


    fn item_at(title: &str, url: &str, tags: &[&str], published: DateTime<Utc>) -> RawItem {
        RawItem {
            source_id: "t".into(),
            source_name: "测试源".into(),
            title: title.into(),
            url: url.into(),
            published_at: Some(published),
            summary: None,
            language: "zh".into(),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            content_hash: format!("h-{url}"),
        }
    }

    #[test]
    fn minute_window_and_tag_filter() {
        // 上海 2026-12-01 14:00-16:30
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("w.db")).unwrap();
        let t1400 = Utc.with_ymd_and_hms(2026, 12, 1, 6, 0, 0).unwrap(); // 14:00 CST
        let t1500 = Utc.with_ymd_and_hms(2026, 12, 1, 7, 0, 0).unwrap(); // 15:00 CST
        let t1630 = Utc.with_ymd_and_hms(2026, 12, 1, 8, 30, 0).unwrap(); // 16:30 CST
        let t1631 = Utc.with_ymd_and_hms(2026, 12, 1, 8, 31, 0).unwrap(); // 16:31 CST
        store
            .upsert_many(&[
                item_at("原油 14:00", "https://ex.com/1400", &["oil"], t1400),
                item_at("原油 15:00", "https://ex.com/1500", &["oil"], t1500),
                item_at("黄金 15:00", "https://ex.com/g1500", &["gold"], t1500),
                item_at("原油 16:30", "https://ex.com/1630", &["oil"], t1630),
                item_at("原油 16:31", "https://ex.com/1631", &["oil"], t1631),
            ])
            .unwrap();

        let since = Utc.with_ymd_and_hms(2026, 12, 1, 6, 0, 0).unwrap();
        let until = Utc.with_ymd_and_hms(2026, 12, 1, 8, 31, 0).unwrap(); // 16:31 exclusive
        let oil = store
            .search(&ItemFilter {
                tags: vec!["oil".into()],
                since: Some(since),
                until: Some(until),
                limit: Some(20),
                ..Default::default()
            })
            .unwrap();
        let urls: Vec<_> = oil.iter().map(|i| i.url.as_str()).collect();
        assert_eq!(urls, vec!["https://ex.com/1630", "https://ex.com/1500", "https://ex.com/1400"]);
        assert!(oil.iter().all(|i| i.tags.contains(&"oil".to_string())));
        assert!(!oil.iter().any(|i| i.url.contains("g1500") || i.url.contains("1631")));
    }

    #[test]
    fn source_and_keyword_filter() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("s.db")).unwrap();
        store
            .upsert_many(&[
                item("油价暴涨 WTI", "https://ex.com/op1", &["oil"], "zh", "oilprice"),
                item("油价点评", "https://ex.com/bbc1", &["oil"], "zh", "bbc_business"),
                item("科技股下跌", "https://ex.com/op2", &["tech"], "zh", "oilprice"),
            ])
            .unwrap();
        let hits = store
            .search(&ItemFilter {
                query: Some("油价".into()),
                sources: vec!["oilprice".into()],
                limit: Some(20),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://ex.com/op1");
        assert_eq!(hits[0].source_id, "oilprice");
    }

    #[test]
    fn search_hot_window_is_snappy() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("bench.db")).unwrap();
        let base = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let mut batch = Vec::with_capacity(20000);
        for i in 0..20000 {
            let ts = base + chrono::Duration::seconds(i);
            batch.push(item_at(
                if i % 17 == 0 { "原油库存下降 WTI" } else { "日常市场快讯" },
                &format!("https://ex.com/b{i}"),
                if i % 17 == 0 { &["oil"] } else { &["macro"] },
                ts,
            ));
        }
        store.upsert_many(&batch).unwrap();
        let t0 = std::time::Instant::now();
        let hits = store
            .search(&ItemFilter {
                query: Some("原油".into()),
                since: Some(base),
                until: Some(base + chrono::Duration::hours(6)),
                limit: Some(20),
                ..Default::default()
            })
            .unwrap();
        let elapsed = t0.elapsed();
        assert!(!hits.is_empty());
        assert!(
            elapsed.as_millis() < 1500,
            "热库 2 万条窗口检索过慢: {elapsed:?}"
        );
    }

    #[test]
    fn chinese_query_hits_english_title() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("s.db")).unwrap();
        store
            .upsert_many(&[item(
                "DeepSeek Opens Production Inference Code for Huawei Ascend Chips",
                "https://ex.com/ascend",
                &["tech"],
                "en",
                "gnews_deepseek",
            )])
            .unwrap();
        for q in ["深度求索", "昇腾", "开源昇腾推理代码", "DeepSeek开源昇腾推理代码", "华为"] {
            let hits = store
                .search(&ItemFilter {
                    query: Some(q.into()),
                    limit: Some(10),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(hits.len(), 1, "query {q} missed English title");
            assert_eq!(hits[0].url, "https://ex.com/ascend");
        }
        let miss = store
            .search(&ItemFilter {
                query: Some("原油".into()),
                limit: Some(10),
                ..Default::default()
            })
            .unwrap();
        assert!(miss.is_empty());
    }

}
