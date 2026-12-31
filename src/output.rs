use chrono_tz::Tz;
use serde::Serialize;

use crate::error::Result;
use crate::model::StoredItem;
use crate::timeutil::{format_beijing, format_local, format_local_short, TZ_LABEL};
use crate::util::truncate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Human,
    Json,
    Md,
    Csv,
}

impl Format {
    pub fn from_flags(json: bool, md: bool, csv: bool) -> Self {
        if json {
            Format::Json
        } else if csv {
            Format::Csv
        } else if md {
            Format::Md
        } else {
            Format::Human
        }
    }
}

#[derive(Serialize)]
pub struct ItemListPayload {
    pub timezone: &'static str,
    pub count: usize,
    pub items: Vec<ItemExport>,
}

/// JSON/CSV 用：保留 UTC RFC3339，并额外给出北京时间字段。
#[derive(Serialize)]
pub struct ItemExport {
    pub id: i64,
    pub source_id: String,
    pub source_name: String,
    pub title: String,
    pub url: String,
    pub published_at: Option<String>,
    pub published_at_beijing: Option<String>,
    pub ingested_at: String,
    pub ingested_at_beijing: String,
    pub summary: Option<String>,
    pub language: String,
    pub tags: Vec<String>,
    pub content_hash: String,
    pub origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_text_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translate_at: Option<String>,
}

pub fn export_item(it: &StoredItem) -> ItemExport {
    ItemExport {
        id: it.id,
        source_id: it.source_id.clone(),
        source_name: it.source_name.clone(),
        title: it.title.clone(),
        url: it.url.clone(),
        published_at: it.published_at.map(|t| t.to_rfc3339()),
        published_at_beijing: it.published_at.map(format_beijing),
        ingested_at: it.ingested_at.to_rfc3339(),
        ingested_at_beijing: format_beijing(it.ingested_at),
        summary: it.summary.clone(),
        language: it.language.clone(),
        tags: it.tags.clone(),
        content_hash: it.content_hash.clone(),
        origin: it.origin.export_value(),
        llm_summary: it.llm_summary.clone(),
        llm_at: it.llm_at.map(|t| t.to_rfc3339()),
        full_text: it.full_text.clone(),
        full_text_at: it.full_text_at.map(|t| t.to_rfc3339()),
        translated_title: it.translated_title.clone(),
        translated_summary: it.translated_summary.clone(),
        translate_at: it.translate_at.map(|t| t.to_rfc3339()),
    }
}

pub fn export_items(items: &[StoredItem]) -> Vec<ItemExport> {
    items.iter().map(export_item).collect()
}

pub fn item_list_payload(items: &[StoredItem]) -> ItemListPayload {
    ItemListPayload {
        timezone: TZ_LABEL,
        count: items.len(),
        items: export_items(items),
    }
}

pub fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value).map_err(|e| crate::error::Error::Msg(e.to_string()))?);
    Ok(())
}

pub fn print_items(items: &[StoredItem], fmt: Format, tz: Tz, heading: Option<&str>) -> Result<()> {
    match fmt {
        Format::Json => print_json(&item_list_payload(items)),
        Format::Md => {
            if let Some(h) = heading {
                println!("# {h}\n");
            }
            println!("{}", items_to_md(items, tz));
            Ok(())
        }
        Format::Csv => {
            print!("{}", items_to_csv(items));
            Ok(())
        }
        Format::Human => {
            if let Some(h) = heading {
                println!("{h}\n");
            }
            if items.is_empty() {
                println!("没有符合条件的条目。可先运行 `pulse-intel ingest` 采集。");
                return Ok(());
            }
            print_items_human(items, tz);
            Ok(())
        }
    }
}

pub fn print_items_human(items: &[StoredItem], tz: Tz) {
    for (i, it) in items.iter().enumerate() {
        println!("{}", format_item_block(i + 1, it, tz));
    }
}

pub fn format_item_block(index: usize, it: &StoredItem, tz: Tz) -> String {
    let when = it
        .published_at
        .or(Some(it.ingested_at))
        .map(|t| format_local(t, tz))
        .unwrap_or_else(|| "时间未知".into());
    let tags = if it.tags.is_empty() {
        String::new()
    } else {
        format!("  [{}]", it.tags.join(", "))
    };
    let origin = it
        .origin
        .human_note()
        .map(|s| format!("  [{s}]"))
        .unwrap_or_default();
    let mut s = format!(
        "{}. {}  |  {}  #{}{origin}{tags}\n   {}",
        index, when, it.source_name, it.id, it.title
    );
    if let Some(title) = it.translated_title.as_deref().filter(|x| !x.is_empty()) {
        if title != it.title {
            s.push('\n');
            s.push_str("   译：");
            s.push_str(&truncate(title, 160));
        }
    }
    if let Some(sum) = it.summary.as_deref().filter(|x| !x.is_empty()) {
        s.push('\n');
        s.push_str("   ");
        s.push_str(&truncate(sum, 160));
    }
    if let Some(sum) = it.translated_summary.as_deref().filter(|x| !x.is_empty()) {
        s.push('\n');
        s.push_str("   译：");
        s.push_str(&truncate(sum, 160));
    }
    if let Some(sum) = it.llm_summary.as_deref().filter(|x| !x.is_empty()) {
        s.push('\n');
        s.push_str("   AI：");
        s.push_str(&truncate(sum, 160));
    }
    s.push('\n');
    s.push_str("   ");
    s.push_str(&it.url);
    s.push('\n');
    s
}

pub fn format_item_detail(it: &StoredItem, tz: Tz) -> String {
    let published = it
        .published_at
        .map(|t| format_local(t, tz))
        .unwrap_or_else(|| "未知".into());
    let ingested = format_local(it.ingested_at, tz);
    let tags = if it.tags.is_empty() { "（无）".into() } else { it.tags.join(", ") };
    let llm_summary = it.llm_summary.as_deref().unwrap_or("（未生成）");
    let llm_at = it.llm_at.map(|t| format_local(t, tz)).unwrap_or_else(|| "（未处理）".into());
    let translated_title = it.translated_title.as_deref().unwrap_or("（未翻译）");
    let translated_summary = it.translated_summary.as_deref().unwrap_or("（未翻译）");
    let translate_at = it.translate_at.map(|t| format_local(t, tz)).unwrap_or_else(|| "（未翻译）".into());
    let translate_error = it.translate_error.as_deref().unwrap_or("（无）");
    let full_text_at = it
        .full_text_at
        .map(|t| format_local(t, tz))
        .unwrap_or_else(|| "（未抓取）".into());
    let full_text = it.full_text.as_deref().unwrap_or("（未抓取原文）");
    format!(
        "ID:            {}\n标题:          {}\n标题译文:      {}\n来源:          {} ({})\n位置:          {}\n语言:          {}\n标签:          {}\n发布时间:      {}\n采集时间:      {}\n翻译时间:      {}\n翻译错误:      {}\n模型处理:      {}\n模型摘要:      {}\n原文抓取:      {}\n原文:\n{}\n链接:          {}\n内容哈希:      {}\n摘要:\n{}\n摘要译文:      {}\n",
        it.id,
        it.title,
        translated_title,
        it.source_name,
        it.source_id,
        it.origin.human_note().unwrap_or_else(|| "热库".into()),
        it.language,
        tags,
        published,
        ingested,
        translate_at,
        translate_error,
        llm_at,
        llm_summary,
        full_text_at,
        full_text,
        it.url,
        it.content_hash,
        it.summary.as_deref().unwrap_or("（无）"),
        translated_summary,
    )
}

pub fn items_to_md(items: &[StoredItem], tz: Tz) -> String {
    let mut s = String::from("| 时间 | 来源 | 标题 | 译文 | 标签 | 链接 |\n| --- | --- | --- | --- | --- | --- |\n");
    for it in items {
        let when = it
            .published_at
            .or(Some(it.ingested_at))
            .map(|t| format_local_short(t, tz))
            .unwrap_or_else(|| "-".into());
        let title = escape_md(&it.title);
        let translated = escape_md(it.translated_title.as_deref().unwrap_or(""));
        let src = escape_md(&it.source_name);
        let tags = escape_md(&it.tags.join(", "));
        s.push_str(&format!(
            "| {when} | {src} | {title} | {translated} | {tags} | {} |\n",
            it.url
        ));
    }
    s
}

pub fn items_to_csv(items: &[StoredItem]) -> String {
    let mut s = String::from("id,published_at,published_at_beijing,ingested_at,ingested_at_beijing,source_id,source_name,language,tags,title,url,summary,content_hash,origin,translated_title,translated_summary\n");
    for it in items {
        let row = export_item(it);
        let cells = [
            row.id.to_string(),
            row.published_at.unwrap_or_default(),
            row.published_at_beijing.unwrap_or_default(),
            row.ingested_at,
            row.ingested_at_beijing,
            row.source_id,
            row.source_name,
            row.language,
            row.tags.join(","),
            row.title,
            row.url,
            row.summary.unwrap_or_default(),
            row.content_hash,
            row.origin,
            row.translated_title.unwrap_or_default(),
            row.translated_summary.unwrap_or_default(),
        ];
        s.push_str(&cells.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(","));
        s.push('\n');
    }
    s
}

fn csv_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn escape_md(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

pub fn write_items_file(path: &std::path::Path, items: &[StoredItem], fmt: Format, tz: Tz) -> Result<()> {
    let body = match fmt {
        Format::Json => serde_json::to_string_pretty(&item_list_payload(items))
            .map_err(|e| crate::error::Error::Msg(e.to_string()))?,
        Format::Md => items_to_md(items, tz),
        Format::Csv => items_to_csv(items),
        Format::Human => {
            let mut s = String::new();
            for (i, it) in items.iter().enumerate() {
                s.push_str(&format_item_block(i + 1, it, tz));
                s.push('\n');
            }
            s
        }
    };
    std::fs::write(path, body)?;
    eprintln!("已导出 {} 条到 {}", items.len(), path.display());
    Ok(())
}

pub fn pad(s: &str, width: usize) -> String {
    let w = display_width(s);
    if w >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - w))
    }
}

fn display_width(s: &str) -> usize {
    s.chars().map(|c| if (c as u32) > 0x2E80 { 2 } else { 1 }).sum()
}
