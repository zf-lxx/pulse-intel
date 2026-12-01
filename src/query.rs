use std::collections::BTreeMap;

use chrono_tz::Tz;

use crate::classify::{known_topics, topic_to_tag};
use std::path::Path;

use crate::archive::{lookup_scoped, search_scoped, QueryScope};
use crate::error::{Error, Result};
use crate::model::StoredItem;
use crate::output::{
    export_item, export_items, format_item_block, format_item_detail, print_items, print_json, Format,
};
use crate::store::{ItemFilter, Store};
use crate::timeutil::TZ_LABEL;
use crate::util::truncate;

const TOPIC_ORDER: &[&str] = &["oil", "gold", "semiconductor", "optical", "tech", "yields", "macro"];

pub fn topic_label(tag: &str) -> &'static str {
    match tag {
        "oil" => "原油",
        "gold" => "黄金",
        "tech" => "科技股",
        "semiconductor" => "半导体",
        "optical" => "光通信",
        "yields" => "国债收益率",
        "macro" => "宏观政策",
        "other" => "其他",
        _ => "综合",
    }
}

pub fn resolve_topic(topic: &str) -> Result<Option<&'static str>> {
    match topic_to_tag(topic) {
        Some(t) => Ok(Some(t)),
        None if matches!(
            topic.trim().to_ascii_lowercase().as_str(),
            "all" | "any" | "*" | "全部" | ""
        ) =>
        {
            Ok(None)
        }
        None => Err(Error::Msg(format!(
            "未知话题 `{topic}`。可选: {}",
            known_topics().join(", ")
        ))),
    }
}

pub fn search_items(store: &Store, filter: &ItemFilter) -> Result<Vec<StoredItem>> {
    store.search(filter)
}

pub fn print_search(
    store: Option<&Store>,
    archive_dir: &Path,
    filter: &ItemFilter,
    scope: QueryScope,
    fmt: Format,
    tz: Tz,
) -> Result<()> {
    let out = search_scoped(store, archive_dir, filter, scope, None)?;
    let heading = format!(
        "检索到 {} 条（时区: {}）    {}",
        out.items.len(),
        TZ_LABEL,
        out.range_sentence()
    );
    print_items(&out.items, fmt, tz, Some(&heading))
}

pub fn happened(
    store: Option<&Store>,
    archive_dir: &Path,
    topic: &str,
    filter: &ItemFilter,
    scope: QueryScope,
    fmt: Format,
    tz: Tz,
    hours_label: &str,
) -> Result<()> {
    let tag = resolve_topic(topic)?;
    let mut filter = filter.clone();
    if filter.tag.is_none() && filter.tags.is_empty() {
        if let Some(t) = tag {
            filter.tags.push(t.to_string());
        }
    }
    let out = search_scoped(store, archive_dir, &filter, scope, None)?;
    let range = out.range_sentence();
    let items = out.items;
    let topic_zh = match tag {
        Some(t) => topic_label(t),
        None => "综合",
    };
    let heading = format!(
        "【刚刚发生了什么】话题: {topic_zh}    窗口: {hours_label}    时区: {TZ_LABEL}    命中: {} 条    {range}",
        items.len()
    );

    match fmt {
        Format::Json => {
            let groups = if tag.is_none() {
                Some(group_by_topic(&items))
            } else {
                None
            };
            print_json(&serde_json::json!({
                "title": "刚刚发生了什么",
                "topic": topic_zh,
                "window": hours_label,
                "timezone": TZ_LABEL,
                "range": range,
                "count": items.len(),
                "items": export_items(&items),
                "groups": groups.map(|g| {
                    g.into_iter()
                        .map(|(k, v)| (k, v.into_iter().cloned().map(|it| export_item(&it)).collect::<Vec<_>>()))
                        .collect::<std::collections::BTreeMap<_, _>>()
                }),
            }))
        }
        Format::Md | Format::Csv => print_items(&items, fmt, tz, Some(&heading)),
        Format::Human => {
            println!("{heading}");
            if items.is_empty() {
                println!();
                println!("这个窗口里还没有匹配条目。可扩大时间窗口，或先运行 `pulse-intel ingest`。");
                return Ok(());
            }
            println!();
            if tag.is_some() {
                crate::output::print_items_human(&items, tz);
            } else {
                print_grouped(&items, tz);
            }
            Ok(())
        }
    }
}

fn group_by_topic(items: &[StoredItem]) -> BTreeMap<String, Vec<&StoredItem>> {
    let mut groups: BTreeMap<String, Vec<&StoredItem>> = BTreeMap::new();
    let mut used = vec![false; items.len()];
    for key in TOPIC_ORDER {
        for (i, it) in items.iter().enumerate() {
            if !used[i] && it.tags.iter().any(|t| t == key) {
                groups.entry((*key).to_string()).or_default().push(it);
                used[i] = true;
            }
        }
    }
    for (i, it) in items.iter().enumerate() {
        if !used[i] {
            groups.entry("other".into()).or_default().push(it);
        }
    }
    groups
}

fn print_grouped(items: &[StoredItem], tz: Tz) {
    let groups = group_by_topic(items);
    let mut idx = 1;
    for key in TOPIC_ORDER.iter().copied().chain(std::iter::once("other")) {
        let Some(list) = groups.get(key) else { continue };
        if list.is_empty() {
            continue;
        }
        println!("── {} ({}) ──", topic_label(key), list.len());
        for it in list {
            print!("{}", format_item_block(idx, it, tz));
            idx += 1;
        }
    }
}

pub fn show_item(
    store: Option<&Store>,
    archive_dir: &Path,
    key: &str,
    fmt: Format,
    tz: Tz,
) -> Result<()> {
    let item = lookup_scoped(store, archive_dir, key)?
        .ok_or_else(|| Error::Msg(format!("找不到条目: {key}")))?;
    match fmt {
        Format::Json => print_json(&export_item(&item)),
        Format::Md => {
            println!("# {}\n", item.title);
            println!("{}", format_item_detail(&item, tz));
            Ok(())
        }
        _ => {
            print!("{}", format_item_detail(&item, tz));
            Ok(())
        }
    }
}

pub fn lookup(store: &Store, key: &str) -> Result<Option<StoredItem>> {
    let k = key.trim();
    if looks_url(k) {
        return store.get_by_url(k);
    }
    if let Ok(id) = k.parse::<i64>() {
        if let Some(it) = store.get_by_id(id)? {
            return Ok(Some(it));
        }
    }
    store.get_by_url(k)
}

fn looks_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

pub fn one_line_summary(it: &StoredItem) -> String {
    it.summary
        .as_deref()
        .map(|s| truncate(s, 160))
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
}
