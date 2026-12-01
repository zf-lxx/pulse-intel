//! 插件式信息源。
//!
//! 用户新增源：把 TOML/JSON 放到 `plugin_dir`（默认 `plugins/`），不必改代码或重新编译。
//! 内置 RSS 见 `catalog.rs`；API 源在本模块注册。文本插件加载见 [`dynamic`]。

use async_trait::async_trait;

use crate::config::Config;
use crate::error::Result;
use crate::http::FetchContext;
use crate::model::{RawItem, SourceMeta};

mod catalog;
mod douyin;
pub mod dynamic;
mod finnhub;
mod gdelt;
mod newsapi;
pub mod rss;
mod yahoo;

pub use catalog::all_rss;
pub use dynamic::{load_plugins, PluginReport};

#[async_trait]
pub trait Source: Send + Sync {
    fn meta(&self) -> &SourceMeta;
    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>>;
}

pub fn builtin_sources(cfg: &Config) -> Vec<Box<dyn Source>> {
    let mut out: Vec<Box<dyn Source>> = all_rss();
    out.push(Box::new(yahoo::YahooSource::new(cfg.yahoo.tickers.clone())));
    out.push(Box::new(gdelt::GdeltSource::new()));
    out.push(Box::new(newsapi::NewsapiSource::new(cfg.newsapi.clone())));
    out.push(Box::new(finnhub::FinnhubSource::new(cfg.finnhub.clone())));
    for b in douyin::DouyinHotSource::all() {
        out.push(Box::new(b));
    }
    out
}


pub fn assemble_with_report(cfg: &Config) -> (Vec<Box<dyn Source>>, PluginReport) {
    let mut sources = builtin_sources(cfg);
    let report = load_plugins(cfg.plugin_dir.as_deref(), &mut sources);
    (sources, report)
}

pub fn assemble(cfg: &Config) -> Result<Vec<Box<dyn Source>>> {
    let (sources, report) = assemble_with_report(cfg);
    for e in &report.errors {
        tracing::warn!(path = e.path.as_str(), "跳过插件: {}", e.message);
    }
    Ok(sources)
}

pub fn key_present(meta: &SourceMeta) -> bool {
    match &meta.key_env {
        Some(var) => std::env::var(var).map(|v| !v.trim().is_empty()).unwrap_or(false),
        None => true,
    }
}

pub fn is_enabled(cfg: &Config, meta: &SourceMeta) -> bool {
    cfg.is_source_enabled(&meta.id, meta.enabled_by_default, meta.requires_key, key_present(meta))
}

pub fn enabled_sources(cfg: &Config) -> Result<Vec<Box<dyn Source>>> {
    Ok(assemble(cfg)?.into_iter().filter(|s| is_enabled(cfg, s.meta())).collect())
}
