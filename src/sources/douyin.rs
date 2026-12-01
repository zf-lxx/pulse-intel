//! 抖音热榜：公开落地页 so-landing.douyin.com 上的匿名 JSON，无需登录或 cookie。

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use serde::Deserialize;

use crate::classify::classify;
use crate::error::{Error, Result};
use crate::http::FetchContext;
use crate::model::{Category, RawItem, SourceMeta};
use crate::timeutil::parse_source_datetime;
use crate::util::{content_hash, normalize_url, truncate};

use super::Source;

const API: &str = "https://so-landing.douyin.com/aweme/v1/hot/search/list/";
const REFERER: &str = "https://so-landing.douyin.com/landings/hotlist";
const AID: &str = "581610";
const VERSION: &str = "32.3.0";

#[derive(Clone, Copy)]
pub struct Board {
    pub id: &'static str,
    pub name: &'static str,
    pub board_type: i32,
    pub board_sub_type: &'static str,
    pub enabled: bool,
}

pub const BOARDS: &[Board] = &[
    Board { id: "douyin_hot", name: "抖音热点榜", board_type: 0, board_sub_type: "", enabled: true },
    Board { id: "douyin_seeding", name: "抖音种草榜", board_type: 2, board_sub_type: "seeding", enabled: true },
    Board { id: "douyin_ent", name: "抖音娱乐榜", board_type: 2, board_sub_type: "2", enabled: true },
    Board { id: "douyin_society", name: "抖音社会榜", board_type: 2, board_sub_type: "4", enabled: true },
    Board { id: "douyin_challenge", name: "抖音挑战榜", board_type: 2, board_sub_type: "hotspot_challenge", enabled: true },
];

pub struct DouyinHotSource {
    meta: SourceMeta,
    board: Board,
}

impl DouyinHotSource {
    pub fn new(board: Board) -> Self {
        let mut meta = SourceMeta::builtin(
            board.id,
            board.name,
            Category::Chinese,
            "zh",
            API,
            "公开落地页热榜 JSON，无官方 SLA，接口可能变更。不使用 open.douyin.com，不要带 douyin_web_id 或 cookie。",
            board.enabled,
        );
        meta.timezone = Some("Asia/Shanghai".into());
        Self { meta, board }
    }

    pub fn all() -> Vec<Self> {
        BOARDS.iter().copied().map(Self::new).collect()
    }

    fn endpoint(&self) -> String {
        let mut u = format!(
            "{API}?detail_list=1&board_type={}&aid={AID}&version_code={VERSION}",
            self.board.board_type
        );
        if !self.board.board_sub_type.is_empty() {
            u.push_str("&board_sub_type=");
            u.push_str(self.board.board_sub_type);
        }
        u
    }
}

#[derive(Debug, Deserialize)]
struct HotResp {
    #[serde(default)]
    status_code: i64,
    #[serde(default)]
    data: Option<HotData>,
}

#[derive(Debug, Deserialize, Default)]
struct HotData {
    #[serde(default)]
    word_list: Vec<HotWord>,
    #[serde(default)]
    active_time: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct HotWord {
    #[serde(default)]
    word: Option<String>,
    #[serde(default)]
    hot_value: Option<i64>,
    #[serde(default)]
    position: Option<i64>,
    #[serde(default)]
    group_id: Option<serde_json::Value>,
    #[serde(default)]
    sentence_id: Option<serde_json::Value>,
    #[serde(default)]
    event_time: Option<i64>,
}

fn value_id(v: &Option<serde_json::Value>) -> Option<String> {
    match v {
        Some(serde_json::Value::String(s)) if !s.is_empty() && s != "0" => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => {
            let s = n.to_string();
            if s == "0" { None } else { Some(s) }
        }
        _ => None,
    }
}

pub fn item_url(group_id: Option<&str>, sentence_id: Option<&str>, word: &str) -> String {
    if let Some(g) = group_id {
        return format!("https://www.iesdouyin.com/share/video/{g}");
    }
    if let Some(s) = sentence_id {
        return format!("https://www.iesdouyin.com/share/search/{}", urlencoding(s));
    }
    format!(
        "https://so-landing.douyin.com/landings/hotlist?q={}",
        urlencoding(word)
    )
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 解析公开热榜 JSON。`event_time` 按 Unix 秒（UTC）入库，展示为北京时间；
/// `active_time` 为无时区北京时间，用作缺省发布时间。
pub fn parse_hot_list(bytes: &[u8], meta: &SourceMeta) -> Result<Vec<RawItem>> {
    let resp: HotResp = serde_json::from_slice(bytes).map_err(|e| Error::Parse(format!("抖音热榜: {e}")))?;
    if resp.status_code != 0 && resp.data.is_none() {
        return Err(Error::Parse(format!("抖音热榜 status_code={}", resp.status_code)));
    }
    let data = resp.data.unwrap_or_default();
    let fallback = data
        .active_time
        .as_deref()
        .and_then(|s| parse_source_datetime(s, chrono_tz::Asia::Shanghai))
        .map(|(t, _)| t);
    let mut items = Vec::new();
    for w in data.word_list {
        let title = w.word.unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let pos = w.position.unwrap_or(0);
        let hot = w.hot_value.unwrap_or(0);
        let summary = Some(truncate(&format!("第{pos}名 · 热度 {hot}"), 200));
        let gid = value_id(&w.group_id);
        let sid = value_id(&w.sentence_id);
        let url = normalize_url(&item_url(gid.as_deref(), sid.as_deref(), &title));
        let published = w
            .event_time
            .and_then(|ts| Utc.timestamp_opt(ts, 0).single())
            .or(fallback);
        let tags = classify(&title, summary.as_deref());
        let hash = content_hash(&title, &url);
        items.push(RawItem {
            source_id: meta.id.clone(),
            source_name: meta.name.clone(),
            title,
            url,
            published_at: published,
            summary,
            language: "zh".into(),
            tags,
            content_hash: hash,
        });
    }
    Ok(items)
}

#[async_trait]
impl Source for DouyinHotSource {
    fn meta(&self) -> &SourceMeta {
        &self.meta
    }

    async fn fetch(&self, ctx: &FetchContext) -> Result<Vec<RawItem>> {
        // 每轮 ingest 每源最多请求 1 次（本函数只调用一次）；失败由 FetchContext 有限重试。
        let url = self.endpoint();
        let headers = vec![
            ("Referer".into(), REFERER.into()),
            ("Accept".into(), "application/json, text/plain, */*".into()),
        ];
        let bytes = ctx.get_bytes_ex(&url, &headers, None).await?;
        parse_hot_list(&bytes, &self.meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture_without_network() {
        let bytes = std::fs::read("tests/fixtures/douyin_hot.json").unwrap();
        let src = DouyinHotSource::new(BOARDS[0]);
        let items = parse_hot_list(&bytes, &src.meta).unwrap();
        assert!(items.len() >= 2);
        assert_eq!(items[0].title, "油价上涨");
        assert!(items[0].summary.as_ref().unwrap().contains("第1名"));
        assert!(items[0].summary.as_ref().unwrap().contains("热度"));
        assert!(items[0].url.starts_with("https://www.iesdouyin.com/share/"));
        assert!(!items[0].url.contains("douyin_web_id"));
        assert!(!items[0].url.contains("cookie"));
        // event_time 1764600690 = 2026-12-01 16:11:30 UTC = 2026-12-02 00:11:30 上海
        let ts = items[0].published_at.unwrap();
        assert_eq!(ts.format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 16:11");
        assert_eq!(items[0].language, "zh");
        assert_eq!(items[0].source_id, "douyin_hot");
    }

    #[test]
    fn unique_board_ids() {
        let mut s = std::collections::HashSet::new();
        for b in BOARDS {
            assert!(s.insert(b.id), "{}", b.id);
        }
    }
}
