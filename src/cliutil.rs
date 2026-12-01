//! CLI 共用：渠道（源）解析、过滤条件组装。

use chrono_tz::Tz;

use crate::classify::parse_tag_list;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::sources::{assemble, Source};
use crate::store::ItemFilter;
use crate::timeutil::parse_window_args;

/// 拆开重复参数或逗号/中文逗号分隔的列表。
pub fn split_csv_args(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for v in values {
        for part in v.split(|c: char| c == ',' || c == '，') {
            let s = part.trim();
            if !s.is_empty() && !out.iter().any(|x: &String| x == s) {
                out.push(s.to_string());
            }
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct ChannelRef {
    pub id: String,
    pub name: String,
}

/// 把用户输入的渠道 id 或显示名解析成源 id。
/// 未知渠道会报错，并提示运行 `pulse-intel sources`。
pub fn resolve_channel_ids(catalog: &[ChannelRef], specs: &[String]) -> Result<Vec<String>> {
    let reqs = split_csv_args(specs);
    if reqs.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    let mut unknown = Vec::new();
    let mut ambiguous = Vec::new();
    for req in reqs {
        match match_channel(catalog, &req) {
            Match::One(id) => {
                if !ids.iter().any(|x| x == &id) {
                    ids.push(id);
                }
            }
            Match::Many(cands) => ambiguous.push((req, cands)),
            Match::None => unknown.push(req),
        }
    }
    if !unknown.is_empty() || !ambiguous.is_empty() {
        let mut msg = String::new();
        if !unknown.is_empty() {
            msg.push_str(&format!("未知渠道: {}。", unknown.join("、")));
        }
        for (req, cands) in &ambiguous {
            if !msg.is_empty() {
                msg.push(' ');
            }
            msg.push_str(&format!(
                "渠道「{req}」不明确，可能是: {}。请使用完整 id。",
                cands.join(", ")
            ));
        }
        msg.push_str(" 运行 `pulse-intel sources` 查看可用渠道 id 与名称。");
        return Err(Error::Msg(msg));
    }
    Ok(ids)
}

pub fn catalog_from_sources(sources: &[Box<dyn Source>]) -> Vec<ChannelRef> {
    sources
        .iter()
        .map(|s| ChannelRef { id: s.meta().id.clone(), name: s.meta().name.clone() })
        .collect()
}

pub fn catalog_from_config(cfg: &Config) -> Result<Vec<ChannelRef>> {
    Ok(catalog_from_sources(&assemble(cfg)?))
}

enum Match {
    One(String),
    Many(Vec<String>),
    None,
}

fn match_channel(catalog: &[ChannelRef], req: &str) -> Match {
    let q = req.trim();
    if q.is_empty() {
        return Match::None;
    }
    let ql = norm(q);
    // 精确 id
    if let Some(c) = catalog.iter().find(|c| c.id == q) {
        return Match::One(c.id.clone());
    }
    // 精确显示名
    if let Some(c) = catalog.iter().find(|c| c.name == q) {
        return Match::One(c.id.clone());
    }
    let ci_id: Vec<&ChannelRef> = catalog.iter().filter(|c| norm(&c.id) == ql).collect();
    if ci_id.len() == 1 {
        return Match::One(ci_id[0].id.clone());
    }
    let ci_name: Vec<&ChannelRef> = catalog.iter().filter(|c| norm(&c.name) == ql).collect();
    if ci_name.len() == 1 {
        return Match::One(ci_name[0].id.clone());
    }
    // 唯一前缀 / 唯一包含（仅当只有一个候选时采用）
    let mut loose: Vec<&ChannelRef> = catalog
        .iter()
        .filter(|c| norm(&c.id) == ql || norm(&c.name) == ql || norm(&c.id).starts_with(&ql) || norm(&c.name).contains(&ql))
        .collect();
    // 去重
    loose.sort_by(|a, b| a.id.cmp(&b.id));
    loose.dedup_by(|a, b| a.id == b.id);
    match loose.len() {
        0 => Match::None,
        1 => Match::One(loose[0].id.clone()),
        _ => {
            // 如果同时有不精确的多命中，一律视为不明确
            Match::Many(loose.into_iter().map(|c| format!("{}（{}）", c.id, c.name)).collect())
        }
    }
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn build_filter(
    query: Option<&str>,
    tags: &[String],
    sources: Vec<String>,
    lang: Option<&str>,
    since: Option<&str>,
    until: Option<&str>,
    hours: Option<u64>,
    limit: Option<usize>,
    tz: Tz,
) -> Result<(ItemFilter, String)> {
    let (since_ts, until_ts, label) = parse_window_args(since, until, hours, tz)?;
    let q = query.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.to_string());
    Ok((
        ItemFilter {
            query: q,
            tags: parse_tag_list(tags),
            sources,
            lang: lang.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.to_string()),
            since: since_ts,
            until: until_ts,
            limit,
            ..Default::default()
        },
        label,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> Vec<ChannelRef> {
        vec![
            ChannelRef { id: "oilprice".into(), name: "OilPrice".into() },
            ChannelRef { id: "bbc_business".into(), name: "BBC 商业".into() },
            ChannelRef { id: "bbc_world".into(), name: "BBC 国际".into() },
            ChannelRef { id: "fed_all".into(), name: "美联储 全部新闻稿".into() },
        ]
    }

    #[test]
    fn resolves_id_and_display_name() {
        let c = cat();
        assert_eq!(resolve_channel_ids(&c, &["oilprice".into()]).unwrap(), vec!["oilprice"]);
        assert_eq!(resolve_channel_ids(&c, &["BBC 商业".into()]).unwrap(), vec!["bbc_business"]);
        assert_eq!(resolve_channel_ids(&c, &["OilPrice".into()]).unwrap(), vec!["oilprice"]);
        assert_eq!(
            resolve_channel_ids(&c, &["bbc_business,oilprice".into()]).unwrap(),
            vec!["bbc_business", "oilprice"]
        );
    }

    #[test]
    fn unknown_and_ambiguous_channels_error() {
        let c = cat();
        let err = resolve_channel_ids(&c, &["no-such".into()]).unwrap_err().to_string();
        assert!(err.contains("未知渠道"), "{err}");
        assert!(err.contains("pulse-intel sources"), "{err}");
        let err = resolve_channel_ids(&c, &["BBC".into()]).unwrap_err().to_string();
        assert!(err.contains("不明确"), "{err}");
        assert!(err.contains("bbc_business"), "{err}");
    }
}
