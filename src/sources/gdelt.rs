use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use serde::Deserialize;

use crate::classify::classify;
use crate::error::Result;
use crate::http::FetchContext;
use crate::model::{Category, RawItem, SourceMeta};
use crate::util::{content_hash, detect_language, normalize_url, strip_html, truncate};

use super::Source;

const QUERY: &str = r#"(oil OR WTI OR Brent OR gold OR bullion OR semiconductor OR Nasdaq OR "treasury yield") sourcelang:english"#;

pub struct GdeltSource {
    meta: SourceMeta,
}

impl Default for GdeltSource {
    fn default() -> Self {
        Self {
            meta: SourceMeta::builtin(
                "gdelt",
                "GDELT DOC 2.0",
                Category::Aggregate,
                "en",
                "https://api.gdeltproject.org/api/v2/doc/doc",
                "免费公开 API，无密钥；官方要求约 5 秒一次请求，过密会 429",
                true,
            ),
        }
    }
}

impl GdeltSource {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Deserialize)]
struct GdeltDoc {
    #[serde(default, rename = "articles")]
    articles: Vec<GdeltArticle>,
}

#[derive(Debug, Deserialize)]
struct GdeltArticle {
    #[serde(default, rename = "title")]
    title: Option<String>,
    #[serde(default, rename = "url")]
    url: Option<String>,
    #[serde(default, rename = "seendate")]
    seen: Option<String>,
    #[serde(default, rename = "domain")]
    domain: Option<String>,
    #[serde(default, rename = "language")]
    language: Option<String>,
    #[serde(default, rename = "socialimage")]
    _image: Option<String>,
}

#[async_trait]
impl Source for GdeltSource {
    fn meta(&self) -> &SourceMeta {
        &self.meta
    }

    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>> {
        let mut u = url::Url::parse(&self.meta.endpoint).expect("gdelt endpoint");
        u.query_pairs_mut()
            .append_pair("query", QUERY)
            .append_pair("mode", "ArtList")
            .append_pair("format", "json")
            .append_pair("timespan", "24h")
            .append_pair("maxrecords", "75")
            .append_pair("sort", "DateDesc");
        let doc: GdeltDoc = ctx.get_json(&u.to_string()).await?;
        let mut items = Vec::new();
        for a in doc.articles {
            let title = strip_html(a.title.as_deref().unwrap_or(""));
            let url = normalize_url(a.url.as_deref().unwrap_or(""));
            if title.is_empty() || url.is_empty() {
                continue;
            }
            let summary = a.domain.as_ref().map(|d| format!("来源域名: {d}"));
            let published = parse_gdelt_date(a.seen.as_deref());
            let language = a
                .language
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| detect_language(&title, "en"));
            let tags = classify(&title, summary.as_deref());
            let hash = content_hash(&title, &url);
            items.push(RawItem {
                source_id: self.meta.id.clone(),
                source_name: self.meta.name.clone(),
                title: truncate(&title, 300),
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
}

/// GDELT seendate 形如 20261201T150000Z
fn parse_gdelt_date(s: Option<&str>) -> Option<chrono::DateTime<Utc>> {
    let s = s?;
    let compact = s.trim().trim_end_matches('Z').replace('T', "");
    if compact.len() < 14 {
        return None;
    }
    let y: i32 = compact[0..4].parse().ok()?;
    let m: u32 = compact[4..6].parse().ok()?;
    let d: u32 = compact[6..8].parse().ok()?;
    let hh: u32 = compact[8..10].parse().ok()?;
    let mm: u32 = compact[10..12].parse().ok()?;
    let ss: u32 = compact[12..14].parse().ok()?;
    Utc.with_ymd_and_hms(y, m, d, hh, mm, ss).single()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_seendate() {
        let t = parse_gdelt_date(Some("20261201T153000Z")).unwrap();
        assert_eq!(t.format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 15:30");
    }
}
