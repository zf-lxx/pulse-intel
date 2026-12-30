//! 原文抓取：按站点类型把 RSS 摘要补成正文纯文本。
//! 目前支持：Discourse 论坛（linux.do / idcflare.com）走 `/t/topic/<id>.json`；
//! 什么值得买文章页直接抓 HTML 并抽取正文容器。

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use chrono::Utc;
use futures::stream::{self, StreamExt};
use serde::Serialize;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::http::FetchContext;
use crate::store::{PendingFulltext, Store};
use crate::util::truncate;

#[derive(Clone, Debug, Default)]
pub struct FulltextOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    /// 重试此前失败/标记为不支持的条目。
    pub force: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FulltextReport {
    pub dry_run: bool,
    pub candidates: usize,
    pub updated: usize,
    pub failed: usize,
    pub unsupported: usize,
}

#[derive(Clone, Debug)]
enum Kind {
    Discourse { host: String },
    Smzdm,
}

fn detect(url: &str) -> Option<Kind> {
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    if host == "linux.do" || host == "idcflare.com" {
        Some(Kind::Discourse { host })
    } else if host == "post.smzdm.com" || host == "www.smzdm.com" || host == "smzdm.com" {
        Some(Kind::Smzdm)
    } else {
        None
    }
}

fn topic_id(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let segs: Vec<&str> = u.path().split('/').filter(|s| !s.is_empty()).collect();
    if segs.first().copied() != Some("t") {
        return None;
    }
    segs.iter()
        .skip(1)
        .find(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .map(|s| s.to_string())
}

fn remove_tag_blocks(html: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0usize;
    while let Some(pos) = lower[i..].find(&open) {
        let pos = i + pos;
        out.push_str(&html[i..pos]);
        if let Some(end) = lower[pos..].find(&close) {
            i = pos + end + close.len();
        } else {
            i = html.len();
            break;
        }
    }
    if i < html.len() {
        out.push_str(&html[i..]);
    }
    out
}

fn clean_html(html: &str) -> String {
    let s = remove_tag_blocks(html, "script");
    let s = remove_tag_blocks(&s, "style");
    crate::util::strip_html(&s)
}

/// 从 HTML 中抽取包含 marker 的那个 `<div>...</div>` 整体。
fn extract_div_containing(html: &str, marker: &str) -> Option<String> {
    let pos = html.find(marker)?;
    let start = html[..pos].rfind("<div")?;
    let bytes = html.as_bytes();
    let mut i = start;
    let mut depth = 0i32;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rel = html[i..].find('>')?;
            let end = i + rel;
            let inner = &html[i + 1..end];
            let trimmed = inner.trim_start();
            if trimmed.starts_with('/') {
                let name = trimmed[1..]
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if name == "div" {
                    depth -= 1;
                    if depth == 0 {
                        return Some(html[start..=end].to_string());
                    }
                }
            } else {
                let name = trimmed
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let self_closing = trimmed.ends_with('/');
                if name == "div" && !self_closing {
                    depth += 1;
                }
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    None
}

fn extract_article(html: &str) -> Option<String> {
    let mut raw = String::new();
    for marker in ["detail-article", "article_content"] {
        if let Some(s) = extract_div_containing(html, marker) {
            raw = s;
            break;
        }
    }
    if raw.is_empty() {
        if let Some(start) = html.find("<article") {
            if let Some(rel) = html[start..].find("</article>") {
                raw = html[start..start + rel + "</article>".len()].to_string();
            }
        }
    }
    let text = clean_html(&raw);
    if text.chars().count() < 10 {
        None
    } else {
        Some(text)
    }
}

fn discourse_text(json_bytes: &[u8]) -> std::result::Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_slice(json_bytes).map_err(|e| format!("主题 JSON 解析失败: {e}"))?;
    let posts = v
        .get("post_stream")
        .and_then(|p| p.get("posts"))
        .and_then(|p| p.as_array())
        .ok_or_else(|| "主题 JSON 缺少 post_stream.posts".to_string())?;
    let mut parts: Vec<String> = Vec::new();
    for (i, p) in posts.iter().take(10).enumerate() {
        let cooked = p.get("cooked").and_then(|c| c.as_str()).unwrap_or("");
        let text = clean_html(cooked);
        if text.is_empty() {
            continue;
        }
        if i == 0 {
            parts.push(text);
        } else {
            let user = p.get("username").and_then(|u| u.as_str()).unwrap_or("匿名");
            parts.push(format!("[回帖 {user}] {text}"));
        }
    }
    if parts.is_empty() {
        return Err("主题中没有可提取的正文".into());
    }
    Ok(truncate(&parts.join("\n\n"), 20_000))
}

fn prefix_map(cfg: &Config) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(sources) = crate::sources::assemble(cfg) else {
        return out;
    };
    for host in ["linux.do", "idcflare.com"] {
        let needle = format!("https://{host}");
        for s in &sources {
            let ep = &s.meta().endpoint;
            if let Some(pos) = ep.find(&needle) {
                if pos > 0 {
                    out.insert(host.to_string(), ep[..pos].to_string());
                    out.entry("_any".to_string()).or_insert_with(|| ep[..pos].to_string());
                }
                break;
            }
        }
    }
    out
}

fn clean_markdown(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    for raw_line in md.lines() {
        let line = raw_line.trim_end();
        let t = line.trim_start();
        if t.starts_with("![") || (t.starts_with('[') && t.ends_with(')') && t.contains("![")) {
            continue;
        }
        let mut converted = String::new();
        let mut rest = line;
        while let Some(pos) = rest.find('[') {
            let after = &rest[pos + 1..];
            let Some(close) = after.find(']') else { break };
            let label = &after[..close];
            let tail = &after[close + 1..];
            if let Some(tail2) = tail.strip_prefix('(') {
                if let Some(_end) = tail2.find(')') {
                    // keep label, drop URL
                    converted.push_str(&rest[..pos]);
                    converted.push_str(label);
                    rest = &tail2[_end + 1..];
                    continue;
                }
            }
            converted.push_str(&rest[..pos + 1]);
            rest = after;
        }
        converted.push_str(rest);
        let line_out = converted.trim().to_string();
        if !line_out.is_empty() {
            if !out.is_empty() { out.push('\n'); }
            out.push_str(&line_out);
        }
    }
    out
}

async fn browser_text(cfg: &Config, url: &str) -> std::result::Result<String, String> {
    let bin = cfg
        .fulltext
        .browser_bin
        .as_ref()
        .ok_or_else(|| "未配置浏览器抓取".to_string())?;
    let target = match cfg.resolved_proxy_prefix() {
        Some(p) => format!("{p}{url}"),
        None => url.to_string(),
    };
    let timeout_ms = cfg.fulltext.browser_timeout_secs.saturating_mul(1000);
    let attempts: [Vec<&str>; 2] = [
        vec!["markdown", "--main-only", "--wait-until", "domcontentloaded", "--delay-ms", "2000", "--timeout"],
        vec!["markdown", "--main-only", "--timeout"],
    ];
    let mut last_err = String::new();
    for args in attempts {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(&args)
            .arg(timeout_ms.to_string())
            .arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = match tokio::time::timeout(
            Duration::from_secs(cfg.fulltext.browser_timeout_secs + 10),
            cmd.output(),
        )
        .await
        {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => return Err(format!("启动无头浏览器失败: {e}")),
            Err(_) => {
                last_err = "无头浏览器超时".to_string();
                continue;
            }
        };
        if out.status.success() {
            let md = String::from_utf8_lossy(&out.stdout);
            let cleaned = clean_markdown(&md);
            if cleaned.chars().count() >= 30 {
                return Ok(truncate(&cleaned, 20_000));
            }
            last_err = format!("正文过短（{} 字符）", cleaned.chars().count());
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            last_err = err.lines().last().unwrap_or("浏览器抓取失败").to_string();
        }
    }
    Err(last_err)
}

async fn fetch_one(
    cfg: &Config,
    ctx: &FetchContext,
    prefixes: &HashMap<String, String>,
    item: &PendingFulltext,
) -> std::result::Result<String, String> {
    match detect(&item.url) {
        Some(Kind::Discourse { host }) => {
            let id = topic_id(&item.url).ok_or_else(|| "无法从链接解析主题 id".to_string())?;
            let prefix = prefixes.get(&host).map(|s| s.as_str()).unwrap_or("");
            let url = format!("{prefix}https://{host}/t/topic/{id}.json");
            let bytes = ctx
                .get_bytes_ex(
                    &url,
                    &[("Accept".to_string(), "application/json".to_string())],
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
            discourse_text(&bytes)
        }
        Some(Kind::Smzdm) => {
            let bytes = ctx
                .get_bytes_ex(&item.url, &[], None)
                .await
                .map_err(|e| e.to_string())?;
            let html = String::from_utf8_lossy(&bytes);
            if let Some(text) = extract_article(&html) {
                return Ok(text);
            }
            // 直连偶发返回腾讯验证码页（~1.7KB）；换前缀出口再试一次。
            if let Some(prefix) = prefixes.get("_any") {
                let proxied = format!("{prefix}{}", item.url);
                if let Ok(bytes2) = ctx.get_bytes_ex(&proxied, &[], None).await {
                    let html2 = String::from_utf8_lossy(&bytes2);
                    if let Some(text) = extract_article(&html2) {
                        return Ok(text);
                    }
                }
            }
            Err(format!(
                "未找到正文容器（HTML {} 字节，可能被验证码拦截）",
                bytes.len()
            ))
        }
        None => {
            if cfg.fulltext.browser_bin.is_some() {
                browser_text(cfg, &item.url).await
            } else {
                Err("不支持的来源类型".into())
            }
        }
    }
}

pub async fn run_fulltext(
    cfg: &Config,
    store: &mut Store,
    opts: &FulltextOptions,
    fmt_machine: bool,
) -> Result<FulltextReport> {
    let pending = store.pending_fulltext(&opts.sources, opts.force, opts.limit)?;
    let browser_ok = cfg
        .fulltext
        .browser_bin
        .as_ref()
        .map(|p| p.exists())
        .unwrap_or(false);
    let mut targets: Vec<PendingFulltext> = Vec::new();
    let mut unsupported = Vec::new();
    for it in pending {
        if detect(&it.url).is_some() || browser_ok {
            targets.push(it);
        } else {
            unsupported.push(it);
        }
    }
    let candidates = targets.len();
    if !fmt_machine {
        eprintln!(
            "待抓取原文 {} 条（另有 {} 条来源不支持）{}",
            candidates,
            unsupported.len(),
            if opts.dry_run { "（试运行）" } else { "" }
        );
    }
    if opts.dry_run {
        return Ok(FulltextReport {
            dry_run: true,
            candidates,
            updated: 0,
            failed: 0,
            unsupported: unsupported.len(),
        });
    }

    if !unsupported.is_empty() {
        let ids: Vec<i64> = unsupported.iter().map(|i| i.id).collect();
        store.mark_fulltext_error(&ids, "当前版本不支持该来源的原文抓取")?;
    }
    if targets.is_empty() {
        return Ok(FulltextReport {
            dry_run: false,
            candidates: 0,
            updated: 0,
            failed: 0,
            unsupported: unsupported.len(),
        });
    }

    let ctx = FetchContext::new(cfg)?;
    let prefixes = prefix_map(cfg);
    let results: Vec<(PendingFulltext, std::result::Result<String, String>)> =
        stream::iter(targets.into_iter())
            .map(|item| {
                let ctx = ctx.clone();
                let prefixes = prefixes.clone();
                let cfg = cfg.clone();
                async move {
                    let res = fetch_one(&cfg, &ctx, &prefixes, &item).await;
                    (item, res)
                }
            })
            .buffer_unordered(if browser_ok { cfg.fulltext.browser_concurrency.max(1) } else { 2 })
            .collect()
            .await;

    let now = Utc::now();
    let mut ok_rows: Vec<(i64, String)> = Vec::new();
    let mut failed: Vec<(i64, String)> = Vec::new();
    for (item, res) in results {
        match res {
            Ok(text) => ok_rows.push((item.id, text)),
            Err(e) => {
                if !fmt_machine {
                    eprintln!("[原文失败] #{} {}: {e}", item.id, truncate(&item.title, 50));
                }
                failed.push((item.id, e));
            }
        }
    }
    let updated = store.apply_fulltext_batch(&ok_rows, now)?;
    for (id, msg) in &failed {
        store.mark_fulltext_error(&[*id], msg)?;
    }
    if !fmt_machine {
        eprintln!("原文抓取完成：成功更新 {updated} 条，失败 {} 条。", failed.len());
    }
    Ok(FulltextReport {
        dry_run: false,
        candidates,
        updated,
        failed: failed.len(),
        unsupported: unsupported.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_ids_from_discourse_urls() {
        assert_eq!(topic_id("https://linux.do/t/topic/3421960").as_deref(), Some("3421960"));
        assert_eq!(topic_id("https://idcflare.com/t/some-slug/123/4").as_deref(), Some("123"));
        assert_eq!(topic_id("https://linux.do/latest"), None);
    }

    #[test]
    fn detects_supported_hosts() {
        assert!(matches!(detect("https://linux.do/t/topic/1"), Some(Kind::Discourse { .. })));
        assert!(matches!(detect("https://post.smzdm.com/p/abc/"), Some(Kind::Smzdm)));
        assert!(detect("https://example.com/x").is_none());
    }

    #[test]
    fn extracts_article_div() {
        let html = "<html><body><div class='article_content'><p>这是正文内容，足够长足够长足够长足够长足够长足够长足够长足够长足够长足够长。</p></div><div>尾部</div></body></html>";
        let t = extract_article(html).unwrap();
        assert!(t.contains("这是正文内容"));
        assert!(!t.contains("尾部"));
    }

    #[test]
    fn parses_discourse_json_first_post() {
        let v = serde_json::json!({
            "post_stream": {"posts": [
                {"username": "a", "cooked": "<p>主帖正文内容</p>"},
                {"username": "b", "cooked": "<p>回帖内容</p>"}
            ]}
        });
        let s = discourse_text(v.to_string().as_bytes()).unwrap();
        assert!(s.contains("主帖正文内容"));
        assert!(s.contains("[回帖 b]"));
    }
}
