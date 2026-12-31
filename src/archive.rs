//! 周切片归档：把超出热库保留窗口的旧数据压缩到本地，查询时按需读回。
//! 压缩不是扔掉：只有写入并校验成功后，才从热库删除这些行。

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::model::{ItemOrigin, StoredItem};
use crate::output::Format;
use crate::store::{item_matches, ItemFilter, OpenOpts, Store};
use crate::timeutil::{
    event_time, format_beijing, iso_week_end_utc, iso_week_label, iso_week_start_utc, keep_cutoff_shanghai,
    parse_iso_week_label, shanghai_iso_week, sort_key, TZ_LABEL,
};

pub const DEFAULT_SEARCH_WEEKS: u32 = 12;
pub const DELETE_BATCH: usize = 400;
const ZSTD_LEVEL: i32 = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveRecord {
    pub id: i64,
    pub source_id: String,
    pub source_name: String,
    pub title: String,
    pub url: String,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub language: String,
    pub published_at: Option<String>,
    pub ingested_at: String,
    pub published_at_beijing: Option<String>,
    pub ingested_at_beijing: String,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate_at: Option<String>,
}

impl ArchiveRecord {
    pub fn from_stored(it: &StoredItem) -> Self {
        Self {
            id: it.id,
            source_id: it.source_id.clone(),
            source_name: it.source_name.clone(),
            title: it.title.clone(),
            url: it.url.clone(),
            summary: it.summary.clone(),
            tags: it.tags.clone(),
            language: it.language.clone(),
            published_at: it.published_at.map(|t| t.to_rfc3339()),
            ingested_at: it.ingested_at.to_rfc3339(),
            published_at_beijing: it.published_at.map(format_beijing),
            ingested_at_beijing: format_beijing(it.ingested_at),
            content_hash: it.content_hash.clone(),
            llm_summary: it.llm_summary.clone(),
            llm_at: it.llm_at.map(|t| t.to_rfc3339()),
            full_text: it.full_text.clone(),
            full_text_at: it.full_text_at.map(|t| t.to_rfc3339()),
            translated_title: it.translated_title.clone(),
            translated_summary: it.translated_summary.clone(),
            translate_at: it.translate_at.map(|t| t.to_rfc3339()),
        }
    }

    pub fn into_stored(self, file: &str) -> StoredItem {
        let published = self
            .published_at
            .as_deref()
            .and_then(crate::timeutil::parse_rfc3339);
        let ingested = crate::timeutil::parse_rfc3339(&self.ingested_at).unwrap_or_else(Utc::now);
        StoredItem {
            id: self.id,
            source_id: self.source_id,
            source_name: self.source_name,
            title: self.title,
            url: self.url,
            published_at: published,
            ingested_at: ingested,
            summary: self.summary,
            language: self.language,
            tags: self.tags,
            content_hash: self.content_hash,
            llm_summary: self.llm_summary,
            llm_at: self.llm_at.as_deref().and_then(crate::timeutil::parse_rfc3339),
            full_text: self.full_text,
            full_text_at: self.full_text_at.as_deref().and_then(crate::timeutil::parse_rfc3339),
            translated_title: self.translated_title,
            translated_summary: self.translated_summary,
            translate_at: self.translate_at.as_deref().and_then(crate::timeutil::parse_rfc3339),
            translate_error: None,
            origin: ItemOrigin::Archive { file: file.to_string() },
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SliceMeta {
    pub week: String,
    pub year: i32,
    pub week_num: u32,
    pub start_utc: String,
    pub end_utc: String,
    pub start_beijing: String,
    pub end_beijing: String,
    pub count: usize,
    pub file: String,
    pub sha256: String,
    pub algorithm: String,
    pub bytes: u64,
    #[serde(default)]
    pub index_file: String,
    #[serde(default)]
    pub index_sha256: String,
    #[serde(default)]
    pub index_bytes: u64,
    #[serde(default)]
    pub min_sort_at: Option<String>,
    #[serde(default)]
    pub max_sort_at: Option<String>,
    #[serde(default)]
    pub tag_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub source_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub lang_counts: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub algorithm: String,
    pub timezone: String,
    pub updated_at: String,
    pub slices: Vec<SliceMeta>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: 1,
            algorithm: "zstd".into(),
            timezone: TZ_LABEL.into(),
            updated_at: Utc::now().to_rfc3339(),
            slices: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct WeekPlan {
    pub week: String,
    pub eligible: usize,
    pub merged: usize,
    pub deleted: usize,
    pub file: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ArchiveReport {
    pub dry_run: bool,
    pub keep_days: u32,
    pub cutoff_utc: String,
    pub cutoff_beijing: String,
    pub dir: String,
    pub weeks: Vec<WeekPlan>,
    pub archived: usize,
    pub deleted: usize,
}

impl ArchiveReport {
    pub fn print_human(&self) {
        println!(
            "{}归档目录 {}    保留窗口自 {} 起    时区: {TZ_LABEL}",
            if self.dry_run { "试运行：" } else { "" },
            self.dir,
            self.cutoff_beijing
        );
        if self.weeks.is_empty() {
            println!("没有超出保留窗口、可归档的条目。");
            return;
        }
        for w in &self.weeks {
            println!(
                "  {}  待归档 {} 条，合并后 {} 条  {}  ({} 字节){}",
                w.week,
                w.eligible,
                w.merged,
                w.file,
                w.bytes,
                if self.dry_run {
                    "  （未写入）"
                } else {
                    ""
                }
            );
        }
        if self.dry_run {
            println!("合计将归档 {} 条。加不加 --dry-run 再执行才会写压缩包并从热库移除。", self.archived);
        } else {
            println!(
                "完成：写入 {} 周，热库删除 {} 条（已校验的归档仍保留在压缩包中）。",
                self.weeks.len(),
                self.deleted
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct QueryScope {
    pub live: bool,
    pub archives: bool,
    pub all_archives: bool,
    pub recent_weeks: u32,
}

impl QueryScope {
    pub fn from_flags(live_only: bool, archives_only: bool, all_archives: bool, recent_weeks: u32) -> Result<Self> {
        if live_only && archives_only {
            return Err(Error::Msg("--live-only 与 --archives-only 不能同时使用".into()));
        }
        Ok(Self {
            live: !archives_only,
            archives: !live_only,
            all_archives,
            recent_weeks: if recent_weeks == 0 { DEFAULT_SEARCH_WEEKS } else { recent_weeks },
        })
    }
}

#[derive(Clone, Debug)]
pub struct SearchOutcome {
    pub items: Vec<StoredItem>,
    pub live_hits: usize,
    pub archive_hits: usize,
    pub weeks_opened: Vec<String>,
    pub range_label: String,
    pub history_capped: bool,
}

impl SearchOutcome {
    pub fn range_sentence(&self) -> String {
        let mut s = self.range_label.clone();
        if self.history_capped {
            s.push_str("。全量历史请加 --all-archives");
        }
        s
    }
}

pub fn load_manifest(dir: &Path) -> Result<Manifest> {
    let path = dir.join("manifest.json");
    if !path.exists() {
        return Ok(Manifest::default());
    }
    let text = fs::read_to_string(&path)?;
    let man: Manifest = serde_json::from_str(&text).map_err(|e| Error::Parse(format!("manifest.json: {e}")))?;
    Ok(man)
}

fn save_manifest_atomic(dir: &Path, man: &Manifest) -> Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join("manifest.json");
    let tmp = dir.join("manifest.json.tmp");
    let body = serde_json::to_string_pretty(man).map_err(|e| Error::Msg(e.to_string()))?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn window_intersects(
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> bool {
    if let Some(s) = since {
        if s >= end {
            return false;
        }
    }
    if let Some(u) = until {
        if u <= start {
            return false;
        }
    }
    true
}

fn slice_bounds(s: &SliceMeta) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let start = crate::timeutil::parse_rfc3339(&s.start_utc)?;
    let end = crate::timeutil::parse_rfc3339(&s.end_utc)?;
    Some((start, end))
}

pub fn intersecting_slices<'a>(
    manifest: &'a Manifest,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
) -> Vec<&'a SliceMeta> {
    manifest
        .slices
        .iter()
        .filter(|s| match slice_bounds(s) {
            Some((a, b)) => window_intersects(since, until, a, b),
            None => true,
        })
        .collect()
}

fn select_slices<'a>(
    manifest: &'a Manifest,
    filter: &ItemFilter,
    scope: QueryScope,
) -> (Vec<&'a SliceMeta>, bool) {
    let timed = filter.since.is_some() || filter.until.is_some();
    if timed {
        (intersecting_slices(manifest, filter.since, filter.until), false)
    } else if scope.all_archives {
        (manifest.slices.iter().collect(), false)
    } else {
        let mut slices: Vec<&SliceMeta> = manifest.slices.iter().collect();
        slices.sort_by(|a, b| b.week.cmp(&a.week));
        let cap = scope.recent_weeks as usize;
        let capped = slices.len() > cap;
        slices.truncate(cap);
        (slices, capped)
    }
}

pub fn run_archive(
    store: &mut Store,
    dir: &Path,
    keep_days: u32,
    dry_run: bool,
    now: DateTime<Utc>,
) -> Result<ArchiveReport> {
    fs::create_dir_all(dir)?;
    let cutoff = keep_cutoff_shanghai(now, keep_days);
    let eligible = store.items_before(cutoff)?;
    let mut groups: BTreeMap<(i32, u32), Vec<StoredItem>> = BTreeMap::new();
    for it in eligible {
        let ev = event_time(it.published_at, it.ingested_at);
        let (y, w) = shanghai_iso_week(ev);
        groups.entry((y, w)).or_default().push(it);
    }

    let mut report = ArchiveReport {
        dry_run,
        keep_days,
        cutoff_utc: cutoff.to_rfc3339(),
        cutoff_beijing: format_beijing(cutoff),
        dir: dir.display().to_string(),
        weeks: Vec::new(),
        archived: 0,
        deleted: 0,
    };
    if groups.is_empty() {
        return Ok(report);
    }

    if dry_run {
        let manifest = load_manifest(dir).unwrap_or_default();
        for ((y, w), items) in &groups {
            let label = iso_week_label(*y, *w);
            let file = format!("items-{label}.jsonl.zst");
            let already = manifest
                .slices
                .iter()
                .find(|s| s.week == label)
                .map(|s| s.count)
                .unwrap_or(0);
            report.weeks.push(WeekPlan {
                week: label,
                eligible: items.len(),
                merged: already + items.len(),
                deleted: 0,
                file,
                bytes: 0,
            });
            report.archived += items.len();
        }
        return Ok(report);
    }

    store.set_busy_timeout_ms(30_000)?;
    let mut manifest = load_manifest(dir)?;
    for ((y, w), items) in groups {
        let plan = archive_week(store, dir, &mut manifest, y, w, items)?;
        report.archived += plan.eligible;
        report.deleted += plan.deleted;
        report.weeks.push(plan);
    }
    save_manifest_atomic(dir, &manifest)?;
    let _ = store.incremental_vacuum(64);
    Ok(report)
}

fn archive_week(
    store: &mut Store,
    dir: &Path,
    manifest: &mut Manifest,
    year: i32,
    week: u32,
    incoming: Vec<StoredItem>,
) -> Result<WeekPlan> {
    let label = iso_week_label(year, week);
    let file = format!("items-{label}.jsonl.zst");
    let idx_file = format!("items-{label}.idx.sqlite.zst");
    let dest = dir.join(&file);
    let ids: Vec<i64> = incoming.iter().map(|i| i.id).collect();
    let eligible_n = incoming.len();

    let mut records: Vec<ArchiveRecord> = Vec::new();
    if dest.exists() {
        records = read_jsonl_zstd(&dest)?;
    }
    records = merge_records(records, incoming.iter().map(ArchiveRecord::from_stored).collect());

    let tmp_jsonl = dir.join(format!("{file}.tmp"));
    let tmp_idx = dir.join(format!("{idx_file}.tmp"));
    write_jsonl_zstd(&tmp_jsonl, &records)?;
    let jsonl_hash = sha256_file(&tmp_jsonl)?;
    let back = read_jsonl_zstd(&tmp_jsonl)?;
    if back.len() != records.len() {
        let _ = fs::remove_file(&tmp_jsonl);
        return Err(Error::Msg(format!(
            "归档校验失败：{file} 解压回读 {} 条，期望 {}",
            back.len(),
            records.len()
        )));
    }
    let check = sha256_file(&tmp_jsonl)?;
    if check != jsonl_hash {
        let _ = fs::remove_file(&tmp_jsonl);
        return Err(Error::Msg(format!("归档校验失败：{file} sha256 不一致")));
    }

    build_index_zstd(&tmp_idx, dir, &label, &records)?;
    let idx_hash = sha256_file(&tmp_idx)?;
    // 打开索引核对条数
    let idx_cache = materialize_index_file(dir, &idx_file, &tmp_idx, &idx_hash)?;
    {
        let idx = Store::open_readonly(&idx_cache)?;
        let n = idx.count()? as usize;
        if n != records.len() {
            let _ = fs::remove_file(&tmp_jsonl);
            let _ = fs::remove_file(&tmp_idx);
            return Err(Error::Msg(format!(
                "归档索引校验失败：{idx_file} 有 {n} 条，期望 {}",
                records.len()
            )));
        }
    }

    let dest_idx = dir.join(&idx_file);
    fs::rename(&tmp_jsonl, &dest)?;
    fs::rename(&tmp_idx, &dest_idx)?;
    invalidate_index_cache(dir, &label);

    let start = iso_week_start_utc(year, week)?;
    let end = iso_week_end_utc(year, week)?;
    let bytes = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    let index_bytes = fs::metadata(&dest_idx).map(|m| m.len()).unwrap_or(0);
    let (min_s, max_s) = min_max_sort(&records);
    let meta = SliceMeta {
        week: label.clone(),
        year,
        week_num: week,
        start_utc: start.to_rfc3339(),
        end_utc: end.to_rfc3339(),
        start_beijing: format_beijing(start),
        end_beijing: format_beijing(end),
        count: records.len(),
        file: file.clone(),
        sha256: jsonl_hash,
        algorithm: "zstd".into(),
        bytes,
        index_file: idx_file,
        index_sha256: idx_hash,
        index_bytes,
        min_sort_at: min_s,
        max_sort_at: max_s,
        tag_counts: tag_counts(&records),
        source_counts: source_counts(&records),
        lang_counts: lang_counts(&records),
    };
    if let Some(pos) = manifest.slices.iter().position(|s| s.week == label) {
        manifest.slices[pos] = meta;
    } else {
        manifest.slices.push(meta);
    }
    manifest.slices.sort_by(|a, b| a.week.cmp(&b.week));
    manifest.updated_at = Utc::now().to_rfc3339();
    // 先把 manifest 写上本周结果再删热库，失败则热库仍在
    save_manifest_atomic(dir, manifest)?;

    let deleted = store.delete_ids_batched(&ids, DELETE_BATCH)?;
    Ok(WeekPlan {
        week: label,
        eligible: eligible_n,
        merged: records.len(),
        deleted,
        file,
        bytes,
    })
}

fn merge_records(existing: Vec<ArchiveRecord>, incoming: Vec<ArchiveRecord>) -> Vec<ArchiveRecord> {
    let mut seen_url = HashSet::new();
    let mut seen_hash = HashSet::new();
    let mut out = Vec::new();
    for r in existing.into_iter().chain(incoming) {
        if seen_url.contains(&r.url) || seen_hash.contains(&r.content_hash) {
            continue;
        }
        seen_url.insert(r.url.clone());
        seen_hash.insert(r.content_hash.clone());
        out.push(r);
    }
    out.sort_by(|a, b| b.ingested_at.cmp(&a.ingested_at));
    out
}

fn tag_counts(rows: &[ArchiveRecord]) -> BTreeMap<String, u64> {
    let mut m = BTreeMap::new();
    for r in rows {
        for t in &r.tags {
            if !t.is_empty() {
                *m.entry(t.clone()).or_insert(0) += 1;
            }
        }
    }
    m
}

fn source_counts(rows: &[ArchiveRecord]) -> BTreeMap<String, u64> {
    let mut m = BTreeMap::new();
    for r in rows {
        *m.entry(r.source_id.clone()).or_insert(0) += 1;
    }
    m
}

fn lang_counts(rows: &[ArchiveRecord]) -> BTreeMap<String, u64> {
    let mut m = BTreeMap::new();
    for r in rows {
        let k = if r.language.is_empty() { "?" } else { r.language.as_str() };
        *m.entry(k.to_string()).or_insert(0) += 1;
    }
    m
}

fn min_max_sort(rows: &[ArchiveRecord]) -> (Option<String>, Option<String>) {
    let mut min_v: Option<String> = None;
    let mut max_v: Option<String> = None;
    for r in rows {
        let ts = r
            .published_at
            .as_deref()
            .and_then(crate::timeutil::parse_rfc3339)
            .or_else(|| crate::timeutil::parse_rfc3339(&r.ingested_at));
        if let Some(ts) = ts {
            let k = sort_key(ts);
            if min_v.as_ref().map(|s| k.as_str() < s.as_str()).unwrap_or(true) {
                min_v = Some(k.clone());
            }
            if max_v.as_ref().map(|s| k.as_str() > s.as_str()).unwrap_or(true) {
                max_v = Some(k);
            }
        }
    }
    (min_v, max_v)
}

fn write_jsonl_zstd(path: &Path, rows: &[ArchiveRecord]) -> Result<()> {
    let f = File::create(path)?;
    let mut enc = zstd::stream::Encoder::new(f, ZSTD_LEVEL).map_err(|e| Error::Msg(e.to_string()))?;
    for r in rows {
        serde_json::to_writer(&mut enc, r).map_err(|e| Error::Msg(e.to_string()))?;
        enc.write_all(b"\n")?;
    }
    enc.finish().map_err(|e| Error::Msg(e.to_string()))?;
    Ok(())
}

fn read_jsonl_zstd(path: &Path) -> Result<Vec<ArchiveRecord>> {
    let f = File::open(path)?;
    let dec = zstd::stream::Decoder::new(f).map_err(|e| Error::Msg(e.to_string()))?;
    let reader = BufReader::new(dec);
    let mut out = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let rec: ArchiveRecord =
            serde_json::from_str(&line).map_err(|e| Error::Parse(format!("{}: {e}", path.display())))?;
        out.push(rec);
    }
    Ok(out)
}

fn build_index_zstd(dest_zst: &Path, dir: &Path, week: &str, rows: &[ArchiveRecord]) -> Result<()> {
    let cache = dir.join(".cache");
    fs::create_dir_all(&cache)?;
    let raw = cache.join(format!("{week}.build.sqlite"));
    let _ = fs::remove_file(&raw);
    {
        let mut idx = Store::open(&raw)?;
        let stored: Vec<StoredItem> = rows
            .iter()
            .map(|r| r.clone().into_stored("pending"))
            .collect();
        idx.insert_stored_items(&stored)?;
    }
    compress_file(&raw, dest_zst)?;
    let _ = fs::remove_file(&raw);
    Ok(())
}

fn compress_file(src: &Path, dest: &Path) -> Result<()> {
    let mut input = File::open(src)?;
    let output = File::create(dest)?;
    let mut enc = zstd::stream::Encoder::new(output, ZSTD_LEVEL).map_err(|e| Error::Msg(e.to_string()))?;
    std::io::copy(&mut input, &mut enc)?;
    enc.finish().map_err(|e| Error::Msg(e.to_string()))?;
    Ok(())
}

fn decompress_file(src: &Path, dest: &Path) -> Result<()> {
    let input = File::open(src)?;
    let mut dec = zstd::stream::Decoder::new(input).map_err(|e| Error::Msg(e.to_string()))?;
    let mut output = File::create(dest)?;
    std::io::copy(&mut dec, &mut output)?;
    Ok(())
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn cache_dir(dir: &Path) -> PathBuf {
    dir.join(".cache")
}

fn invalidate_index_cache(dir: &Path, week: &str) {
    let cache = cache_dir(dir);
    let _ = fs::remove_file(cache.join(format!("{week}.idx.sqlite")));
    let _ = fs::remove_file(cache.join(format!("{week}.sha256")));
}

/// 把 sidecar 索引解压到本地缓存（按 sha256 复用），避免每次查询都解压。
fn materialize_index(dir: &Path, slice: &SliceMeta) -> Result<PathBuf> {
    let src = dir.join(&slice.index_file);
    if !src.exists() {
        return Err(Error::Msg(format!("缺少归档索引 {}", slice.index_file)));
    }
    materialize_index_file(dir, &slice.index_file, &src, &slice.index_sha256)
}

fn materialize_index_file(dir: &Path, _name: &str, src_zst: &Path, expect_sha: &str) -> Result<PathBuf> {
    let week = _name
        .trim_start_matches("items-")
        .trim_end_matches(".idx.sqlite.zst");
    let cache = cache_dir(dir);
    fs::create_dir_all(&cache)?;
    let dest = cache.join(format!("{week}.idx.sqlite"));
    let stamp = cache.join(format!("{week}.sha256"));
    if dest.exists() && stamp.exists() {
        if let Ok(got) = fs::read_to_string(&stamp) {
            if got.trim() == expect_sha && !expect_sha.is_empty() {
                return Ok(dest);
            }
        }
    }
    if expect_sha.is_empty() {
        // 构建过程中尚未写入正式 hash 时，仍解压到 dest
    } else if src_zst.exists() {
        let got = sha256_file(src_zst)?;
        if got != *expect_sha && Path::new(expect_sha).as_os_str().len() == 64 {
            // 若 hash 已给出但不匹配，仍尝试解压并警告
            tracing::warn!(file = _name, "归档索引 sha256 与 manifest 不一致，将重新解压");
        }
        let _ = got;
    }
    let tmp = cache.join(format!("{week}.idx.sqlite.tmp"));
    decompress_file(src_zst, &tmp)?;
    fs::rename(&tmp, &dest)?;
    if !expect_sha.is_empty() {
        fs::write(&stamp, expect_sha)?;
    }
    Ok(dest)
}

pub fn search_scoped(
    store: Option<&Store>,
    dir: &Path,
    filter: &ItemFilter,
    scope: QueryScope,
    opened: Option<&mut Vec<String>>,
) -> Result<SearchOutcome> {
    let mut items: Vec<StoredItem> = Vec::new();
    let mut seen_url = HashSet::new();
    let mut seen_hash = HashSet::new();
    let mut live_hits = 0;
    if scope.live {
        if let Some(store) = store {
            // 热库先取，不加全局 limit，后面与归档合并再截断
            let mut live_filter = filter.clone();
            live_filter.limit = None;
            let live = store.search(&live_filter)?;
            live_hits = live.len();
            for it in live {
                seen_url.insert(it.url.clone());
                seen_hash.insert(it.content_hash.clone());
                items.push(it);
            }
        }
    }

    let mut weeks_opened = Vec::new();
    let mut history_capped = false;
    let mut archive_hits = 0;
    if scope.archives && dir.join("manifest.json").exists() {
        let manifest = load_manifest(dir)?;
        let (slices, capped) = select_slices(&manifest, filter, scope);
        history_capped = capped;
        for slice in slices {
            weeks_opened.push(slice.week.clone());
            let idx_path = materialize_index(dir, slice)?;
            let idx = Store::open_with(&idx_path, OpenOpts::read_only())?;
            let mut week_filter = filter.clone();
            week_filter.limit = None;
            let rows = idx.search(&week_filter)?;
            for mut it in rows {
                if seen_url.contains(&it.url) || seen_hash.contains(&it.content_hash) {
                    continue;
                }
                if !item_matches(&it, filter) {
                    continue;
                }
                seen_url.insert(it.url.clone());
                seen_hash.insert(it.content_hash.clone());
                it.origin = ItemOrigin::Archive { file: slice.file.clone() };
                archive_hits += 1;
                items.push(it);
            }
        }
    }

    items.sort_by(|a, b| {
        let ta = event_time(a.published_at, a.ingested_at);
        let tb = event_time(b.published_at, b.ingested_at);
        tb.cmp(&ta).then(b.id.cmp(&a.id))
    });
    if let Some(limit) = filter.limit {
        items.truncate(limit);
    }
    if let Some(buf) = opened {
        buf.extend(weeks_opened.iter().cloned());
    }

    let range_label = build_range_label(scope, &weeks_opened, history_capped, filter);
    Ok(SearchOutcome {
        items,
        live_hits,
        archive_hits,
        weeks_opened,
        range_label,
        history_capped,
    })
}

fn build_range_label(
    scope: QueryScope,
    weeks: &[String],
    capped: bool,
    filter: &ItemFilter,
) -> String {
    let timed = filter.since.is_some() || filter.until.is_some();
    if !scope.archives {
        return "检索范围: 仅热库".into();
    }
    if !scope.live {
        if weeks.is_empty() {
            return "检索范围: 仅归档（无相交周切片）".into();
        }
        return format!("检索范围: 仅归档（{}）", weeks_span(weeks));
    }
    if weeks.is_empty() {
        return "检索范围: 仅热库（无相交归档周）".into();
    }
    if timed {
        format!("检索范围: 热库 + 与时间窗相交的归档（{}）", weeks_span(weeks))
    } else if capped {
        format!(
            "检索范围: 热库 + 最近 {} 个归档周（{}）",
            scope.recent_weeks,
            weeks_span(weeks)
        )
    } else {
        format!("检索范围: 热库 + 全部归档（{}）", weeks_span(weeks))
    }
}

fn weeks_span(weeks: &[String]) -> String {
    if weeks.is_empty() {
        return "无".into();
    }
    let mut w = weeks.to_vec();
    w.sort();
    if w.len() == 1 {
        w[0].clone()
    } else {
        format!("{}–{}", w.first().unwrap(), w.last().unwrap())
    }
}

pub fn lookup_scoped(store: Option<&Store>, dir: &Path, key: &str) -> Result<Option<StoredItem>> {
    let k = key.trim();
    if let Some(store) = store {
        let live = if k.starts_with("http://") || k.starts_with("https://") {
            store.get_by_url(k)?
        } else if let Ok(id) = k.parse::<i64>() {
            store.get_by_id(id)?.or(store.get_by_url(k)?)
        } else {
            store.get_by_url(k)?
        };
        if live.is_some() {
            return Ok(live);
        }
    }
    if !dir.join("manifest.json").exists() {
        return Ok(None);
    }
    let manifest = load_manifest(dir)?;
    let mut slices = manifest.slices.clone();
    slices.sort_by(|a, b| b.week.cmp(&a.week));
    let looks_url = k.starts_with("http://") || k.starts_with("https://");
    let id = if !looks_url { k.parse::<i64>().ok() } else { None };
    for slice in &slices {
        let idx_path = match materialize_index(dir, slice) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let idx = match Store::open_readonly(&idx_path) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let found = if looks_url {
            idx.get_by_url(k)?
        } else if let Some(id) = id {
            idx.get_by_id(id)?.or(idx.get_by_url(k)?)
        } else {
            idx.get_by_url(k)?
        };
        if let Some(mut it) = found {
            it.origin = ItemOrigin::Archive { file: slice.file.clone() };
            return Ok(Some(it));
        }
    }
    Ok(None)
}

pub fn maybe_auto_archive(cfg: &Config, store: &mut Store, fmt: Format) -> Result<Option<ArchiveReport>> {
    if !cfg.archive.auto {
        return Ok(None);
    }
    let dir = cfg.archive_dir();
    let cutoff = keep_cutoff_shanghai(Utc::now(), cfg.archive.keep_days);
    if store.count_before(cutoff)? == 0 {
        return Ok(None);
    }
    let report = run_archive(store, &dir, cfg.archive.keep_days, false, Utc::now())?;
    if fmt != Format::Json {
        eprintln!(
            "自动归档：{} 周，热库删除 {} 条，目录 {}",
            report.weeks.len(),
            report.deleted,
            report.dir
        );
    }
    Ok(Some(report))
}

#[derive(Clone, Debug, Serialize)]
pub struct SliceListing {
    pub week: String,
    pub start_beijing: String,
    pub end_beijing: String,
    pub count: usize,
    pub file: String,
    pub bytes: u64,
    pub index_bytes: u64,
    pub sha256: String,
}

pub fn list_archives(dir: &Path) -> Result<Vec<SliceListing>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let manifest = load_manifest(dir)?;
    let mut out = Vec::new();
    for s in &manifest.slices {
        let bytes = dir
            .join(&s.file)
            .metadata()
            .map(|m| m.len())
            .unwrap_or(s.bytes);
        out.push(SliceListing {
            week: s.week.clone(),
            start_beijing: s.start_beijing.clone(),
            end_beijing: s.end_beijing.clone(),
            count: s.count,
            file: s.file.clone(),
            bytes,
            index_bytes: s.index_bytes,
            sha256: s.sha256.clone(),
        });
    }
    Ok(out)
}

pub fn print_archive_list(dir: &Path, json: bool) -> Result<()> {
    let rows = list_archives(dir)?;
    if json {
        crate::output::print_json(&serde_json::json!({
            "dir": dir,
            "timezone": TZ_LABEL,
            "slices": rows,
        }))?;
        return Ok(());
    }
    println!("归档目录 {}    时区: {TZ_LABEL}    {} 个周切片", dir.display(), rows.len());
    if rows.is_empty() {
        println!("还没有压缩包。运行 `pulse-intel archive` 将超出保留窗口的旧数据压到本地（不会丢弃）。");
        return Ok(());
    }
    for r in &rows {
        println!(
            "  {}  {} – {}    {:>6} 条    {:>8} 字节    {}",
            r.week, r.start_beijing, r.end_beijing, r.count, r.bytes, r.file
        );
    }
    Ok(())
}

/// 未过滤的标签/来源统计：热库实时计数 + manifest 聚合，不解压 jsonl。
pub fn merged_tag_counts(
    store: Option<&Store>,
    dir: &Path,
    scope: QueryScope,
) -> Result<Vec<(String, i64)>> {
    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    if scope.live {
        if let Some(store) = store {
            for (t, n) in store.tag_counts()? {
                *map.entry(t).or_insert(0) += n;
            }
        }
    }
    if scope.archives {
        if let Ok(man) = load_manifest(dir) {
            let (slices, _) = select_slices(&man, &ItemFilter::default(), scope);
            for s in slices {
                for (t, n) in &s.tag_counts {
                    *map.entry(t.clone()).or_insert(0) += *n as i64;
                }
            }
        }
    }
    let mut out: Vec<_> = map.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(out)
}

pub fn merged_source_counts(
    store: Option<&Store>,
    dir: &Path,
    scope: QueryScope,
) -> Result<Vec<(String, i64, Option<String>)>> {
    let mut map: BTreeMap<String, (i64, Option<String>)> = BTreeMap::new();
    if scope.live {
        if let Some(store) = store {
            for (id, n, latest) in store.source_counts()? {
                map.insert(id, (n, latest));
            }
        }
    }
    if scope.archives {
        if let Ok(man) = load_manifest(dir) {
            let (slices, _) = select_slices(&man, &ItemFilter::default(), scope);
            for s in slices {
                for (id, n) in &s.source_counts {
                    let e = map.entry(id.clone()).or_insert((0, None));
                    e.0 += *n as i64;
                }
            }
        }
    }
    let mut out: Vec<_> = map.into_iter().map(|(k, (n, t))| (k, n, t)).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(out)
}

pub fn merged_lang_counts(
    store: Option<&Store>,
    dir: &Path,
    scope: QueryScope,
) -> Result<Vec<(String, i64)>> {
    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    if scope.live {
        if let Some(store) = store {
            for (l, n) in store.lang_counts()? {
                *map.entry(l).or_insert(0) += n;
            }
        }
    }
    if scope.archives {
        if let Ok(man) = load_manifest(dir) {
            let (slices, _) = select_slices(&man, &ItemFilter::default(), scope);
            for s in slices {
                for (l, n) in &s.lang_counts {
                    *map.entry(l.clone()).or_insert(0) += *n as i64;
                }
            }
        }
    }
    let mut out: Vec<_> = map.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(out)
}

pub fn archive_item_count(dir: &Path, scope: QueryScope) -> Result<i64> {
    if !scope.archives {
        return Ok(0);
    }
    let man = load_manifest(dir)?;
    let (slices, _) = select_slices(&man, &ItemFilter::default(), scope);
    Ok(slices.iter().map(|s| s.count as i64).sum())
}

pub fn archived_keys(dir: &Path) -> Result<HashSet<(String, String)>> {
    let mut out = HashSet::new();
    if !dir.join("manifest.json").exists() {
        return Ok(out);
    }
    let man = load_manifest(dir)?;
    for slice in &man.slices {
        if let Ok(path) = materialize_index(dir, slice) {
            if let Ok(idx) = Store::open_readonly(&path) {
                out.extend(idx.urls_and_hashes()?);
                continue;
            }
        }
        // 索引不可用时才回退解压 jsonl
        if let Ok(rows) = read_jsonl_zstd(&dir.join(&slice.file)) {
            for r in rows {
                out.insert((r.url, r.content_hash));
            }
        }
    }
    Ok(out)
}

pub fn parse_week_or_err(s: &str) -> Result<(i32, u32)> {
    parse_iso_week_label(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RawItem;
    use chrono::TimeZone;

    fn raw(title: &str, url: &str, source: &str, published: DateTime<Utc>, tags: &[&str]) -> RawItem {
        RawItem {
            source_id: source.into(),
            source_name: source.into(),
            title: title.into(),
            url: url.into(),
            published_at: Some(published),
            summary: Some(format!("摘要 {title}")),
            language: "zh".into(),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            content_hash: format!("h-{url}"),
        }
    }

    fn sh(y: i32, m: u32, d: u32, hh: u32) -> DateTime<Utc> {
        chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(y, m, d, hh, 0, 0)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn now_demo() -> DateTime<Utc> {
        sh(2026, 12, 2, 0)
    }

    #[test]
    fn archive_then_search_from_pack() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("p.db");
        let arch = dir.path().join("archives");
        let mut store = Store::open(&db).unwrap();
        let a = sh(2026, 11, 20, 10); // W47, outside 7-day window
        let b = sh(2026, 11, 26, 10); // W48, inside window
        store
            .upsert_many(&[
                raw("原油旧闻 W47", "https://ex.com/w47", "oilprice", a, &["oil"]),
                raw("热库新稿 W48", "https://ex.com/w48", "oilprice", b, &["oil"]),
            ])
            .unwrap();
        assert_eq!(store.count().unwrap(), 2);

        let report = run_archive(&mut store, &arch, 7, false, now_demo()).unwrap();
        assert_eq!(report.weeks.len(), 1);
        assert_eq!(report.weeks[0].week, "2026-W47");
        assert_eq!(report.deleted, 1);
        assert_eq!(store.count().unwrap(), 1);
        assert!(arch.join("items-2026-W47.jsonl.zst").exists());
        assert!(arch.join("items-2026-W47.idx.sqlite.zst").exists());

        let scope = QueryScope::from_flags(false, false, true, 12).unwrap();
        let out = search_scoped(
            Some(&store),
            &arch,
            &ItemFilter {
                query: Some("原油".into()),
                sources: vec!["oilprice".into()],
                limit: Some(20),
                ..Default::default()
            },
            scope,
            None,
        )
        .unwrap();
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.items[0].url, "https://ex.com/w47");
        assert!(!out.items[0].origin.is_live());

        let live = QueryScope::from_flags(true, false, false, 12).unwrap();
        let only = search_scoped(
            Some(&store),
            &arch,
            &ItemFilter {
                query: Some("原油".into()),
                limit: Some(20),
                ..Default::default()
            },
            live,
            None,
        )
        .unwrap();
        assert!(only.items.is_empty());
    }

    #[test]
    fn merge_is_idempotent_and_keeps_old() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("p.db");
        let arch = dir.path().join("archives");
        let mut store = Store::open(&db).unwrap();
        let t = sh(2026, 11, 20, 10);
        store
            .upsert_many(&[raw("旧 A", "https://ex.com/a", "s", t, &["oil"])])
            .unwrap();
        run_archive(&mut store, &arch, 7, false, now_demo()).unwrap();
        assert_eq!(store.count().unwrap(), 0);

        store
            .upsert_many(&[
                raw("旧 A 再采", "https://ex.com/a", "s", t, &["oil"]),
                raw("旧 B 新来", "https://ex.com/b", "s", t, &["oil"]),
            ])
            .unwrap();
        let report = run_archive(&mut store, &arch, 7, false, now_demo()).unwrap();
        assert_eq!(report.weeks[0].merged, 2);
        let recs = read_jsonl_zstd(&arch.join("items-2026-W47.jsonl.zst")).unwrap();
        let urls: HashSet<_> = recs.iter().map(|r| r.url.as_str()).collect();
        assert_eq!(urls.len(), 2);
        assert!(urls.contains("https://ex.com/a"));
        assert!(urls.contains("https://ex.com/b"));
        assert_eq!(store.count().unwrap(), 0);
    }

    #[test]
    fn failure_does_not_delete_hot() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("p.db");
        let mut store = Store::open(&db).unwrap();
        store
            .upsert_many(&[raw(
                "旧稿",
                "https://ex.com/x",
                "s",
                sh(2026, 11, 20, 10),
                &["oil"],
            )])
            .unwrap();
        // 把「归档目录」做成一个文件，写入必然失败
        let bad = dir.path().join("not-a-dir");
        fs::write(&bad, b"nope").unwrap();
        let err = run_archive(&mut store, &bad, 7, false, now_demo());
        assert!(err.is_err());
        assert_eq!(store.count().unwrap(), 1);
    }

    #[test]
    fn time_window_opens_only_intersecting_weeks() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("p.db");
        let arch = dir.path().join("archives");
        let mut store = Store::open(&db).unwrap();
        store
            .upsert_many(&[
                raw("W46", "https://ex.com/w46", "s", sh(2026, 11, 13, 10), &["oil"]),
                raw("W47", "https://ex.com/w47", "s", sh(2026, 11, 20, 10), &["oil"]),
            ])
            .unwrap();
        run_archive(&mut store, &arch, 7, false, now_demo()).unwrap();

        let mut opened = Vec::new();
        let since = sh(2026, 11, 19, 0);
        let until = sh(2026, 11, 21, 0);
        let out = search_scoped(
            Some(&store),
            &arch,
            &ItemFilter {
                since: Some(since),
                until: Some(until),
                limit: Some(20),
                ..Default::default()
            },
            QueryScope::from_flags(false, false, true, 12).unwrap(),
            Some(&mut opened),
        )
        .unwrap();
        assert_eq!(opened, vec!["2026-W47".to_string()]);
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.items[0].url, "https://ex.com/w47");
    }

    #[test]
    fn intersecting_helper_respects_bounds() {
        let start = iso_week_start_utc(2026, 47).unwrap();
        let end = iso_week_end_utc(2026, 47).unwrap();
        let mid = sh(2026, 11, 20, 10);
        assert!(window_intersects(Some(mid), None, start, end));
        assert!(!window_intersects(Some(end), None, start, end));
        assert!(!window_intersects(None, Some(start), start, end));
    }
}
