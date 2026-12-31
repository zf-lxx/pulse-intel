use std::time::Instant;

use futures::stream::{FuturesUnordered, StreamExt};
use serde::Serialize;

use crate::config::Config;
use crate::error::Result;
use crate::http::FetchContext;
use crate::model::IngestStats;
use crate::output::{pad, print_json, Format};
use crate::sources::{enabled_sources, Source};
use crate::store::Store;

#[derive(Clone, Debug, Serialize)]
pub struct SourceOutcome {
    pub id: String,
    pub name: String,
    pub ok: bool,
    pub message: String,
    pub fetched: usize,
    pub inserted: usize,
    pub duplicates: usize,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct IngestReport {
    pub ok: usize,
    pub failed: usize,
    pub fetched: usize,
    pub inserted: usize,
    pub duplicates: usize,
    pub dry_run: bool,
    pub db: String,
    pub sources: Vec<SourceOutcome>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PingResult {
    pub id: String,
    pub name: String,
    pub ok: bool,
    pub items: usize,
    pub elapsed_ms: u64,
    pub message: String,
    pub first_title: Option<String>,
    pub endpoint: String,
}

pub async fn run_ingest(
    cfg: &Config,
    store: &mut Store,
    only: &[String],
    dry_run: bool,
    fmt: Format,
) -> Result<IngestReport> {
    let ctx = FetchContext::new(cfg)?;
    let mut sources = enabled_sources(cfg)?;
    if !only.is_empty() {
        sources.retain(|s| only.iter().any(|id| id.as_str() == s.meta().id));
        if sources.is_empty() {
            eprintln!("没有匹配的已启用源: {}", only.join(", "));
        }
    }

    if fmt != Format::Json {
        eprintln!(
            "开始采集：启用 {} 个源，并发上限 {}，超时 {}s，正文上限 {} 字节{}",
            sources.len(),
            cfg.concurrency,
            cfg.timeout_secs,
            cfg.max_body_bytes,
            if dry_run { "（试运行，不写入）" } else { "" }
        );
    }

    let mut futs = FuturesUnordered::new();
    for src in sources {
        let ctx = ctx.clone();
        futs.push(async move { fetch_one(src, &ctx).await });
    }

    let mut outcomes = Vec::new();
    while let Some(item) = futs.next().await {
        let (id, name, elapsed_ms, result) = item;
        let outcome = match result {
            Ok(items) => {
                let fetched = items.len();
                let stats = if dry_run {
                    IngestStats { fetched, inserted: 0, duplicates: 0 }
                } else {
                    store.upsert_many(&items)?
                };
                let message = format!(
                    "{} 条（新增 {}，重复 {}）",
                    stats.fetched, stats.inserted, stats.duplicates
                );
                if fmt != Format::Json {
                    eprintln!("[成功] {id}  {message}  {elapsed_ms}ms");
                }
                SourceOutcome {
                    id,
                    name,
                    ok: true,
                    message,
                    fetched: stats.fetched,
                    inserted: stats.inserted,
                    duplicates: stats.duplicates,
                    elapsed_ms,
                }
            }
            Err(e) => {
                let message = e.to_string();
                if fmt != Format::Json {
                    eprintln!("[失败] {id}  {message}  {elapsed_ms}ms");
                }
                SourceOutcome {
                    id,
                    name,
                    ok: false,
                    message,
                    fetched: 0,
                    inserted: 0,
                    duplicates: 0,
                    elapsed_ms,
                }
            }
        };
        outcomes.push(outcome);
    }

    outcomes.sort_by(|a, b| a.id.cmp(&b.id));
    let report = IngestReport {
        ok: outcomes.iter().filter(|o| o.ok).count(),
        failed: outcomes.iter().filter(|o| !o.ok).count(),
        fetched: outcomes.iter().map(|o| o.fetched).sum(),
        inserted: outcomes.iter().map(|o| o.inserted).sum(),
        duplicates: outcomes.iter().map(|o| o.duplicates).sum(),
        dry_run,
        db: cfg.db_path.display().to_string(),
        sources: outcomes,
    };

    if fmt == Format::Json {
        print_json(&report)?;
    } else {
        print_ingest_table(&report);
        eprintln!(
            "完成：成功 {}，失败 {}，取回 {}，新增 {}，重复 {}。数据库：{}",
            report.ok, report.failed, report.fetched, report.inserted, report.duplicates, report.db
        );
    }
    if !dry_run {
        if cfg.translate.enabled && cfg.translate.auto {
            let opts = crate::translate::TranslateOptions {
                sources: only.to_vec(),
                ..Default::default()
            };
            match crate::translate::run_translate(cfg, store, &opts, fmt == Format::Json).await {
                Ok(rep) if fmt != Format::Json && rep.candidates > 0 => {
                    eprintln!(
                        "自动翻译：更新 {} 条，失败 {} 条，跳过 {} 条。",
                        rep.updated, rep.failed, rep.skipped
                    );
                }
                Ok(_) => {}
                Err(e) => eprintln!("自动翻译失败（采集数据已保留）: {e}"),
            }
        }
        if let Err(e) = crate::archive::maybe_auto_archive(cfg, store, fmt) {
            eprintln!("自动归档失败（热库数据未删）: {e}");
        }
    }
    Ok(report)
}

pub fn print_ingest_table(report: &IngestReport) {
    eprintln!();
    eprintln!(
        "{}  {}  {}  {}  {}  {}",
        pad("结果", 6),
        pad("源", 22),
        pad("取回", 6),
        pad("新增", 6),
        pad("重复", 6),
        "耗时/说明"
    );
    for o in &report.sources {
        let flag = if o.ok { "成功" } else { "失败" };
        let extra = if o.ok {
            format!("{}ms", o.elapsed_ms)
        } else {
            format!("{}ms  {}", o.elapsed_ms, o.message)
        };
        eprintln!(
            "{}  {}  {}  {}  {}  {}",
            pad(flag, 6),
            pad(&o.id, 22),
            pad(&o.fetched.to_string(), 6),
            pad(&o.inserted.to_string(), 6),
            pad(&o.duplicates.to_string(), 6),
            extra
        );
    }
    eprintln!();
}

pub async fn ping_sources(cfg: &Config, only: &[String], all: bool, fmt: Format) -> Result<Vec<PingResult>> {
    let ctx = FetchContext::new(cfg)?;
    let mut sources = if all {
        crate::sources::assemble(cfg)?
    } else {
        enabled_sources(cfg)?
    };
    if !only.is_empty() {
        sources.retain(|s| only.iter().any(|id| id.as_str() == s.meta().id));
        if sources.is_empty() {
            return Err(crate::error::Error::Msg(format!(
                "没有匹配的源: {}",
                only.join(", ")
            )));
        }
    }
    if fmt != Format::Json {
        eprintln!("探测 {} 个源…", sources.len());
    }
    let mut futs = FuturesUnordered::new();
    for src in sources {
        let ctx = ctx.clone();
        futs.push(async move { ping_one(src, &ctx).await });
    }
    let mut out = Vec::new();
    while let Some(r) = futs.next().await {
        if fmt != Format::Json {
            let flag = if r.ok { "通" } else { "失败" };
            let title = r.first_title.as_deref().unwrap_or("-");
            eprintln!(
                "[{flag}] {}  {} 条  {}ms  {}  |  {}",
                pad(&r.id, 22),
                r.items,
                r.elapsed_ms,
                r.message,
                truncate_one(title, 70)
            );
        }
        out.push(r);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    if fmt == Format::Json {
        print_json(&out)?;
    } else {
        let ok = out.iter().filter(|r| r.ok).count();
        eprintln!("探测完成：成功 {ok}，失败 {}。", out.len() - ok);
    }
    Ok(out)
}

async fn ping_one(src: Box<dyn Source>, ctx: &FetchContext) -> PingResult {
    let id = src.meta().id.to_string();
    let name = src.meta().name.to_string();
    let endpoint = src.meta().endpoint.to_string();
    let t0 = Instant::now();
    match src.fetch(ctx).await {
        Ok(items) => PingResult {
            first_title: items.first().map(|i| i.title.clone()),
            items: items.len(),
            elapsed_ms: t0.elapsed().as_millis() as u64,
            ok: true,
            message: "ok".into(),
            id,
            name,
            endpoint,
        },
        Err(e) => PingResult {
            id,
            name,
            ok: false,
            items: 0,
            elapsed_ms: t0.elapsed().as_millis() as u64,
            message: e.to_string(),
            first_title: None,
            endpoint,
        },
    }
}

async fn fetch_one(
    src: Box<dyn Source>,
    ctx: &FetchContext,
) -> (String, String, u64, Result<Vec<crate::model::RawItem>>) {
    let id = src.meta().id.to_string();
    let name = src.meta().name.to_string();
    let t0 = Instant::now();
    let result = src.fetch(ctx).await;
    (id, name, t0.elapsed().as_millis() as u64, result)
}

fn truncate_one(s: &str, n: usize) -> String {
    crate::util::truncate(s, n)
}
