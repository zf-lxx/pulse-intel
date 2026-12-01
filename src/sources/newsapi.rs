use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::classify::classify;
use crate::config::OptionalApiConfig;
use crate::error::{Error, Result};
use crate::http::FetchContext;
use crate::model::{Category, RawItem, SourceMeta};
use crate::util::{content_hash, detect_language, normalize_url, strip_html, truncate};

use super::Source;

pub struct NewsapiSource {
    meta: SourceMeta,
    query: String,
}

impl NewsapiSource {
    pub fn new(cfg: OptionalApiConfig) -> Self {
        let mut meta = SourceMeta::builtin(
            "newsapi",
            "NewsAPI",
            Category::Optional,
            "en",
            "https://newsapi.org/v2/everything",
            "需要 NEWSAPI_KEY；免费档可能有时延与配额限制",
            cfg.enabled,
        );
        meta.requires_key = true;
        meta.key_env = Some("NEWSAPI_KEY".into());
        Self { meta, query: cfg.query }
    }
}

#[derive(Debug, Deserialize)]
struct NewsApiResp {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    articles: Vec<NewsApiArticle>,
}

#[derive(Debug, Deserialize)]
struct NewsApiArticle {
    title: Option<String>,
    description: Option<String>,
    url: Option<String>,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

#[async_trait]
impl Source for NewsapiSource {
    fn meta(&self) -> &SourceMeta {
        &self.meta
    }

    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>> {
        let key = std::env::var("NEWSAPI_KEY").map_err(|_| Error::Source {
            id: self.meta.id.clone(),
            message: "缺少环境变量 NEWSAPI_KEY".into(),
        })?;
        let mut u = url::Url::parse(&self.meta.endpoint).expect("newsapi endpoint");
        u.query_pairs_mut()
            .append_pair("q", &self.query)
            .append_pair("pageSize", "50")
            .append_pair("sortBy", "publishedAt")
            .append_pair("language", "en")
            .append_pair("apiKey", key.trim());
        let resp: NewsApiResp = ctx.get_json(&u.to_string()).await?;
        if resp.status != "ok" && resp.status != "OK" {
            return Err(Error::Source {
                id: self.meta.id.clone(),
                message: resp.message.unwrap_or_else(|| format!("status={}", resp.status)),
            });
        }
        let mut items = Vec::new();
        for a in resp.articles {
            let title = strip_html(a.title.as_deref().unwrap_or(""));
            let url = normalize_url(a.url.as_deref().unwrap_or(""));
            if title.is_empty() || url.is_empty() {
                continue;
            }
            let summary = a.description.as_deref().map(|s| truncate(&strip_html(s), 400));
            let published = a
                .published_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.with_timezone(&Utc));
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
