use pulse_intel::classify::classify;
use pulse_intel::model::{Category, SourceMeta};
use pulse_intel::sources::rss::{parse_feed, parse_feed_with_tz};

fn meta() -> SourceMeta {
    SourceMeta::builtin(
        "sample",
        "样例源",
        Category::EnergyMetals,
        "en",
        "https://example.com/rss.xml",
        "",
        true,
    )
}

#[test]
fn parses_rss_strips_html_and_tags_assets() {
    let bytes = std::fs::read("tests/fixtures/sample.xml").unwrap();
    let items = parse_feed(&bytes, &meta()).unwrap();
    assert_eq!(items.len(), 2, "empty title should be dropped");
    assert_eq!(items[0].title, "WTI crude oil jumps after inventory draw");
    assert!(items[0].url.starts_with("https://example.com/oil-1"));
    assert!(!items[0].url.contains("utm_source"));
    assert!(items[0].summary.as_ref().unwrap().contains("West Texas Intermediate"));
    assert!(items[0].tags.contains(&"oil".to_string()));
    assert!(items[1].title.contains("金价"));
    assert!(items[1].tags.contains(&"gold".to_string()));
    assert!(items[1].tags.contains(&"yields".to_string()));
    assert_eq!(items[1].language, "zh");
    // GMT 明确偏移：入库为 UTC 10:00
    assert_eq!(items[0].published_at.unwrap().format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 10:00");
}

#[test]
fn naive_pubdate_uses_shanghai_not_utc() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>NBS-like</title>
  <item>
    <title>统计数据发布</title>
    <link>https://example.com/nbs-1</link>
    <pubDate>2026-12-01 10:00:00</pubDate>
    <description>无时区的中文源时间。</description>
  </item>
</channel></rss>
"#;
    let mut meta = SourceMeta::builtin(
        "nbs_like",
        "模拟统计局",
        Category::Official,
        "zh",
        "https://example.com/rss.xml",
        "",
        true,
    );
    let items = parse_feed(xml.as_bytes(), &meta).unwrap();
    assert_eq!(items.len(), 1);
    // 上海 10:00 = UTC 02:00
    assert_eq!(items[0].published_at.unwrap().format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 02:00");

    meta.language = "en".into();
    meta.timezone = Some("Asia/Shanghai".into());
    let items = parse_feed_with_tz(xml.as_bytes(), &meta, chrono_tz::Asia::Shanghai).unwrap();
    assert_eq!(items[0].published_at.unwrap().format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 02:00");
}

#[test]
fn classify_covers_user_assets() {
    assert!(classify("费城半导体指数大跌，纳斯达克期货回落", None).contains(&"semiconductor".into()));
    assert!(classify("LITE 光模块需求", None).contains(&"optical".into()));
}
