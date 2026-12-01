use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc, Weekday};
use chrono_tz::Tz;

use crate::error::{Error, Result};
use crate::model::{Category, SourceMeta};

pub const DEFAULT_TZ: &str = "Asia/Shanghai";
pub const TZ_LABEL: &str = "亚洲/上海 (UTC+8)";

pub fn tz_from_name(name: &str) -> Tz {
    name.parse::<Tz>().unwrap_or(chrono_tz::Asia::Shanghai)
}

pub fn format_local(ts: DateTime<Utc>, tz: Tz) -> String {
    let local = ts.with_timezone(&tz);
    format!("{} {}", local.format("%Y-%m-%d %H:%M"), TZ_LABEL)
}

pub fn format_local_short(ts: DateTime<Utc>, tz: Tz) -> String {
    ts.with_timezone(&tz).format("%Y-%m-%d %H:%M").to_string()
}

pub fn parse_rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// feed-rs 2.x 使用 time::OffsetDateTime
pub fn from_offset_dt(t: time::OffsetDateTime) -> DateTime<Utc> {
    let nanos = t.unix_timestamp_nanos();
    let secs = (nanos / 1_000_000_000) as i64;
    let nsec = (nanos % 1_000_000_000) as u32;
    Utc.timestamp_opt(secs, nsec).single().unwrap_or_else(Utc::now)
}

pub fn now_utc() -> DateTime<Utc> {
    Utc::now()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundKind {
    Since,
    Until,
}

/// 解析 --since / --until。时间按给定时区（默认东八区北京时间）解释，精度到分钟。
/// 支持：15m / 2h / 24h、today / 昨天、YYYY-MM-DD、
/// `2026-12-01 14:00`、`2026-12-01 14:00:30`、当天时刻 `14:00`、RFC3339。
///
/// 仅有日期时：since=当天 00:00，until=次日 00:00（不含）。
/// 仅有时分时：since=当天该时刻；until=当天该时刻的下一分钟（含 16:30 这一分钟）。
/// 相对时间表示「距现在之前」。
pub fn parse_time_bound(spec: &str, tz: Tz, kind: BoundKind) -> Result<DateTime<Utc>> {
    let s = spec.trim();
    if s.is_empty() {
        return Err(Error::Msg("时间参数不能为空".into()));
    }
    let lower = s.to_ascii_lowercase();
    if lower == "now" {
        return Ok(Utc::now());
    }
    if let Some(dur) = parse_duration(&lower) {
        return Ok(Utc::now() - dur);
    }
    if lower == "today" || s == "今天" {
        return calendar_day(tz, 0, kind);
    }
    if lower == "yesterday" || s == "昨天" {
        return calendar_day(tz, 1, kind);
    }
    if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return match kind {
            BoundKind::Since => local_midnight(tz, date),
            BoundKind::Until => {
                let next = date
                    .succ_opt()
                    .ok_or_else(|| Error::Msg(format!("无效日期: {s}")))?;
                local_midnight(tz, next)
            }
        };
    }
    if let Some(ts) = parse_rfc3339(s) {
        return Ok(adjust_until_exclusive(ts, kind, false));
    }
    if let Some(naive) = parse_local_datetime(s) {
        let ts = local_to_utc(tz, naive, s)?;
        let seconds_given = clock_has_seconds(s);
        return Ok(adjust_until_exclusive(ts, kind, !seconds_given && kind == BoundKind::Until));
    }
    if let Some((h, min, sec, has_sec)) = parse_clock(s) {
        let ts = today_at(tz, h, min, sec)?;
        return Ok(adjust_until_exclusive(ts, kind, !has_sec && kind == BoundKind::Until));
    }
    Err(Error::Msg(format!(
        "无法解析时间 `{s}`。示例: 15m、2h、24h、today、昨天、2026-12-01、2026-12-01 14:00、14:00"
    )))
}

/// 从 --since / --until / --hours 合成查询窗口。
/// 同时给出 since/until 时以它们为准，忽略 hours。
/// `--since 14:00-16:30` 视为今天该时间段。
pub fn parse_window_args(
    since: Option<&str>,
    until: Option<&str>,
    hours: Option<u64>,
    tz: Tz,
) -> Result<(Option<DateTime<Utc>>, Option<DateTime<Utc>>, String)> {
    let mut since_s = since.map(str::trim).filter(|s| !s.is_empty());
    let mut until_s = until.map(str::trim).filter(|s| !s.is_empty());
    if let Some(raw) = since_s {
        if until_s.is_none() {
            if let Some((a, b)) = split_clock_range(raw) {
                since_s = Some(a);
                until_s = Some(b);
            }
        }
    }
    let since_ts = match since_s {
        Some(s) => Some(parse_time_bound(s, tz, BoundKind::Since)?),
        None => None,
    };
    let until_ts = match until_s {
        Some(s) => Some(parse_time_bound(s, tz, BoundKind::Until)?),
        None => None,
    };
    let (since_ts, until_ts) = if since_ts.is_none() && until_ts.is_none() {
        if let Some(h) = hours {
            (Some(Utc::now() - Duration::hours(h as i64)), None)
        } else {
            (None, None)
        }
    } else {
        (since_ts, until_ts)
    };
    if let (Some(a), Some(b)) = (since_ts, until_ts) {
        if a >= b {
            return Err(Error::Msg(format!(
                "时间窗口无效：开始 {} 不早于结束 {}",
                format_beijing_short(a),
                format_beijing_short(b)
            )));
        }
    }
    let label = window_label(since_ts, until_ts, hours, since_s, until_s, tz);
    Ok((since_ts, until_ts, label))
}

fn window_label(
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    hours: Option<u64>,
    since_raw: Option<&str>,
    until_raw: Option<&str>,
    _tz: Tz,
) -> String {
    let _ = (since_raw, until_raw);
    match (since, until) {
        (Some(a), Some(b)) => format!(
            "{} ~ {} {}",
            format_local_short(a, chrono_tz::Asia::Shanghai),
            format_local_short(b, chrono_tz::Asia::Shanghai),
            TZ_LABEL
        ),
        (Some(a), None) => format!("自 {} 起  {}", format_local_short(a, chrono_tz::Asia::Shanghai), TZ_LABEL),
        (None, Some(b)) => format!("截至 {}  {}", format_local_short(b, chrono_tz::Asia::Shanghai), TZ_LABEL),
        (None, None) => match hours {
            Some(h) => format!("近 {h} 小时"),
            None => "不限时间".into(),
        },
    }
}

fn adjust_until_exclusive(ts: DateTime<Utc>, kind: BoundKind, end_of_minute: bool) -> DateTime<Utc> {
    if kind == BoundKind::Until && end_of_minute {
        ts + Duration::minutes(1)
    } else {
        ts
    }
}

fn parse_local_datetime(s: &str) -> Option<chrono::NaiveDateTime> {
    let patterns = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"];
    for p in patterns {
        if let Ok(t) = chrono::NaiveDateTime::parse_from_str(s, p) {
            return Some(t);
        }
    }
    None
}

fn parse_clock(s: &str) -> Option<(u32, u32, u32, bool)> {
    let s = s.trim();
    // 14:00 or 14:00:30 or 9:00
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    if parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let h: u32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let (sec, has_sec) = if parts.len() == 3 {
        let s: u32 = parts[2].parse().ok()?;
        (s, true)
    } else {
        (0, false)
    };
    if h > 23 || m > 59 || sec > 59 {
        return None;
    }
    Some((h, m, sec, has_sec))
}

fn clock_has_seconds(s: &str) -> bool {
    // 统计时间部分的冒号：日期时间 "2026-12-01 14:00:30" 有两个冒号
    let t = if let Some((_, rest)) = s.split_once(' ') { rest } else { s };
    let t = if let Some((_, rest)) = t.split_once('T') { rest } else { t };
    t.chars().filter(|c| *c == ':').count() >= 2
}

fn today_at(tz: Tz, h: u32, min: u32, sec: u32) -> Result<DateTime<Utc>> {
    let date = Utc::now().with_timezone(&tz).date_naive();
    let naive = date
        .and_hms_opt(h, min, sec)
        .ok_or_else(|| Error::Msg(format!("无效时刻 {h:02}:{min:02}:{sec:02}")))?;
    local_to_utc(tz, naive, &format!("{h:02}:{min:02}:{sec:02}"))
}

fn local_to_utc(tz: Tz, naive: chrono::NaiveDateTime, label: &str) -> Result<DateTime<Utc>> {
    tz.from_local_datetime(&naive)
        .single()
        .or_else(|| tz.from_local_datetime(&naive).earliest())
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| Error::Msg(format!("无法按时区解释时间: {label}")))
}

/// 拆分 `14:00-16:30` / `14:00~16:30`（表示今天这段）。
pub fn split_clock_range(s: &str) -> Option<(&str, &str)> {
    let s = s.trim();
    // 避免把 RFC3339 或负数偏移里的 - 误判；只接受纯时刻-时刻
    let mid = s.find('-').or_else(|| s.find('~'))?;
    let a = s[..mid].trim();
    let b = s[mid + 1..].trim();
    if parse_clock(a).is_some() && parse_clock(b).is_some() {
        Some((a, b))
    } else {
        None
    }
}

pub fn parse_duration_spec(spec: &str) -> Result<Duration> {
    parse_duration(&spec.trim().to_ascii_lowercase())
        .ok_or_else(|| Error::Msg(format!("无法解析时长 `{spec}`。示例: 15m、10m、1h、24h")))
}

fn parse_duration(s: &str) -> Option<Duration> {
    if s.is_empty() {
        return None;
    }
    let (num, unit) = split_num_unit(s)?;
    match unit {
        "m" | "min" | "mins" | "minute" | "minutes" => Some(Duration::minutes(num)),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(Duration::hours(num)),
        "d" | "day" | "days" => Some(Duration::days(num)),
        "w" | "wk" | "week" | "weeks" => Some(Duration::weeks(num)),
        _ => None,
    }
}

fn split_num_unit(s: &str) -> Option<(i64, &str)> {
    let i = s.find(|c: char| !c.is_ascii_digit())?;
    if i == 0 {
        return None;
    }
    let n: i64 = s[..i].parse().ok()?;
    if n <= 0 {
        return None;
    }
    Some((n, &s[i..]))
}

fn calendar_day(tz: Tz, days_ago: i64, kind: BoundKind) -> Result<DateTime<Utc>> {
    let today = Utc::now().with_timezone(&tz).date_naive();
    let date = today
        .checked_sub_signed(Duration::days(days_ago))
        .ok_or_else(|| Error::Msg("日期溢出".into()))?;
    match kind {
        BoundKind::Since => local_midnight(tz, date),
        BoundKind::Until => {
            if days_ago == 0 {
                Ok(Utc::now())
            } else {
                let next = date
                    .succ_opt()
                    .ok_or_else(|| Error::Msg("日期溢出".into()))?;
                local_midnight(tz, next)
            }
        }
    }
}

pub(crate) fn local_midnight(tz: Tz, date: NaiveDate) -> Result<DateTime<Utc>> {
    let naive = date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| Error::Msg("无效的日期时间".into()))?;
    tz.from_local_datetime(&naive)
        .single()
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| Error::Msg(format!("无法把 {date} 转到时区 {tz}")))
}


pub fn resolve_assumed_tz(meta: &SourceMeta, default_tz: Tz) -> Tz {
    if let Some(s) = meta.timezone.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return tz_from_name(s);
    }
    let lang = meta.language.to_ascii_lowercase();
    if lang.starts_with("zh") || meta.category == Category::Chinese {
        return chrono_tz::Asia::Shanghai;
    }
    default_tz
}


/// 条目用于窗口/排序的时间：优先发布时间，否则采集时间。
pub fn event_time(published: Option<DateTime<Utc>>, ingested: DateTime<Utc>) -> DateTime<Utc> {
    published.unwrap_or(ingested)
}

/// 稳定的 UTC 时间键，可按字典序比较（毫秒 + Z）。
pub fn sort_key(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// 按亚洲/上海日历计算热库保留窗口起点：今天 00:00 往前 `keep_days` 天（该时刻本身保留）。
pub fn keep_cutoff_shanghai(now: DateTime<Utc>, keep_days: u32) -> DateTime<Utc> {
    let tz = chrono_tz::Asia::Shanghai;
    let today = now.with_timezone(&tz).date_naive();
    let date = today
        .checked_sub_signed(Duration::days(keep_days as i64))
        .unwrap_or(today);
    local_midnight(tz, date).unwrap_or(now)
}

/// 北京时间下的 ISO 周年与周序号。
pub fn shanghai_iso_week(ts: DateTime<Utc>) -> (i32, u32) {
    let d = ts.with_timezone(&chrono_tz::Asia::Shanghai).date_naive();
    let w = d.iso_week();
    (w.year(), w.week())
}

pub fn iso_week_label(year: i32, week: u32) -> String {
    format!("{year}-W{week:02}")
}

pub fn parse_iso_week_label(s: &str) -> Result<(i32, u32)> {
    let s = s.trim();
    let (y, w) = s.split_once("-W").or_else(|| s.split_once("-w")).ok_or_else(|| {
        Error::Msg(format!("无效的 ISO 周标签 `{s}`，应为 YYYY-Www"))
    })?;
    let year: i32 = y.parse().map_err(|_| Error::Msg(format!("无效的 ISO 周标签 `{s}`")))?;
    let week: u32 = w.parse().map_err(|_| Error::Msg(format!("无效的 ISO 周标签 `{s}`")))?;
    if !(1..=53).contains(&week) {
        return Err(Error::Msg(format!("无效的 ISO 周序号: {week}")));
    }
    Ok((year, week))
}

/// 该 ISO 周在上海时区周一 00:00 的 UTC 起点。
pub fn iso_week_start_utc(year: i32, week: u32) -> Result<DateTime<Utc>> {
    let date = NaiveDate::from_isoywd_opt(year, week, Weekday::Mon)
        .ok_or_else(|| Error::Msg(format!("无效的 ISO 周 {year}-W{week:02}")))?;
    local_midnight(chrono_tz::Asia::Shanghai, date)
}

/// 下一周周一 00:00（不含）。
pub fn iso_week_end_utc(year: i32, week: u32) -> Result<DateTime<Utc>> {
    let start = iso_week_start_utc(year, week)?;
    // 加 7 天即下一 ISO 周周一
    let next = start.with_timezone(&chrono_tz::Asia::Shanghai) + Duration::days(7);
    Ok(next.with_timezone(&Utc))
}

/// 给人读的北京时间，例如 `2026-12-01 18:00:00 +08:00（亚洲/上海）`。
pub fn format_beijing(ts: DateTime<Utc>) -> String {
    let local = ts.with_timezone(&chrono_tz::Asia::Shanghai);
    format!("{} {}", local.format("%Y-%m-%d %H:%M:%S %:z"), "（亚洲/上海）")
}

pub fn format_beijing_short(ts: DateTime<Utc>) -> String {
    format_local(ts, chrono_tz::Asia::Shanghai)
}

/// 解析源里的发布时间。
/// 有明确偏移或 Z/GMT/UTC 时，按其偏移转到 UTC；
/// 完全无时区时，按 `assumed_tz` 解释（默认 Asia/Shanghai），绝不当成 UTC。
pub fn parse_source_datetime(raw: &str, assumed_tz: Tz) -> Option<(DateTime<Utc>, bool)> {
    let s = collapse_date(raw);
    if s.is_empty() {
        return None;
    }
    let (s, cst_rewritten) = rewrite_ambiguous_tz(&s, assumed_tz);
    if let Some(ts) = parse_with_offset(&s) {
        return Some((ts, true));
    }
    if let Some(naive) = parse_naive(&s) {
        let ts = assumed_tz
            .from_local_datetime(&naive)
            .single()
            .or_else(|| assumed_tz.from_local_datetime(&naive).earliest())?;
        return Some((ts.with_timezone(&Utc), cst_rewritten));
    }
    None
}

fn collapse_date(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim().to_string()
}

/// 中文源里的 CST 常表示中国标准时间，与 RFC 里的美国中央时区冲突。
fn rewrite_ambiguous_tz(s: &str, assumed_tz: Tz) -> (String, bool) {
    let upper = s.to_ascii_uppercase();
    let shanghai = assumed_tz.name() == "Asia/Shanghai";
    if shanghai && (upper.ends_with(" CST") || upper.ends_with(" CST")) {
        let base = s[..s.len() - 3].trim().to_string();
        return (format!("{base} +0800"), true);
    }
    (s.to_string(), false)
}

fn parse_with_offset(s: &str) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    if let Ok(t) = DateTime::parse_from_rfc2822(s) {
        return Some(t.with_timezone(&Utc));
    }
    // 2026-11-30T03:00:01Z / 2026-11-30 03:00:01+08:00 / +0800
    let patterns = [
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%.f%:z",
        "%Y-%m-%dT%H:%M:%S%:z",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%d %H:%M%z",
        "%Y/%m/%d %H:%M:%S%z",
    ];
    let variants = offset_variants(s);
    for cand in &variants {
        for p in patterns {
            if let Ok(t) = DateTime::parse_from_str(cand, p) {
                return Some(t.with_timezone(&Utc));
            }
        }
        if cand.ends_with('Z') || cand.ends_with('z') {
            let trimmed = &cand[..cand.len() - 1];
            if let Some(naive) = parse_naive(trimmed) {
                return Some(naive.and_utc());
            }
        }
    }
    None
}

fn offset_variants(s: &str) -> Vec<String> {
    let mut v = vec![s.to_string(), s.replace("UTC", "+0000").replace("GMT", "+0000").replace("UT", "+0000")];
    // "+08:00" already, also allow space before offset
    v.push(s.replace(" +", "+").replace(" -", "-"));
    v
}

fn parse_naive(s: &str) -> Option<chrono::NaiveDateTime> {
    let s = s.trim().trim_end_matches('Z').trim_end_matches('z');
    let patterns = [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%a, %d %b %Y %H:%M:%S",
        "%d %b %Y %H:%M:%S",
        "%Y-%m-%d",
    ];
    for p in patterns {
        if let Ok(t) = chrono::NaiveDateTime::parse_from_str(s, p) {
            return Some(t);
        }
        if p == "%Y-%m-%d" {
            if let Ok(d) = NaiveDate::parse_from_str(s, p) {
                return d.and_hms_opt(0, 0, 0);
            }
        }
    }
    None
}


#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn duration_specs() {
        assert_eq!(parse_duration("6h"), Some(Duration::hours(6)));
        assert_eq!(parse_duration("24h"), Some(Duration::hours(24)));
        assert_eq!(parse_duration("7d"), Some(Duration::days(7)));
        assert_eq!(parse_duration("1w"), Some(Duration::weeks(1)));
        assert_eq!(parse_duration("15m"), Some(Duration::minutes(15)));
        assert!(parse_duration("today").is_none());
    }

    #[test]
    fn today_since_is_midnight_shanghai() {
        let tz = chrono_tz::Asia::Shanghai;
        let t = parse_time_bound("today", tz, BoundKind::Since).unwrap();
        let local = t.with_timezone(&tz);
        assert_eq!(local.time(), chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap());
        assert_eq!(local.date_naive(), Utc::now().with_timezone(&tz).date_naive());
    }

    #[test]
    fn ymd_until_is_next_midnight() {
        let tz = chrono_tz::Asia::Shanghai;
        let t = parse_time_bound("2026-12-01", tz, BoundKind::Until).unwrap();
        let local = t.with_timezone(&tz);
        assert_eq!(local.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-12-02 00:00:00");
    }

    #[test]
    fn naive_datetime_uses_shanghai_not_utc() {
        let tz = chrono_tz::Asia::Shanghai;
        let (t, had_offset) = parse_source_datetime("2026-12-01 10:00:00", tz).unwrap();
        assert!(!had_offset);
        // 上海 10:00 = UTC 02:00
        assert_eq!(t.format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 02:00");
        assert!(format_beijing(t).starts_with("2026-12-01 10:00:00 +08:00"));
    }

    #[test]
    fn explicit_offset_is_respected() {
        let tz = chrono_tz::Asia::Shanghai;
        let (t, had) = parse_source_datetime("2026-12-01T10:00:00Z", tz).unwrap();
        assert!(had);
        assert_eq!(t.format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 10:00");
        assert!(format_beijing(t).contains("18:00:00"));
        let (t2, had2) = parse_source_datetime("Tue, 01 Dec 2026 10:00:00 GMT", tz).unwrap();
        assert!(had2);
        assert_eq!(t2, t);
        let (t3, _) = parse_source_datetime("2026-12-01 10:00:00 +0800", tz).unwrap();
        assert_eq!(t3.format("%Y-%m-%d %H:%M").to_string(), "2026-12-01 02:00");
    }

    #[test]
    fn datetime_and_clock_are_shanghai() {
        let tz = chrono_tz::Asia::Shanghai;
        let t = parse_time_bound("2026-12-01 14:00", tz, BoundKind::Since).unwrap();
        assert_eq!(t, Utc.with_ymd_and_hms(2026, 12, 1, 6, 0, 0).unwrap());
        let t2 = parse_time_bound("2026-12-01 14:00:30", tz, BoundKind::Since).unwrap();
        assert_eq!(t2, Utc.with_ymd_and_hms(2026, 12, 1, 6, 0, 30).unwrap());
        // until 16:30 includes that minute → exclusive 16:31
        let u = parse_time_bound("2026-12-01 16:30", tz, BoundKind::Until).unwrap();
        assert_eq!(u, Utc.with_ymd_and_hms(2026, 12, 1, 8, 31, 0).unwrap());
    }

    #[test]
    fn today_clock_range_is_shanghai() {
        let tz = chrono_tz::Asia::Shanghai;
        let today = Utc::now().with_timezone(&tz).date_naive();
        let (since, until, label) = parse_window_args(Some("14:00-16:30"), None, None, tz).unwrap();
        let since = since.unwrap();
        let until = until.unwrap();
        let s_local = since.with_timezone(&tz);
        let u_local = until.with_timezone(&tz);
        assert_eq!(s_local.date_naive(), today);
        assert_eq!(s_local.time(), chrono::NaiveTime::from_hms_opt(14, 0, 0).unwrap());
        assert_eq!(u_local.date_naive(), today);
        assert_eq!(u_local.time(), chrono::NaiveTime::from_hms_opt(16, 31, 0).unwrap());
        assert!(label.contains("14:00"));
        assert!(label.contains("亚洲/上海"));

        let (s2, u2, _) = parse_window_args(Some("14:00"), Some("16:30"), Some(24), tz).unwrap();
        assert_eq!(s2, Some(since));
        assert_eq!(u2, Some(until));
    }

    #[test]
    fn shanghai_weeks_and_cutoff() {
        let tz = chrono_tz::Asia::Shanghai;
        let now = tz.with_ymd_and_hms(2026, 12, 2, 0, 7, 0).unwrap().with_timezone(&Utc);
        let (y, w) = shanghai_iso_week(now);
        assert_eq!((y, w), (2026, 49));
        let cut = keep_cutoff_shanghai(now, 7);
        assert_eq!(format_beijing(cut), format_beijing(
            tz.with_ymd_and_hms(2026, 11, 25, 0, 0, 0).unwrap().with_timezone(&Utc)
        ));
        // 2026-11-20 10:00 上海 = W47
        let fri = tz.with_ymd_and_hms(2026, 11, 20, 10, 0, 0).unwrap().with_timezone(&Utc);
        assert_eq!(shanghai_iso_week(fri), (2026, 47));
        assert_eq!(iso_week_label(2026, 47), "2026-W47");
        let start = iso_week_start_utc(2026, 47).unwrap();
        let end = iso_week_end_utc(2026, 47).unwrap();
        assert_eq!(start, tz.with_ymd_and_hms(2026, 11, 16, 0, 0, 0).unwrap().with_timezone(&Utc));
        assert_eq!(end, tz.with_ymd_and_hms(2026, 11, 23, 0, 0, 0).unwrap().with_timezone(&Utc));
        assert!(fri >= start && fri < end);
    }

}
