use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};
use pulse_intel::archive::{
    archived_keys, merged_lang_counts, merged_source_counts,
    merged_tag_counts, print_archive_list, run_archive, search_scoped, QueryScope,
    DEFAULT_SEARCH_WEEKS,
};
use pulse_intel::archive::archive_item_count;
use pulse_intel::classify::known_topics;
use pulse_intel::cliutil::{build_filter, catalog_from_config, resolve_channel_ids};
use pulse_intel::config::Config;
use pulse_intel::error::Result;
use pulse_intel::ingest::{ping_sources, run_ingest};
use pulse_intel::output::{
    pad, print_json, write_items_file, Format,
};
use pulse_intel::query::{happened, print_search, show_item};
use pulse_intel::sources::{assemble, assemble_with_report, is_enabled, key_present};
use pulse_intel::store::Store;
use pulse_intel::timeutil::{format_beijing, format_local, parse_duration_spec, parse_time_bound, tz_from_name, BoundKind, TZ_LABEL};

const AFTER_HELP: &str = "\
示例:
  pulse-intel sources
  pulse-intel search 油价 --source oilprice
  pulse-intel search 加息 --source bbc_business --source fed_all --since 24h
  pulse-intel search --tag oil --since \"2026-12-01 14:00\" --until \"2026-12-01 16:30\"
  pulse-intel what --topic gold --since 09:00 --until 11:30
  pulse-intel ingest
  pulse-intel export --tag oil --since 24h --format csv -o oil.csv
  pulse-intel archive --dry-run
  pulse-intel archive
  pulse-intel archive list
  pulse-intel search 原油 --since 2026-11-01
  pulse-intel search 原油 --live-only
  pulse-intel serve --bind 127.0.0.1:8787
  curl 'http://127.0.0.1:8787/what?topic=oil&hours=24'

渠道（源）可用 id 或显示名；查看全部渠道请运行 `pulse-intel sources`。
时间按东八区北京时间解释，输出也会标注「亚洲/上海 (UTC+8)」。
旧数据默认按周压缩到 archives/，查询会自动合并热库与相关周切片；--live-only 只查热库，--all-archives 搜全部历史。
";

#[derive(Parser)]
#[command(
    name = "pulse-intel",
    version,
    about = "插件式公开信息收集与检索：先采集，再回答「刚刚发生了什么」。",
    after_help = AFTER_HELP,
    subcommand_help_heading = "子命令",
    arg_required_else_help = true,
)]
struct Cli {
    /// 配置文件（TOML）。省略时依次尝试 ./pulse.toml、内置默认值
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
    /// 覆盖配置中的数据库路径
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    /// 更详细的日志
    #[arg(short, long, global = true)]
    verbose: bool,
    /// 机器可读 JSON（适用于支持的子命令）
    #[arg(long, global = true)]
    json: bool,
    /// 只查热库，不打开归档压缩包
    #[arg(long, global = true)]
    live_only: bool,
    /// 只查归档压缩包，不查热库
    #[arg(long, global = true)]
    archives_only: bool,
    /// 无时间窗时也搜索全部历史归档（默认只搜最近约 12 周）
    #[arg(long, global = true)]
    all_archives: bool,
    /// 覆盖配置中的归档目录
    #[arg(long, global = true)]
    archive_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 从已启用的渠道采集并写入本地 SQLite
    Ingest {
        /// 只采集指定渠道（id 或名称，可重复或逗号分隔）
        #[arg(short, long = "source", alias = "channel", alias = "only")]
        source: Vec<String>,
        /// 只拉取，不写入数据库
        #[arg(long)]
        dry_run: bool,
        /// 覆盖全局并发上限
        #[arg(long)]
        concurrency: Option<usize>,
        /// 覆盖超时（秒）
        #[arg(long)]
        timeout_secs: Option<u64>,
    },
    /// 按关键字 / 渠道 / 标签 / 时间段检索已沉淀的条目
    Search {
        /// 关键字，可省略（只按渠道、标签或时间段查）
        query: Option<String>,
        /// 限定渠道，id 或显示名；可重复或逗号分隔
        #[arg(long, alias = "channel", visible_alias = "channel")]
        source: Vec<String>,
        /// 标签，支持中英文别名；可重复或逗号分隔
        #[arg(long)]
        tag: Vec<String>,
        /// 窗口起点（北京时间）。别名 --from。如 24h、today、14:00、\"2026-12-01 14:00\"
        #[arg(long, alias = "from")]
        since: Option<String>,
        /// 窗口终点（北京时间）。别名 --to
        #[arg(long, alias = "to")]
        until: Option<String>,
        /// 快捷方式：自现在起往前 N 小时；若已给 since/until 则忽略
        #[arg(long)]
        hours: Option<u64>,
        /// 按语言过滤，如 zh、en
        #[arg(long)]
        lang: Option<String>,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
        /// Markdown 输出
        #[arg(long)]
        md: bool,
    },
    /// 按时间窗口与话题回答「刚刚发生了什么」
    #[command(visible_alias = "happened", visible_alias = "brief")]
    What {
        /// 话题：oil/gold/tech 或中文别名；可省略表示综合
        topic: Option<String>,
        /// 与位置参数相同，便于写成 --topic gold
        #[arg(long = "topic")]
        topic_opt: Option<String>,
        /// 限定渠道，id 或显示名
        #[arg(long, alias = "channel")]
        source: Vec<String>,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long, alias = "from")]
        since: Option<String>,
        #[arg(long, alias = "to")]
        until: Option<String>,
        #[arg(long)]
        hours: Option<u64>,
        /// 额外关键字
        #[arg(short, long)]
        query: Option<String>,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        md: bool,
    },
    /// 按数据库 id 或 URL 查看单条详情
    Show {
        /// 条目 id 或 URL
        key: String,
    },
    /// 列出 / 探测 / 查看 / 重载渠道（源）。别名 channels
    #[command(visible_alias = "channels")]
    Sources {
        #[command(subcommand)]
        action: Option<SourcesCmd>,
        /// 连同未启用的渠道一并列出（仅默认 list）
        #[arg(long, global = true)]
        all: bool,
    },
    /// 列出标签及条数
    Tags,
    /// 数据库概况：总量、按渠道/标签/语言、最近采集时间
    Stats,
    /// 导出条目（过滤条件与 search 相同）
    Export {
        query: Option<String>,
        #[arg(long, alias = "channel")]
        source: Vec<String>,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long, alias = "from")]
        since: Option<String>,
        #[arg(long, alias = "to")]
        until: Option<String>,
        #[arg(long)]
        hours: Option<u64>,
        #[arg(long)]
        lang: Option<String>,
        #[arg(short, long, default_value_t = 500)]
        limit: usize,
        /// 输出格式：json / csv / md
        #[arg(long, default_value = "json")]
        format: ExportFmt,
        /// 写入文件；省略则打印到标准输出
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// 按保留时长清理旧条目。优先使用 `archive` 把旧数据压缩到本地；默认不会删除尚未归档的条目。
    Prune {
        /// 保留最近多久，如 30d、14d；更早的删除
        #[arg(long)]
        keep: Option<String>,
        /// 或直接指定删除此时间之前的条目（北京时间）
        #[arg(long)]
        before: Option<String>,
        #[arg(long)]
        dry_run: bool,
        /// 清理后执行 VACUUM 回收磁盘（请手动使用，不要当作例行步骤）
        #[arg(long)]
        vacuum: bool,
        /// 同时永久删除尚未进入归档压缩包的条目（不可恢复）
        #[arg(long)]
        force: bool,
    },
    /// 把超出保留窗口的旧数据按北京时间 ISO 周压缩到本地（校验成功后才从热库移除，数据仍可查）
    Archive {
        #[command(subcommand)]
        action: Option<ArchiveCmd>,
        /// 只报告将要归档的周次与条数，不写文件、不删热库
        #[arg(long)]
        dry_run: bool,
        /// 热库保留天数（日历按亚洲/上海），覆盖配置 archive.keep_days
        #[arg(long)]
        keep_days: Option<u32>,
        /// 归档目录，覆盖配置 archive.dir
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// 列出本地归档压缩包（`archive list` 的别名）
    Archives {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// 启动只读 HTTP JSON 查询服务（热库 + 归档）
    Serve {
        /// 监听地址，如 127.0.0.1:8787 或 0.0.0.0:8787
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        /// 查询鉴权令牌（也可用环境变量 PULSE_INTEL_TOKEN；不要把密钥写进仓库）
        #[arg(long)]
        token: Option<String>,
    },
    /// 生成 shell 补全脚本（bash / zsh / fish）
    Completions {
        shell: Shell,
    },
    /// 打印当前配置路径与生效值（不会打印密钥）
    Config,
    /// 前台周期性采集；目录有新插件时会热加载
    Watch {
        /// 间隔，如 15m、10m、1h
        #[arg(long, default_value = "15m")]
        interval: String,
        #[arg(long, alias = "channel")]
        source: Vec<String>,
    },
    /// 用模型批量补充标签与一句话摘要（可选，不阻塞采集）
    Enrich {
        /// 只处理指定渠道（id 或显示名，可重复或逗号分隔）
        #[arg(short, long = "source", alias = "channel")]
        source: Vec<String>,
        /// 最多处理多少条
        #[arg(long)]
        limit: Option<usize>,
        /// 包含已有标签但尚未模型处理过的条目
        #[arg(long)]
        all: bool,
        /// 重新处理已模型处理过的条目
        #[arg(long)]
        force: bool,
        /// 只统计候选，不调用模型写库
        #[arg(long)]
        dry_run: bool,
        /// 覆盖配置中的每批条数
        #[arg(long)]
        batch_size: Option<usize>,
    },
    /// 调用翻译服务把外语条目的标题与摘要译成中文（可选）
    Translate {
        /// 只处理指定渠道（id 或显示名，可重复或逗号分隔）
        #[arg(short, long = "source", alias = "channel")]
        source: Vec<String>,
        /// 最多处理多少条
        #[arg(long)]
        limit: Option<usize>,
        /// 重新翻译已翻译过或此前失败的条目
        #[arg(long)]
        force: bool,
        /// 只统计候选，不调用翻译服务写库
        #[arg(long)]
        dry_run: bool,
        /// 覆盖源语言，如 en / ja
        #[arg(long)]
        from: Option<String>,
        /// 覆盖目标语言（默认读取 [translate] target_lang，通常为 zh-Hans）
        #[arg(long)]
        to: Option<String>,
    },
    /// 抓取条目原文正文（目前支持 linux.do / idcflare.com / 什么值得买）
    FetchFulltext {
        /// 只处理指定渠道（id 或显示名，可重复或逗号分隔）
        #[arg(short, long = "source", alias = "channel")]
        source: Vec<String>,
        /// 最多处理多少条
        #[arg(long)]
        limit: Option<usize>,
        /// 重试以前失败或标记为不支持的条目
        #[arg(long)]
        force: bool,
        /// 只统计候选，不抓取写库
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum SourcesCmd {
    /// 列出渠道：id、名称、分类、启用状态、语言
    List,
    /// 探测某个或全部渠道是否可访问
    #[command(visible_alias = "ping")]
    Test {
        /// 渠道 id 或名称；省略且加 --all 则探测全部已注册渠道
        source: Vec<String>,
        #[arg(long)]
        all: bool,
    },
    /// 查看某个渠道的 endpoint 与备注
    Show { id: String },
    /// 重新扫描插件目录并打印加载报告（无需改代码）
    Reload,
}

#[derive(Subcommand)]
enum ArchiveCmd {
    /// 执行归档（也可直接 `pulse-intel archive`）
    Run,
    /// 列出本地压缩包、周次、时间范围、条数与大小
    List,
}

#[derive(Clone, Copy, ValueEnum)]
enum ExportFmt {
    Json,
    Csv,
    Md,
}

fn init_tracing(verbose: bool) {
    let default = if verbose { "pulse_intel=debug,info" } else { "pulse_intel=info,warn" };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .init();
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    init_tracing(cli.verbose);
    if let Err(e) = real_main(cli).await {
        eprintln!("错误: {e}");
        std::process::exit(1);
    }
}

async fn real_main(cli: Cli) -> Result<()> {
    let json = cli.json;
    let mut cfg = Config::load(cli.config.as_deref())?;
    if let Some(ref db) = cli.db {
        cfg.db_path = db.clone();
    }
    if let Some(ref d) = cli.archive_dir {
        cfg.archive.dir = Some(d.clone());
    }
    let tz = tz_from_name(&cfg.timezone);
    let scope = QueryScope::from_flags(cli.live_only, cli.archives_only, cli.all_archives, cfg.archive.search_weeks)?;

    match cli.command {
        Command::Ingest { source, dry_run, concurrency, timeout_secs } => {
            if let Some(c) = concurrency { cfg.concurrency = c; }
            if let Some(t) = timeout_secs { cfg.timeout_secs = t; }
            let only = resolve_optional_channels(&cfg, &source)?;
            let mut store = Store::open(&cfg.db_path)?;
            run_ingest(&cfg, &mut store, &only, dry_run, if json { Format::Json } else { Format::Human }).await?;
        }
        Command::Search { query, source, tag, since, until, hours, lang, limit, md } => {
            let channels = resolve_optional_channels(&cfg, &source)?;
            let (filter, label) = build_filter(
                query.as_deref(), &tag, channels, lang.as_deref(),
                since.as_deref(), until.as_deref(), hours, Some(limit), tz,
            )?;
            let store = open_store_if_live(&cfg, scope)?;
            let _ = label;
            print_search(store.as_ref(), &cfg.archive_dir(), &filter, scope, Format::from_flags(json, md, false), tz)?;
        }
        Command::What { topic, topic_opt, source, tag, since, until, hours, query, limit, md } => {
            let topic = topic_opt.or(topic).unwrap_or_else(|| "all".into());
            let hours = hours.or(if since.is_none() && until.is_none() { Some(24) } else { None });
            let channels = resolve_optional_channels(&cfg, &source)?;
            let (filter, label) = build_filter(
                query.as_deref(), &tag, channels, None,
                since.as_deref(), until.as_deref(), hours, Some(limit), tz,
            )?;
            let store = open_store_if_live(&cfg, scope)?;
            happened(store.as_ref(), &cfg.archive_dir(), &topic, &filter, scope, Format::from_flags(json, md, false), tz, &label)?;
        }
        Command::Show { key } => {
            let store = if !cli.archives_only { Some(Store::open(&cfg.db_path)?) } else { None };
            show_item(store.as_ref(), &cfg.archive_dir(), &key, if json { Format::Json } else { Format::Human }, tz)?;
        }
        Command::Sources { action, all } => {
            match action.unwrap_or(SourcesCmd::List) {
                SourcesCmd::List => list_sources(&cfg, all, json)?,
                SourcesCmd::Test { source, all } => {
                    let only = resolve_optional_channels(&cfg, &source)?;
                    ping_sources(&cfg, &only, all, if json { Format::Json } else { Format::Human }).await?;
                }
                SourcesCmd::Show { id } => show_source(&cfg, &id, json)?,
                SourcesCmd::Reload => reload_plugins(&cfg, json)?,
            }
        }
        Command::Tags => {
            let store = open_store_if_live(&cfg, scope)?;
            let rows = merged_tag_counts(store.as_ref(), &cfg.archive_dir(), scope)?;
            if json {
                print_json(&rows.iter().map(|(t, n)| serde_json::json!({"tag": t, "count": n})).collect::<Vec<_>>())?;
            } else {
                println!("标签统计（共 {} 种）  时区: {TZ_LABEL}", rows.len());
                for (t, n) in rows { println!("  {:<16} {n}", t); }
            }
        }
        Command::Stats => print_stats(&cfg, json, tz, scope)?,
        Command::Export { query, source, tag, since, until, hours, lang, limit, format, output } => {
            let channels = resolve_optional_channels(&cfg, &source)?;
            let (filter, _) = build_filter(
                query.as_deref(), &tag, channels, lang.as_deref(),
                since.as_deref(), until.as_deref(), hours, Some(limit), tz,
            )?;
            let store = open_store_if_live(&cfg, scope)?;
            let items = search_scoped(store.as_ref(), &cfg.archive_dir(), &filter, scope, None)?.items;
            let fmt = match format {
                ExportFmt::Json => Format::Json,
                ExportFmt::Csv => Format::Csv,
                ExportFmt::Md => Format::Md,
            };
            let fmt = if json { Format::Json } else { fmt };
            if let Some(path) = output {
                write_items_file(&path, &items, fmt, tz)?;
            } else {
                pulse_intel::output::print_items(&items, fmt, tz, None)?;
            }
        }
        Command::Prune { keep, before, dry_run, vacuum, force } => {
            let cutoff = if let Some(b) = before {
                parse_time_bound(&b, tz, BoundKind::Until)?
            } else if let Some(k) = keep {
                chrono::Utc::now() - parse_duration_spec(&k)?
            } else {
                return Err(pulse_intel::error::Error::Msg("请提供 --keep 30d 或 --before <时间>。旧数据请优先用 `pulse-intel archive` 压缩到本地，而不是直接删除。".into()));
            };
            let mut store = Store::open(&cfg.db_path)?;
            let candidates = store.items_before(cutoff)?;
            let (ready, skipped) = if force {
                (candidates, Vec::new())
            } else {
                let keys = archived_keys(&cfg.archive_dir())?;
                let mut ready = Vec::new();
                let mut skipped = Vec::new();
                for it in candidates {
                    if keys.contains(&(it.url.clone(), it.content_hash.clone())) || keys.iter().any(|(u, h)| u == &it.url || h == &it.content_hash) {
                        ready.push(it);
                    } else {
                        skipped.push(it);
                    }
                }
                (ready, skipped)
            };
            let n = ready.len();
            if !dry_run {
                let ids: Vec<i64> = ready.iter().map(|i| i.id).collect();
                store.delete_ids_batched(&ids, 400)?;
            }
            if json {
                print_json(&serde_json::json!({
                    "cutoff_beijing": format_beijing(cutoff),
                    "affected": n,
                    "skipped_unarchived": skipped.len(),
                    "dry_run": dry_run,
                    "force": force,
                }))?;
            } else {
                println!(
                    "{} {} 条早于 {} 的条目{}",
                    if dry_run { "将删除" } else { "已删除" },
                    n,
                    format_beijing(cutoff),
                    if dry_run { "（试运行）" } else { "" }
                );
                if !skipped.is_empty() {
                    println!(
                        "另有 {} 条尚未归档，已跳过。请先运行 `pulse-intel archive`，或在确认可丢弃时加 --force。",
                        skipped.len()
                    );
                }
            }
            if vacuum && !dry_run {
                store.vacuum()?;
                eprintln!("已执行 VACUUM。");
            }
        }
        Command::Archive { action, dry_run, keep_days, dir } => {
            match action.unwrap_or(ArchiveCmd::Run) {
                ArchiveCmd::List => {
                    let d = dir.unwrap_or_else(|| cfg.archive_dir());
                    print_archive_list(&d, json)?;
                }
                ArchiveCmd::Run => {
                    let d = dir.unwrap_or_else(|| cfg.archive_dir());
                    let keep = keep_days.unwrap_or(cfg.archive.keep_days);
                    let mut store = Store::open_with(&cfg.db_path, pulse_intel::store::OpenOpts::archive_write())?;
                    let report = run_archive(&mut store, &d, keep, dry_run, chrono::Utc::now())?;
                    if json {
                        print_json(&report)?;
                    } else {
                        report.print_human();
                    }
                }
            }
        }
        Command::Archives { dir } => {
            let d = dir.unwrap_or_else(|| cfg.archive_dir());
            print_archive_list(&d, json)?;
        }
        Command::Serve { bind, host, port, token } => {
            let bind = cfg.resolve_bind(bind.as_deref(), host.as_deref(), port);
            let token = cfg.resolve_token(token.as_deref());
            pulse_intel::server::run_server(cfg, bind, token).await?;
        }
        Command::Completions { shell } => {
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "pulse-intel", &mut std::io::stdout());
        }
        Command::Config => print_config(&cfg, json)?,
        Command::Watch { interval, source } => {
            watch_loop(&cfg, &interval, &source, json).await?;
        }
        Command::Enrich { source, limit, all, force, dry_run, batch_size } => {
            let channels = resolve_optional_channels(&cfg, &source)?;
            let mut store = Store::open(&cfg.db_path)?;
            let opts = pulse_intel::enrich::EnrichOptions {
                sources: channels,
                limit,
                all,
                redo: force,
                dry_run,
                batch_size,
            };
            let report = pulse_intel::enrich::run_enrich(&cfg, &mut store, &opts, json).await?;
            if json {
                print_json(&report)?;
            } else {
                println!(
                    "模型 {} | 候选 {} 条 | 批次 {} | 更新 {} | 失败 {} 批（{} 条）{}",
                    report.model, report.candidates, report.batches, report.updated,
                    report.failed_batches, report.failed_items,
                    if report.dry_run { "（试运行）" } else { "" }
                );
            }
        }
        Command::Translate { source, limit, force, dry_run, from, to } => {
            let channels = resolve_optional_channels(&cfg, &source)?;
            let mut store = Store::open(&cfg.db_path)?;
            let opts = pulse_intel::translate::TranslateOptions {
                sources: channels,
                limit,
                force,
                dry_run,
                from,
                to,
            };
            let report = pulse_intel::translate::run_translate(&cfg, &mut store, &opts, json).await?;
            if json {
                print_json(&report)?;
            } else {
                println!(
                    "翻译 {} | 目标 {} | 候选 {} 条 | 更新 {} | 失败 {} | 跳过 {} {}",
                    report.endpoint,
                    report.target_lang,
                    report.candidates,
                    report.updated,
                    report.failed,
                    report.skipped,
                    if report.dry_run { "（试运行）" } else { "" }
                );
            }
        }
        Command::FetchFulltext { source, limit, force, dry_run } => {
            let channels = resolve_optional_channels(&cfg, &source)?;
            let mut store = Store::open(&cfg.db_path)?;
            let opts = pulse_intel::fulltext::FulltextOptions {
                sources: channels,
                limit,
                force,
                dry_run,
            };
            let report = pulse_intel::fulltext::run_fulltext(&cfg, &mut store, &opts, json).await?;
            if json {
                print_json(&report)?;
            } else {
                println!(
                    "原文抓取 | 候选 {} 条 | 更新 {} | 失败 {} | 不支持 {} {}",
                    report.candidates,
                    report.updated,
                    report.failed,
                    report.unsupported,
                    if report.dry_run { "（试运行）" } else { "" }
                );
            }
        }
    }
    Ok(())
}

fn resolve_optional_channels(cfg: &Config, specs: &[String]) -> Result<Vec<String>> {
    if specs.iter().all(|s| s.trim().is_empty()) && specs.is_empty() {
        return Ok(Vec::new());
    }
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    resolve_channel_ids(&catalog_from_config(cfg)?, specs)
}

fn list_sources(cfg: &Config, all: bool, json: bool) -> Result<()> {
    let (sources, report) = assemble_with_report(cfg);
    report.print_stderr(false);
    #[derive(serde::Serialize)]
    struct Row<'a> {
        id: &'a str,
        name: &'a str,
        category: &'a str,
        category_key: &'a str,
        language: &'a str,
        enabled: bool,
        origin: &'a str,
        plugin_file: Option<&'a str>,
    }
    let mut rows: Vec<(bool, Row<'_>)> = Vec::new();
    // need owned data because of lifetime... build owned
    #[derive(serde::Serialize)]
    struct OwnedRow {
        id: String,
        name: String,
        category: String,
        category_key: String,
        language: String,
        enabled: bool,
        origin: String,
        plugin_file: Option<String>,
        notes: String,
        endpoint: String,
    }
    let mut owned = Vec::new();
    for s in &sources {
        let m = s.meta();
        let enabled = is_enabled(cfg, m);
        if !all && !enabled { continue; }
        owned.push(OwnedRow {
            id: m.id.clone(),
            name: m.name.clone(),
            category: m.category.as_zh().to_string(),
            category_key: m.category.as_key().to_string(),
            language: m.language.clone(),
            enabled,
            origin: if m.plugin_file.is_some() { "插件".into() } else { "内置".into() },
            plugin_file: m.plugin_file.clone(),
            notes: m.notes.clone(),
            endpoint: m.endpoint.clone(),
        });
    }
    if json {
        print_json(&owned)?;
        return Ok(());
    }
    println!("渠道列表（{} 个{}）  时区: {TZ_LABEL}", owned.len(), if all { "，含未启用" } else { "已启用" });
    println!(
        "{}  {}  {}  {}  {}  {}",
        pad("状态", 6),
        pad("id", 22),
        pad("分类", 10),
        pad("语言", 6),
        pad("来源", 6),
        "名称"
    );
    for r in &owned {
        println!(
            "{}  {}  {}  {}  {}  {}",
            pad(if r.enabled { "启用" } else { "关闭" }, 6),
            pad(&r.id, 22),
            pad(&r.category, 10),
            pad(&r.language, 6),
            pad(&r.origin, 6),
            r.name
        );
    }
    println!();
    println!("查询时可用 id 或显示名，例如: pulse-intel search 油价 --source oilprice");
    println!("话题别名: {}", known_topics().join(", "));
    let _ = rows;
    Ok(())
}

fn show_source(cfg: &Config, key: &str, json: bool) -> Result<()> {
    let sources = assemble(cfg)?;
    let cat = pulse_intel::cliutil::catalog_from_sources(&sources);
    let ids = resolve_channel_ids(&cat, &[key.to_string()])?;
    let id = ids.into_iter().next().ok_or_else(|| pulse_intel::error::Error::Msg("未指定渠道".into()))?;
    let src = sources.iter().find(|s| s.meta().id == id).unwrap();
    let m = src.meta();
    if json {
        print_json(&serde_json::json!({
            "id": m.id,
            "name": m.name,
            "category": m.category.as_zh(),
            "language": m.language,
            "enabled": is_enabled(cfg, m),
            "endpoint": m.endpoint,
            "notes": m.notes,
            "timezone": m.timezone,
            "plugin_file": m.plugin_file,
            "requires_key": m.requires_key,
            "key_env": m.key_env,
            "key_present": key_present(m),
        }))?;
    } else {
        println!("id:          {}", m.id);
        println!("名称:        {}", m.name);
        println!("分类:        {} ({})", m.category.as_zh(), m.category.as_key());
        println!("语言:        {}", m.language);
        println!("启用:        {}", if is_enabled(cfg, m) { "是" } else { "否" });
        println!("来源:        {}", if m.plugin_file.is_some() { "插件" } else { "内置" });
        if let Some(p) = &m.plugin_file { println!("插件文件:    {p}"); }
        println!("endpoint:    {}", m.endpoint);
        if let Some(tz) = &m.timezone { println!("假设时区:    {tz}"); }
        if m.requires_key {
            println!("密钥:        {} ({})", m.key_env.as_deref().unwrap_or("?"), if key_present(m) { "已配置" } else { "未配置" });
        }
        if !m.notes.is_empty() { println!("备注:        {}", m.notes); }
        println!("无偏移时间戳按 {} 解释。", m.timezone.as_deref().unwrap_or(&cfg.timezone));
    }
    Ok(())
}

fn reload_plugins(cfg: &Config, json: bool) -> Result<()> {
    let (sources, report) = assemble_with_report(cfg);
    if json {
        print_json(&serde_json::json!({
            "dir": report.dir,
            "files_scanned": report.files_scanned,
            "loaded": report.loaded,
            "overridden": report.overridden,
            "errors": report.errors.iter().map(|e| serde_json::json!({"path": e.path, "message": e.message})).collect::<Vec<_>>(),
            "total_sources": sources.len(),
        }))?;
    } else {
        report.print_stderr(true);
        println!("当前共 {} 个已注册渠道（含内置）。后续 ingest / sources / search 都会使用这份清单。", sources.len());
        println!("同 id 时插件覆盖内置。");
    }
    Ok(())
}

fn print_stats(cfg: &Config, json: bool, tz: chrono_tz::Tz, scope: QueryScope) -> Result<()> {
    let store = open_store_if_live(cfg, scope)?;
    let live = if let Some(s) = store.as_ref() { s.count()? } else { 0 };
    let arch = archive_item_count(&cfg.archive_dir(), scope)?;
    let n = live + arch;
    let latest_pub = store.as_ref().and_then(|s| s.latest_published().ok()).flatten();
    let latest_ing = store.as_ref().and_then(|s| s.latest_ingested().ok()).flatten();
    let by_src = merged_source_counts(store.as_ref(), &cfg.archive_dir(), scope)?;
    let by_tag = merged_tag_counts(store.as_ref(), &cfg.archive_dir(), scope)?;
    let by_lang = merged_lang_counts(store.as_ref(), &cfg.archive_dir(), scope)?;
    let db_size = std::fs::metadata(&cfg.db_path).map(|m| m.len()).unwrap_or(0);
    if json {
        print_json(&serde_json::json!({
            "db": cfg.db_path,
            "db_bytes": db_size,
            "count": n,
            "live_count": live,
            "archive_count": arch,
            "latest_published_utc": latest_pub.map(|t| t.to_rfc3339()),
            "latest_published_beijing": latest_pub.map(format_beijing),
            "latest_ingested_utc": latest_ing.map(|t| t.to_rfc3339()),
            "latest_ingested_beijing": latest_ing.map(format_beijing),
            "by_source": by_src,
            "by_tag": by_tag,
            "by_lang": by_lang,
            "timezone": TZ_LABEL,
        }))?;
        return Ok(());
    }
    println!("数据库: {}  ({} 字节)", cfg.db_path.display(), db_size);
    println!("条目总数: {n}  （热库 {live}，归档 {arch}；归档按 manifest 合计，成功归档后与热库基本不重叠）");
    if let Some(t) = latest_pub { println!("最新发布时间: {}", format_local(t, tz)); }
    if let Some(t) = latest_ing { println!("最近采集时间: {}", format_local(t, tz)); }
    println!("\n按渠道:");
    for (id, c, latest) in &by_src {
        let latest = latest.as_deref().and_then(pulse_intel::timeutil::parse_rfc3339).map(|t| format_local(t, tz)).unwrap_or_else(|| "-".into());
        println!("  {id:<22} {c:>6}    最近 {latest}");
    }
    println!("\n按标签:");
    for (t, c) in &by_tag { println!("  {t:<16} {c}"); }
    println!("\n按语言:");
    for (l, c) in &by_lang { println!("  {l:<8} {c}"); }
    Ok(())
}

fn print_config(cfg: &Config, json: bool) -> Result<()> {
    let path = cfg.loaded_from.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "（内置默认，未加载文件）".into());
    if json {
        print_json(&serde_json::json!({
            "loaded_from": cfg.loaded_from,
            "llm_enabled": cfg.llm.enabled,
            "llm_base_url": cfg.llm.resolved_base_url(),
            "llm_model": cfg.llm.resolved_model(),
            "llm_key": if cfg.llm.resolved_api_key().is_some() { "已配置（不显示）" } else { "未配置" },
            "llm_batch_size": cfg.llm.batch_size,
            "llm_concurrency": cfg.llm.concurrency,
            "translate_enabled": cfg.translate.enabled,
            "translate_auto": cfg.translate.auto,
            "translate_endpoint": cfg.translate.endpoint(),
            "translate_target_lang": cfg.translate.resolved_target_lang(),
            "translate_token": if cfg.translate.resolved_token().is_some() { "已配置（不显示）" } else { "未配置" },
            "translate_concurrency": cfg.translate.concurrency,
            "db_path": cfg.db_path,
            "concurrency": cfg.concurrency,
            "timeout_secs": cfg.timeout_secs,
            "retries": cfg.retries,
            "max_body_bytes": cfg.max_body_bytes,
            "user_agent": cfg.user_agent,
            "timezone": cfg.timezone,
            "plugin_dir": cfg.plugin_dir,
            "enabled_sources": cfg.enabled_sources,
            "disabled_sources": cfg.disabled_sources,
            "yahoo_tickers": cfg.yahoo.tickers,
            "newsapi_enabled": cfg.newsapi.enabled,
            "newsapi_key": if std::env::var("NEWSAPI_KEY").ok().filter(|s| !s.is_empty()).is_some() { "已配置（不显示）" } else { "未配置" },
            "finnhub_enabled": cfg.finnhub.enabled,
            "finnhub_key": if std::env::var("FINNHUB_API_KEY").ok().filter(|s| !s.is_empty()).is_some() { "已配置（不显示）" } else { "未配置" },
            "archive_dir": cfg.archive_dir(),
            "archive_keep_days": cfg.archive.keep_days,
            "archive_auto": cfg.archive.auto,
            "archive_search_weeks": cfg.archive.search_weeks,
            "server_bind": cfg.server.bind,
            "server_token": if cfg.resolve_token(None).is_some() { "已配置（不显示）" } else { "未配置" },
        }))?;
    } else {
        println!("配置文件:    {path}");
        println!("数据库:      {}", cfg.db_path.display());
        println!("时区:        {}（显示一律按 {TZ_LABEL}）", cfg.timezone);
        println!("并发上限:    {}", cfg.concurrency);
        println!("超时:        {}s  重试: {}", cfg.timeout_secs, cfg.retries);
        println!("正文上限:    {} 字节", cfg.max_body_bytes);
        println!("User-Agent:  {}", cfg.user_agent);
        println!("插件目录:    {}", cfg.plugin_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "（未设置）".into()));
        println!("禁用渠道:    {}", if cfg.disabled_sources.is_empty() { "（无）".into() } else { cfg.disabled_sources.join(", ") });
        println!("Yahoo 代码:  {}", cfg.yahoo.tickers.join(", "));
        println!("NewsAPI:     {}，{}", if cfg.newsapi.enabled { "配置已请求启用" } else { "关闭" }, if std::env::var("NEWSAPI_KEY").ok().filter(|s| !s.is_empty()).is_some() { "密钥已配置（不显示）" } else { "未设置 NEWSAPI_KEY" });
        println!("Finnhub:     {}，{}", if cfg.finnhub.enabled { "配置已请求启用" } else { "关闭" }, if std::env::var("FINNHUB_API_KEY").ok().filter(|s| !s.is_empty()).is_some() { "密钥已配置（不显示）" } else { "未设置 FINNHUB_API_KEY" });
        println!("归档目录:    {}", cfg.archive_dir().display());
        println!("热库保留:    {} 天（亚洲/上海日历）  自动归档: {}  默认检索归档周: {}", cfg.archive.keep_days, if cfg.archive.auto { "开" } else { "关" }, if cfg.archive.search_weeks == 0 { DEFAULT_SEARCH_WEEKS } else { cfg.archive.search_weeks });
        println!("服务监听:    {}", if cfg.server.bind.trim().is_empty() { "127.0.0.1:8787" } else { cfg.server.bind.trim() });
        println!("服务令牌:    {}", if cfg.resolve_token(None).is_some() { "已配置（不显示）" } else { "未配置（仅建议绑在 127.0.0.1）" });
        println!(
            "模型增强:    {}，模型 {}，接口 {}，密钥 {}",
            if cfg.llm.enabled { "启用" } else { "关闭" },
            if cfg.llm.resolved_model().is_empty() { "（未配置）".into() } else { cfg.llm.resolved_model() },
            cfg.llm.resolved_base_url(),
            if cfg.llm.resolved_api_key().is_some() { "已配置（不显示）" } else { "未配置" }
        );
        println!(
            "翻译:        {}，自动 {}，目标 {}，接口 {}，令牌 {}",
            if cfg.translate.enabled { "启用" } else { "关闭" },
            if cfg.translate.auto { "开" } else { "关" },
            cfg.translate.resolved_target_lang(),
            cfg.translate.endpoint(),
            if cfg.translate.resolved_token().is_some() { "已配置（不显示）" } else { "未配置" }
        );
    }
    Ok(())
}

fn open_store_if_live(cfg: &Config, scope: QueryScope) -> Result<Option<Store>> {
    if scope.live {
        Ok(Some(Store::open(&cfg.db_path)?))
    } else {
        Ok(None)
    }
}

async fn watch_loop(cfg: &Config, interval: &str, source: &[String], json: bool) -> Result<()> {
    let dur = parse_duration_spec(interval)?;
    let only = resolve_optional_channels(cfg, source)?;
    let fmt = if json { Format::Json } else { Format::Human };
    eprintln!("前台周期性采集，间隔 {}，按 Ctrl-C 结束。插件目录变更会在下一轮或监视到后热加载。", interval);
    let mut store = Store::open(&cfg.db_path)?;
    let plugin_dir = cfg.plugin_dir.clone();
    let mut rx = watch_plugin_dir(plugin_dir.as_deref());
    let mut ticker = tokio::time::interval(dur.to_std().unwrap_or(std::time::Duration::from_secs(900)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                eprintln!("已停止。");
                break;
            }
            ev = recv_watch(&mut rx) => {
                if ev {
                    eprintln!("检测到插件目录变化，已准备在下一轮采集使用新清单。");
                    let _ = assemble_with_report(cfg);
                }
            }
            _ = ticker.tick() => {
                run_ingest(cfg, &mut store, &only, false, fmt).await?;
            }
        }
    }
    Ok(())
}

fn watch_plugin_dir(_dir: Option<&std::path::Path>) -> Option<tokio::sync::mpsc::UnboundedReceiver<bool>> {
    // 无 notify 时返回 None；采集循环每轮都会重新 assemble，本身已热加载。
    None
}

async fn recv_watch(rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<bool>>) -> bool {
    if let Some(rx) = rx {
        rx.recv().await.unwrap_or(false)
    } else {
        std::future::pending::<bool>().await
    }
}

