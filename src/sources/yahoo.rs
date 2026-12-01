use async_trait::async_trait;

use crate::error::Result;
use crate::http::FetchContext;
use crate::model::{Category, RawItem, SourceMeta};

use super::rss::parse_feed_with_tz;
use crate::timeutil::resolve_assumed_tz;
use super::Source;

pub struct YahooSource {
    meta: SourceMeta,
    tickers: Vec<String>,
}

impl YahooSource {
    pub fn new(tickers: Vec<String>) -> Self {
        let tickers = if tickers.is_empty() {
            vec!["CL=F".into(), "GC=F".into(), "NQ=F".into()]
        } else {
            tickers
        };
        let mut meta = SourceMeta::builtin(
            "yahoo_finance",
            "Yahoo Finance 行情新闻",
            Category::Markets,
            "en",
            "https://feeds.finance.yahoo.com/rss/2.0/headline",
            "按代码组合的官方公开 RSS，代码可在配置中修改",
            true,
        );
        // 实际请求 URL 在 fetch 时拼出；这里保留基址便于 sources show
        let _ = &mut meta;
        Self { meta, tickers }
    }

    fn url(&self) -> String {
        let joined = self.tickers.join(",");
        let mut u = url::Url::parse(&self.meta.endpoint).expect("yahoo endpoint");
        u.query_pairs_mut()
            .append_pair("s", &joined)
            .append_pair("region", "US")
            .append_pair("lang", "en-US");
        u.to_string()
    }
}

#[async_trait]
impl Source for YahooSource {
    fn meta(&self) -> &SourceMeta {
        &self.meta
    }

    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>> {
        let url = self.url();
        let bytes = ctx.get_bytes(&url).await?;
        let tz = resolve_assumed_tz(&self.meta, ctx.default_tz);
        parse_feed_with_tz(&bytes, &self.meta, tz)
    }
}
