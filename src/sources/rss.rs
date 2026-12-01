use std::time::Duration;

use async_trait::async_trait;

use crate::classify::classify;
use crate::error::Result;
use crate::http::FetchContext;
use crate::model::{RawItem, SourceMeta};
use crate::timeutil::{parse_source_datetime, resolve_assumed_tz};
use crate::util::{content_hash, detect_language, normalize_url, strip_html, truncate};

use super::Source;

pub struct RssSource {
    pub meta: SourceMeta,
}

impl RssSource {
    pub fn new(meta: SourceMeta) -> Self {
        Self { meta }
    }
}

#[async_trait]
impl Source for RssSource {
    fn meta(&self) -> &SourceMeta {
        &self.meta
    }

    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>> {
        let timeout = self.meta.timeout_secs.map(Duration::from_secs);
        let bytes = ctx
            .get_bytes_ex(&self.meta.endpoint, &self.meta.headers, timeout)
            .await?;
        let tz = resolve_assumed_tz(&self.meta, ctx.default_tz);
        parse_feed_with_tz(&bytes, &self.meta, tz)
    }
}


pub fn parse_feed(bytes: &[u8], meta: &SourceMeta) -> Result<Vec<RawItem>> {
    parse_feed_with_tz(bytes, meta, resolve_assumed_tz(meta, chrono_tz::Asia::Shanghai))
}

pub fn parse_feed_with_tz(
    bytes: &[u8],
    meta: &SourceMeta,
    assumed_tz: chrono_tz::Tz,
) -> Result<Vec<RawItem>> {
    let raw = String::from_utf8_lossy(bytes);
    let date_index = index_feed_dates(&raw);
    let feed = feed_rs::parser::parse(std::io::Cursor::new(bytes))?;
    let mut items = Vec::with_capacity(feed.entries.len());
    for e in feed.entries {
        let title = e
            .title
            .as_ref()
            .map(|t| strip_html(&t.content))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let url = pick_url(&e);
        if url.is_empty() {
            continue;
        }
        let url = normalize_url(&url);
        let summary = e
            .summary
            .as_ref()
            .map(|t| truncate(&strip_html(&t.content), 400))
            .or_else(|| {
                e.content
                    .as_ref()
                    .and_then(|c| c.body.as_ref())
                    .map(|b| truncate(&strip_html(b), 400))
            })
            .filter(|s| !s.is_empty() && s != &title);
        let published = lookup_raw_date(&date_index, &title, &url)
            .and_then(|s| {
                let (ts, had_offset) = parse_source_datetime(s, assumed_tz)?;
                if !had_offset {
                    tracing::debug!(
                        source = meta.id.as_str(),
                        date = s,
                        tz = assumed_tz.name(),
                        "无时区时间戳，按假设时区 {} 解释",
                        assumed_tz
                    );
                }
                Some(ts)
            })
            .or_else(|| e.published.or(e.updated));
        let blob = format!("{title} {}", summary.as_deref().unwrap_or(""));
        let language = e
            .language
            .as_deref()
            .map(|s| s.to_string())
            .unwrap_or_else(|| detect_language(&blob, &meta.language));
        let mut tags = classify(&title, summary.as_deref());
        for t in &meta.default_tags {
            if !tags.iter().any(|x| x == t) {
                tags.push(t.clone());
            }
        }
        let hash = content_hash(&title, &url);
        items.push(RawItem {
            source_id: meta.id.clone(),
            source_name: meta.name.clone(),
            title,
            url,
            published_at: published,
            summary,
            language,
            tags,
            content_hash: hash,
        });
    }
    Ok(items)
}

fn pick_url(e: &feed_rs::model::Entry) -> String {
    let alt = e.links.iter().find(|l| {
        l.rel.as_deref() == Some("alternate") && looks_url(&l.href)
    });
    if let Some(l) = alt {
        return l.href.clone();
    }
    if let Some(l) = e.links.iter().find(|l| looks_url(&l.href)) {
        return l.href.clone();
    }
    if looks_url(&e.id) {
        return e.id.clone();
    }
    String::new()
}

fn looks_url(s: &str) -> bool {
    let s = s.trim();
    s.starts_with("http://") || s.starts_with("https://")
}

fn index_feed_dates(xml: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let lower = xml.to_ascii_lowercase();
    for tag in ["item", "entry"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut from = 0;
        while let Some(rel) = lower[from..].find(&open) {
            let start = from + rel;
            let Some(rel_end) = lower[start..].find(&close) else { break };
            let end = start + rel_end;
            let block = &xml[start..end];
            let title = first_tag(block, "title").unwrap_or_default();
            let link = first_tag(block, "link")
                .or_else(|| attr(block, "link", "href"))
                .or_else(|| first_tag(block, "id"))
                .or_else(|| first_tag(block, "guid"))
                .unwrap_or_default();
            let date = first_tag(block, "pubdate")
                .or_else(|| first_tag(block, "published"))
                .or_else(|| first_tag(block, "updated"))
                .or_else(|| first_tag(block, "dc:date"))
                .unwrap_or_default();
            if !date.is_empty() {
                out.push((title, crate::util::normalize_url(&link), date));
            }
            from = end + close.len();
        }
    }
    out
}

fn lookup_raw_date<'a>(index: &'a [(String, String, String)], title: &str, url: &str) -> Option<&'a str> {
    let t = title.trim();
    let u = url.trim();
    index
        .iter()
        .find(|(it, iu, _)| (!t.is_empty() && it == t) || (!u.is_empty() && (iu == u || u.contains(iu) || iu.contains(u))))
        .map(|(_, _, d)| d.as_str())
}

fn first_tag(block: &str, name: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let start = lower.find(&open)?;
    let after = &block[start..];
    let gt = after.find('>')?;
    // self-closing or href-only <link href=...>
    if after[1..gt].ends_with('/') && name.eq_ignore_ascii_case("link") {
        return None;
    }
    let content_start = start + gt + 1;
    let end_rel = lower[content_start..].find(&close)?;
    let raw = &block[content_start..content_start + end_rel];
    let text = crate::util::strip_html(raw);
    if text.is_empty() { None } else { Some(text) }
}

fn attr(block: &str, tag: &str, name: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let open = format!("<{tag}");
    let start = lower.find(&open)?;
    let after = &block[start..];
    let gt = after.find('>')?;
    let head = &after[..gt];
    let key = format!("{name}=");
    let lhead = head.to_ascii_lowercase();
    let pos = lhead.find(&key)?;
    let rest = &head[pos + key.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let end = rest[1..].find(quote)?;
        Some(rest[1..1 + end].to_string())
    } else {
        Some(rest.split_whitespace().next().unwrap_or("").to_string())
    }
}
