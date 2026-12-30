//! 可选的模型增强：对条目做一次批量标签归类 + 一句话中文摘要。
//! 不阻塞采集；仅处理热库中待处理的条目，结果写回 `tags`（合并）与 `llm_summary`。

use chrono::Utc;
use futures::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::json;

use crate::classify::known_topics;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::store::{PendingEnrich, Store};
use crate::util::truncate;

#[derive(Clone, Debug, Default)]
pub struct EnrichOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    /// 包含已有标签的未处理条目。
    pub all: bool,
    /// 重新处理已处理过的条目。
    pub redo: bool,
    pub dry_run: bool,
    pub batch_size: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnrichReport {
    pub dry_run: bool,
    pub model: String,
    pub endpoint: String,
    pub candidates: usize,
    pub batches: usize,
    pub updated: usize,
    pub failed_batches: usize,
    pub failed_items: usize,
}

fn vocabulary() -> Vec<&'static str> {
    known_topics()
        .iter()
        .copied()
        .filter(|t| *t != "all")
        .collect()
}

fn system_prompt(max_summary_chars: usize) -> String {
    format!(
        "你是中文财经与时事新闻编辑。对用户给出的每条新闻：\n\
         1) 从固定标签表中选择 1-3 个最贴切的标签（只能从下列英文标签里选，不要自造）：{tags}。\n\
         2) 用中文写一句不超过 {max} 字的客观摘要，不要编造原文没有的事实。\n\
         3) 只返回 JSON，格式为 {{\"items\":[{{\"id\":123,\"tags\":[\"oil\"],\"summary\":\"…\"}}]}}，不要输出解释或 Markdown。",
        tags = vocabulary().join(", "),
        max = max_summary_chars,
    )
}

fn build_user_prompt(batch: &[PendingEnrich], max_input_chars: usize) -> String {
    let items: Vec<serde_json::Value> = batch
        .iter()
        .map(|it| {
            let summary = it
                .summary
                .as_deref()
                .map(|s| truncate(s, max_input_chars))
                .unwrap_or_default();
            json!({
                "id": it.id,
                "title": it.title,
                "summary": summary,
                "source_id": it.source_id,
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
}

fn extract_json(content: &str) -> Option<serde_json::Value> {
    let t = content.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t).trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
        return Some(v);
    }
    let start = t.find(|c| c == '{' || c == '[')?;
    let end = t.rfind(|c| c == '}' || c == ']')?;
    if end >= start {
        serde_json::from_str::<serde_json::Value>(&t[start..=end]).ok()
    } else {
        None
    }
}

fn parse_items(value: &serde_json::Value) -> Vec<(i64, Vec<String>, Option<String>)> {
    let arr = value
        .get("items")
        .and_then(|v| v.as_array())
        .or_else(|| value.as_array());
    let Some(arr) = arr else {
        return Vec::new();
    };
    let vocab = vocabulary();
    let mut out = Vec::new();
    for item in arr {
        let id = item
            .get("id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
        let Some(id) = id else { continue };
        let mut tags: Vec<String> = Vec::new();
        match item.get("tags") {
            Some(serde_json::Value::Array(list)) => {
                for t in list {
                    if let Some(s) = t.as_str() {
                        let s = s.trim().to_ascii_lowercase();
                        if vocab.contains(&s.as_str()) && !tags.iter().any(|x| x == &s) {
                            tags.push(s);
                        }
                    }
                }
            }
            Some(serde_json::Value::String(s)) => {
                for t in s.split(|c| c == ',' || c == '，' || c == ' ') {
                    let s = t.trim().to_ascii_lowercase();
                    if vocab.contains(&s.as_str()) && !tags.iter().any(|x| x == &s) {
                        tags.push(s);
                    }
                }
            }
            _ => {}
        }
        let summary = item
            .get("summary")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        out.push((id, tags, summary));
    }
    out
}

async fn call_batch(
    client: &reqwest::Client,
    endpoint: &str,
    api_key: Option<&str>,
    model: &str,
    system: &str,
    batch: &[PendingEnrich],
    max_input_chars: usize,
) -> std::result::Result<Vec<(i64, Vec<String>, Option<String>)>, String> {
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": build_user_prompt(batch, max_input_chars)},
        ],
        "temperature": 0.1,
        "stream": false,
    });
    let mut req = client.post(endpoint).json(&body);
    if let Some(k) = api_key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.map_err(|e| format!("请求模型失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("读取模型响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "模型接口 HTTP {}: {}",
            status.as_u16(),
            truncate(text.trim(), 200)
        ));
    }
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("模型响应非 JSON: {e}"))?;
    let content = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .ok_or_else(|| "模型响应缺少 choices[0].message.content".to_string())?;
    let parsed = extract_json(content).ok_or_else(|| "模型输出不是有效 JSON".to_string())?;
    let rows = parse_items(&parsed);
    if rows.is_empty() {
        return Err("模型输出中没有可用的 items".into());
    }
    let allowed: std::collections::HashSet<i64> = batch.iter().map(|b| b.id).collect();
    Ok(rows.into_iter().filter(|(id, _, _)| allowed.contains(id)).collect())
}

pub async fn run_enrich(
    cfg: &Config,
    store: &mut Store,
    opts: &EnrichOptions,
    fmt_machine: bool,
) -> Result<EnrichReport> {
    if !cfg.llm.enabled {
        return Err(Error::Config(
            "LLM 未启用：请在配置 [llm] 中设置 enabled = true，并配置 base_url / model".into(),
        ));
    }
    let base = cfg.llm.resolved_base_url();
    let model = cfg.llm.resolved_model();
    if base.is_empty() || model.is_empty() {
        return Err(Error::Config(
            "LLM 配置不完整：需要 [llm] base_url 和 model（或环境变量 PULSE_LLM_BASE_URL / PULSE_LLM_MODEL）".into(),
        ));
    }
    let endpoint = format!("{}/chat/completions", base.trim_end_matches('/'));
    let api_key = cfg.llm.resolved_api_key();
    let batch_size = opts.batch_size.unwrap_or(cfg.llm.batch_size).max(1);
    let concurrency = cfg.llm.concurrency.max(1);
    let only_untagged = !opts.all && !opts.redo;

    let pending = store.pending_enrich(&opts.sources, only_untagged, opts.redo, opts.limit)?;
    let total = pending.len();
    if total == 0 {
        if !fmt_machine {
            eprintln!("没有待模型处理的条目。");
        }
        return Ok(EnrichReport {
            dry_run: opts.dry_run,
            model,
            endpoint,
            candidates: 0,
            batches: 0,
            updated: 0,
            failed_batches: 0,
            failed_items: 0,
        });
    }
    if !fmt_machine {
        eprintln!(
            "待模型处理 {total} 条，模型 {model}，每批 {batch_size} 条，并发 {concurrency}{}",
            if opts.dry_run { "（试运行，不写入）" } else { "" }
        );
    }
    if opts.dry_run {
        return Ok(EnrichReport {
            dry_run: true,
            model,
            endpoint,
            candidates: total,
            batches: total.div_ceil(batch_size),
            updated: 0,
            failed_batches: 0,
            failed_items: 0,
        });
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(cfg.llm.timeout_secs.max(1)))
        .build()?;
    let system = system_prompt(cfg.llm.max_summary_chars.max(20));
    let chunks: Vec<Vec<PendingEnrich>> = pending.chunks(batch_size).map(|c| c.to_vec()).collect();
    let batch_count = chunks.len();

    let results: Vec<(Vec<PendingEnrich>, std::result::Result<Vec<(i64, Vec<String>, Option<String>)>, String>)> =
        stream::iter(chunks.into_iter())
            .map(|batch| {
                let client = client.clone();
                let endpoint = endpoint.clone();
                let api_key = api_key.clone();
                let model = model.clone();
                let system = system.clone();
                async move {
                    let res = call_batch(
                        &client,
                        &endpoint,
                        api_key.as_deref(),
                        &model,
                        &system,
                        &batch,
                        cfg.llm.max_input_chars,
                    )
                    .await;
                    (batch, res)
                }
            })
            .buffer_unordered(concurrency)
            .collect()
            .await;

    let now = Utc::now();
    let mut updated = 0usize;
    let mut failed_batches = 0usize;
    let mut failed_items = 0usize;
    let max_chars = cfg.llm.max_summary_chars.max(20);
    for (batch, res) in results {
        match res {
            Ok(rows) => {
                let rows: Vec<(i64, Vec<String>, Option<String>)> = rows
                    .into_iter()
                    .map(|(id, tags, sum)| {
                        (id, tags, sum.map(|s| truncate(&s, max_chars)))
                    })
                    .collect();
                let n = store.apply_enrich_batch(&rows, now)?;
                updated += n;
                if !fmt_machine {
                    eprintln!("[模型] 一批完成：更新 {n}/{} 条", batch.len());
                }
            }
            Err(msg) => {
                failed_batches += 1;
                failed_items += batch.len();
                let ids: Vec<i64> = batch.iter().map(|b| b.id).collect();
                store.mark_llm_error(&ids, &msg)?;
                if !fmt_machine {
                    eprintln!("[模型失败] {} 条：{msg}", batch.len());
                }
            }
        }
    }

    Ok(EnrichReport {
        dry_run: false,
        model,
        endpoint,
        candidates: total,
        batches: batch_count,
        updated,
        failed_batches,
        failed_items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_fenced_and_noisy_json() {
        let v = extract_json("```json\n{\"items\":[]}\n```").unwrap();
        assert!(v.get("items").is_some());
        let v = extract_json("说明文字 {\"items\":[{\"id\":1}]} 结束").unwrap();
        assert_eq!(v["items"][0]["id"], 1);
    }

    #[test]
    fn parses_items_and_filters_unknown_tags() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"items":[{"id":7,"tags":["oil","自造标签","OIL"],"summary":" 油价下跌 "},{"id":"8","tags":"gold, tech","summary":""}]}"#,
        )
        .unwrap();
        let rows = parse_items(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, 7);
        assert_eq!(rows[0].1, vec!["oil".to_string()]);
        assert_eq!(rows[0].2.as_deref(), Some("油价下跌"));
        assert_eq!(rows[1].0, 8);
        assert_eq!(rows[1].1, vec!["gold".to_string(), "tech".to_string()]);
        assert!(rows[1].2.is_none());
    }
}
