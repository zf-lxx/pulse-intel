//! 可选的机器翻译：调用 MTranServer（/translate）把外语条目的标题与摘要翻译成中文。
//! 默认关闭；不阻塞采集。结果写入 `translated_title` / `translated_summary` / `translate_at`。

use chrono::Utc;
use futures::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::json;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::store::{PendingTranslate, Store};
use crate::util::truncate;

#[derive(Clone, Debug, Default)]
pub struct TranslateOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    /// 重新翻译已翻译或此前失败的条目。
    pub force: bool,
    pub dry_run: bool,
    /// 覆盖每条目的源语言（默认按条目 language 判断）。
    pub from: Option<String>,
    /// 覆盖配置中的目标语言。
    pub to: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TranslateReport {
    pub dry_run: bool,
    pub endpoint: String,
    pub target_lang: String,
    pub candidates: usize,
    pub updated: usize,
    pub failed: usize,
    pub skipped: usize,
}

#[derive(Clone, Debug)]
struct Job {
    item: PendingTranslate,
    from: String,
}

/// 把条目语言/配置语言归一成翻译服务可接受的语言代码。
/// 例如 `English`/`en-US` → `en`，`zh`/`zh-CN`/`zh-Hans` → `zh-Hans`，`ja` → `ja`。
pub fn normalize_lang(raw: &str) -> Option<String> {
    let l = raw.trim().to_ascii_lowercase().replace('_', "-");
    if l.is_empty() {
        return None;
    }
    let primary = l.split('-').next().unwrap_or("");
    let code = match primary {
        "en" | "english" => "en".to_string(),
        "zh" | "chinese" | "cn" => {
            if l.contains("hant") || l.contains("-tw") || l.contains("-hk") || l.contains("-mo") {
                "zh-Hant".to_string()
            } else {
                "zh-Hans".to_string()
            }
        }
        "ja" | "jp" | "japanese" => "ja".to_string(),
        "ko" | "kr" | "korean" => "ko".to_string(),
        "de" | "german" => "de".to_string(),
        "fr" | "french" => "fr".to_string(),
        "es" | "spanish" => "es".to_string(),
        "pt" | "portuguese" => "pt".to_string(),
        "ru" | "russian" => "ru".to_string(),
        "it" | "italian" => "it".to_string(),
        "ar" | "arabic" => "ar".to_string(),
        "nl" | "dutch" => "nl".to_string(),
        "pl" | "polish" => "pl".to_string(),
        "tr" | "turkish" => "tr".to_string(),
        "vi" | "vietnamese" => "vi".to_string(),
        "th" | "thai" => "th".to_string(),
        "id" | "indonesian" => "id".to_string(),
        _ => primary.to_string(),
    };
    if code.is_empty() {
        None
    } else {
        Some(code)
    }
}

fn primary(lang: &str) -> &str {
    lang.split(['-', '_']).next().unwrap_or(lang)
}

pub fn same_language(a: &str, b: &str) -> bool {
    let Some(na) = normalize_lang(a) else { return false };
    let Some(nb) = normalize_lang(b) else { return false };
    na.eq_ignore_ascii_case(&nb)
        || (primary(&na).eq_ignore_ascii_case(primary(&nb))
            && primary(&na) == "zh")
}

fn source_lang_for(item: &PendingTranslate, opts: &TranslateOptions, cfg: &Config, target: &str) -> Option<String> {
    if let Some(from) = opts.from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let from = normalize_lang(from).unwrap_or_else(|| from.to_string());
        if same_language(&from, target) {
            return None;
        }
        return Some(from);
    }
    let lang = normalize_lang(&item.language)
        .or_else(|| normalize_lang(&cfg.translate.default_from))
        .unwrap_or_else(|| "en".to_string());
    if same_language(&lang, target) {
        None
    } else {
        Some(lang)
    }
}

async fn call_translate(
    client: &reqwest::Client,
    endpoint: &str,
    token: Option<&str>,
    from: &str,
    to: &str,
    text: &str,
    max_chars: usize,
) -> std::result::Result<String, String> {
    let input = truncate(text.trim(), max_chars.max(1));
    if input.is_empty() {
        return Ok(String::new());
    }
    let body = json!({"from": from, "to": to, "text": input});
    let mut req = client.post(endpoint).json(&body);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.map_err(|e| format!("请求翻译服务失败: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取翻译响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "翻译接口 HTTP {}: {}",
            status.as_u16(),
            truncate(text.trim(), 200)
        ));
    }
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("翻译响应非 JSON: {e}"))?;
    if let Some(err) = v.get("error").and_then(|x| x.as_str()) {
        return Err(format!("翻译接口错误: {err}"));
    }
    let result = v
        .get("result")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "翻译响应缺少 result 字段".to_string())?;
    Ok(result.trim().to_string())
}

async fn translate_job(
    cfg: &Config,
    client: &reqwest::Client,
    endpoint: &str,
    token: Option<&str>,
    target: &str,
    job: Job,
) -> (Job, std::result::Result<(Option<String>, Option<String>), String>) {
    let max_chars = cfg.translate.max_chars;
    let mut res: std::result::Result<(Option<String>, Option<String>), String> = async {
        let title = call_translate(
            client,
            endpoint,
            token,
            &job.from,
            target,
            &job.item.title,
            max_chars,
        )
        .await?;
        let translated_title = if title.trim().is_empty() {
            None
        } else {
            Some(title)
        };
        let translated_summary = match job.item.summary.as_deref() {
            Some(s) if !s.trim().is_empty() => {
                let out = call_translate(client, endpoint, token, &job.from, target, s, max_chars).await?;
                if out.trim().is_empty() {
                    None
                } else {
                    Some(out)
                }
            }
            _ => None,
        };
        if translated_title.is_none() {
            return Err("翻译结果为空".to_string());
        }
        Ok((translated_title, translated_summary))
    }
    .await;
    // 传输错误重试一次（本地/网络偶发 reset / timeout）。
    if let Err(e) = &res {
        if e.contains("请求翻译服务失败") || e.contains("读取翻译响应失败") {
            res = async {
                let title = call_translate(
                    client,
                    endpoint,
                    token,
                    &job.from,
                    target,
                    &job.item.title,
                    max_chars,
                )
                .await?;
                let translated_title = if title.trim().is_empty() { None } else { Some(title) };
                let translated_summary = match job.item.summary.as_deref() {
                    Some(s) if !s.trim().is_empty() => {
                        let out =
                            call_translate(client, endpoint, token, &job.from, target, s, max_chars).await?;
                        if out.trim().is_empty() { None } else { Some(out) }
                    }
                    _ => None,
                };
                if translated_title.is_none() {
                    return Err("翻译结果为空".to_string());
                }
                Ok((translated_title, translated_summary))
            }
            .await;
        }
    }
    (job, res)
}

pub async fn run_translate(
    cfg: &Config,
    store: &mut Store,
    opts: &TranslateOptions,
    fmt_machine: bool,
) -> Result<TranslateReport> {
    if !cfg.translate.enabled {
        return Err(Error::Config(
            "翻译未启用：请在配置 [translate] 中设置 enabled = true".into(),
        ));
    }
    let endpoint = cfg.translate.endpoint();
    if endpoint.is_empty() || endpoint == "/translate" {
        return Err(Error::Config(
            "翻译配置不完整：需要 [translate] base_url（或环境变量 PULSE_TRANSLATE_BASE_URL）".into(),
        ));
    }
    let target = opts
        .to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| normalize_lang(s).unwrap_or_else(|| s.to_string()))
        .unwrap_or_else(|| {
            let t = cfg.translate.resolved_target_lang();
            normalize_lang(&t).unwrap_or(t)
        });

    let pending = store.pending_translate(&opts.sources, opts.force, opts.limit, &target)?;
    let mut jobs = Vec::new();
    let mut skipped = 0usize;
    for item in pending {
        match source_lang_for(&item, opts, cfg, &target) {
            Some(from) => jobs.push(Job { item, from }),
            None => skipped += 1,
        }
    }
    let candidates = jobs.len();
    if !fmt_machine {
        eprintln!(
            "待翻译 {} 条（另有 {} 条无需翻译/跳过），目标语言 {}，接口 {}{}",
            candidates,
            skipped,
            target,
            endpoint,
            if opts.dry_run { "（试运行，不写入）" } else { "" }
        );
    }
    if opts.dry_run {
        return Ok(TranslateReport {
            dry_run: true,
            endpoint,
            target_lang: target,
            candidates,
            updated: 0,
            failed: 0,
            skipped,
        });
    }
    if jobs.is_empty() {
        return Ok(TranslateReport {
            dry_run: false,
            endpoint,
            target_lang: target,
            candidates: 0,
            updated: 0,
            failed: 0,
            skipped,
        });
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(cfg.translate.timeout_secs.max(1)))
        .user_agent(&cfg.user_agent)
        .build()?;
    let token = cfg.translate.resolved_token();
    let concurrency = cfg.translate.concurrency.max(1);
    let results: Vec<(Job, std::result::Result<(Option<String>, Option<String>), String>)> =
        stream::iter(jobs.into_iter())
            .map(|job| {
                let client = client.clone();
                let endpoint = endpoint.clone();
                let token = token.clone();
                let target = target.clone();
                async move {
                    translate_job(cfg, &client, &endpoint, token.as_deref(), &target, job).await
                }
            })
            .buffer_unordered(concurrency)
            .collect()
            .await;

    let now = Utc::now();
    let mut ok_rows: Vec<(i64, Option<String>, Option<String>)> = Vec::new();
    let mut failed: Vec<(i64, String)> = Vec::new();
    for (job, res) in results {
        match res {
            Ok((title, summary)) => ok_rows.push((job.item.id, title, summary)),
            Err(e) => {
                if !fmt_machine {
                    eprintln!(
                        "[翻译失败] #{} {}: {e}",
                        job.item.id,
                        truncate(&job.item.title, 50)
                    );
                }
                failed.push((job.item.id, e));
            }
        }
    }
    let updated = store.apply_translate_batch(&ok_rows, now)?;
    for (id, msg) in &failed {
        store.mark_translate_error(&[*id], msg)?;
    }
    if !fmt_machine {
        eprintln!(
            "翻译完成：成功更新 {updated} 条，失败 {} 条，跳过 {} 条。",
            failed.len(),
            skipped
        );
    }
    Ok(TranslateReport {
        dry_run: false,
        endpoint,
        target_lang: target,
        candidates,
        updated,
        failed: failed.len(),
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use chrono::TimeZone;
    use serde::Deserialize;

    #[test]
    fn normalizes_languages() {
        assert_eq!(normalize_lang("English").as_deref(), Some("en"));
        assert_eq!(normalize_lang("en-US").as_deref(), Some("en"));
        assert_eq!(normalize_lang("zh_CN").as_deref(), Some("zh-Hans"));
        assert_eq!(normalize_lang("zh-Hant").as_deref(), Some("zh-Hant"));
        assert_eq!(normalize_lang("Japanese").as_deref(), Some("ja"));
        assert_eq!(normalize_lang("  ").as_deref(), None);
        assert!(same_language("zh", "zh-Hans"));
        assert!(!same_language("en", "zh-Hans"));
    }

    #[derive(Deserialize)]
    struct Req {
        #[allow(dead_code)]
        from: String,
        #[allow(dead_code)]
        to: String,
        text: String,
    }

    async fn fake_translate(headers: HeaderMap, Json(req): Json<Req>) -> (StatusCode, Json<serde_json::Value>) {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth != "Bearer test-token" {
            return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauthorized"})));
        }
        if req.text.contains("FAIL") {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "bad text"})));
        }
        let result = if req.text.contains("Oil") {
            "油价大涨".to_string()
        } else if req.text.contains("crude") {
            "原油库存下降".to_string()
        } else {
            format!("译文：{}", req.text)
        };
        (StatusCode::OK, Json(json!({"result": result})))
    }

    fn raw(title: &str, summary: &str, url: &str, lang: &str) -> crate::model::RawItem {
        crate::model::RawItem {
            source_id: "test".into(),
            source_name: "测试源".into(),
            title: title.into(),
            url: url.into(),
            published_at: Some(Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap()),
            summary: Some(summary.into()),
            language: lang.into(),
            tags: vec![],
            content_hash: format!("h-{url}"),
        }
    }

    #[tokio::test]
    async fn translates_pending_items_and_filters_target_lang() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route("/translate", post(fake_translate));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.db");
        let mut store = Store::open(&db).unwrap();
        store
            .upsert_many(&[
                raw("Oil jumps after inventory draw", "WTI crude stock fell", "https://ex.com/1", "en"),
                raw("Wire transfer news", "Details about wire", "https://ex.com/2", "English"),
                raw("中文条目", "中文摘要", "https://ex.com/3", "zh"),
                raw("FAIL item", "bad", "https://ex.com/4", "en"),
            ])
            .unwrap();

        let mut cfg = Config::default();
        cfg.translate.enabled = true;
        cfg.translate.base_url = format!("http://{addr}");
        cfg.translate.token = Some("test-token".into());
        cfg.translate.token_env = "TEST_UNSET_TOKEN_ENV".into();
        cfg.translate.concurrency = 2;

        let report = run_translate(&cfg, &mut store, &TranslateOptions::default(), true)
            .await
            .unwrap();
        assert_eq!(report.candidates, 3);
        assert_eq!(report.updated, 2);
        assert_eq!(report.failed, 1);
        assert_eq!(report.skipped, 0);

        let item1 = store.get_by_url("https://ex.com/1").unwrap().unwrap();
        assert_eq!(item1.translated_title.as_deref(), Some("油价大涨"));
        assert_eq!(item1.translated_summary.as_deref(), Some("原油库存下降"));
        assert!(item1.translate_at.is_some());
        assert!(item1.translate_error.is_none());

        let item3 = store.get_by_url("https://ex.com/3").unwrap().unwrap();
        assert!(item3.translated_title.is_none());
        assert!(item3.translate_at.is_none());

        let item4 = store.get_by_url("https://ex.com/4").unwrap().unwrap();
        assert!(item4.translate_error.is_some());
        assert!(item4.translate_at.is_none());

        // 译文进入 FTS：中文关键词可以命中英文原文条目。
        let hits = store
            .search(&crate::store::ItemFilter {
                query: Some("油价大涨".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://ex.com/1");

        // dry-run 不重复处理已成功条目。
        let report2 = run_translate(&cfg, &mut store, &TranslateOptions { dry_run: true, ..Default::default() }, true)
            .await
            .unwrap();
        assert_eq!(report2.candidates, 0);
    }
}
