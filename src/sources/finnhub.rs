use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use serde::Deserialize;

use crate::classify::classify;
use crate::config::FinnhubConfig;
use crate::error::{Error, Result};
use crate::http::FetchContext;
use crate::model::{Category, RawItem, SourceMeta};
use crate::util::{content_hash, detect_language, normalize_url, strip_html, truncate};

use super::Source;

pub struct FinnhubSource {
    meta: SourceMeta,
    category: String,
}

impl FinnhubSource {
    pub fn new(cfg: FinnhubConfig) -> Self {
        let mut meta = SourceMeta::builtin(
            "finnhub",
            "Finnhub 市场新闻",
            Category::Optional,
            "en",
            "https://finnhub.io/api/v1/news",
            "需要 FINNHUB_API_KEY；免费档有配额限制",
            cfg.enabled,
        );
        meta.requires_key = true;
        meta.key_env = Some("FINNHUB_API_KEY".into());
        Self { meta, category: cfg.category }
    }
}

#[derive(Debug, Deserialize)]
struct FhNews {
    #[serde(default)]
    headline: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    datetime: Option<i64>,
}

#[async_trait]
impl Source for FinnhubSource {
    fn meta(&self) -> &SourceMeta {
        &self.meta
    }

    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>> {
        let key = std::env::var("FINNHUB_API_KEY").map_err(|_| Error::Source {
            id: self.meta.id.clone(),
            message: "缺少环境变量 FINNHUB_API_KEY".into(),
        })?;
        let mut u = url::Url::parse(&self.meta.endpoint).expect("finnhub endpoint");
        u.query_pairs_mut()
            .append_pair("category", &self.category)
            .append_pair("token", key.trim());
        let rows: Vec<FhNews> = ctx.get_json(&u.to_string()).await?;
        let mut items = Vec::new();
        for a in rows {
            let title = strip_html(a.headline.as_deref().unwrap_or(""));
            let url = normalize_url(a.url.as_deref().unwrap_or(""));
            if title.is_empty() || url.is_empty() {
                continue;
            }
            let summary = a.summary.as_deref().map(|s| truncate(&strip_html(s), 400));
            let published = a.datetime.and_then(|ts| Utc.timestamp_opt(ts, 0).single());
            let language = detect_language(&title, "en");
            let tags = classify(&title, summary.as_deref());
            let hash = content_hash(&title, &url);
            items.push(RawItem {
                source_id: self.meta.id.clone(),
                source_name: self.meta.name.clone(),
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
}
