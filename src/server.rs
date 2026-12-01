//! 只读 HTTP JSON 查询服务：与 CLI 共用热库 + 归档过滤逻辑。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono_tz::Tz;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;

use crate::archive::{
    archive_item_count, list_archives, lookup_scoped, merged_lang_counts, merged_source_counts,
    merged_tag_counts, search_scoped, QueryScope, DEFAULT_SEARCH_WEEKS,
};
use crate::cliutil::{build_filter, catalog_from_config, resolve_channel_ids, split_csv_args};
use crate::config::Config;
use crate::error::Result;
use crate::output::{export_item, export_items};
use crate::query::{resolve_topic, topic_label};
use crate::sources::{assemble, is_enabled};
use crate::store::{ReadPool, Store};
use crate::timeutil::{format_local, tz_from_name, TZ_LABEL};

pub const DEFAULT_LIMIT: usize = 20;
pub const MAX_LIMIT: usize = 200;

#[derive(Clone)]
struct AppState {
    db_path: PathBuf,
    archive_dir: PathBuf,
    cfg: Config,
    token: Option<String>,
    tz: Tz,
    pool: Arc<ReadPool>,
    search_weeks: u32,
}

pub async fn run_server(cfg: Config, bind: String, token: Option<String>) -> Result<()> {
    if !is_loopback(&bind) && token.is_none() {
        eprintln!(
            "警告: 正在监听 {bind} 且未配置查询令牌。对外服务请使用 --token 或环境变量 PULSE_INTEL_TOKEN。"
        );
    }
    let search_weeks = if cfg.archive.search_weeks == 0 {
        DEFAULT_SEARCH_WEEKS
    } else {
        cfg.archive.search_weeks
    };
    let archive_dir = cfg.archive_dir();
    let pool = Arc::new(ReadPool::new(cfg.db_path.clone(), 4));
    let tz = tz_from_name(&cfg.timezone);
    let state = AppState {
        db_path: cfg.db_path.clone(),
        archive_dir,
        cfg,
        token,
        tz,
        pool,
        search_weeks,
    };
    let app = router(state);
    let listener = TcpListener::bind(&bind)
        .await
        .map_err(|e| crate::error::Error::Msg(format!("无法监听 {bind}: {e}")))?;
    let actual = listener.local_addr().ok();
    eprintln!(
        "pulse-intel 查询服务已启动  http://{}  时区: {TZ_LABEL}  （只读，Ctrl-C 结束）",
        actual.map(|a| a.to_string()).unwrap_or(bind)
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("查询服务已停止。");
        })
        .await
        .map_err(|e| crate::error::Error::Msg(format!("服务错误: {e}")))?;
    Ok(())
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/search", get(search_h))
        .route("/what", get(what_h))
        .route("/show", get(show_h))
        .route("/items/:id", get(item_h))
        .route("/sources", get(sources_h))
        .route("/tags", get(tags_h))
        .route("/stats", get(stats_h))
        .route("/archives", get(archives_h))
        .fallback(fallback)
        .with_state(state)
        .layer(axum::middleware::from_fn(cors_mw))
}

async fn cors_mw(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if req.method() == axum::http::Method::OPTIONS {
        let mut res = StatusCode::NO_CONTENT.into_response();
        add_cors(res.headers_mut());
        return res;
    }
    let mut res = next.run(req).await;
    add_cors(res.headers_mut());
    res
}

fn add_cors(h: &mut HeaderMap) {
    h.insert("Access-Control-Allow-Origin", HeaderValue::from_static("*"));
    h.insert("Access-Control-Allow-Methods", HeaderValue::from_static("GET, OPTIONS"));
    h.insert(
        "Access-Control-Allow-Headers",
        HeaderValue::from_static("Authorization, X-API-Token, Content-Type"),
    );
}

fn is_loopback(bind: &str) -> bool {
    let host = bind.rsplit_once(':').map(|(h, _)| h).unwrap_or(bind);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host == "127.0.0.1" || host == "localhost" || host == "::1" || host == "0:0:0:0:0:0:0:1"
}

fn authorized(headers: &HeaderMap, token: Option<&str>) -> bool {
    let Some(want) = token else {
        return true;
    };
    if let Some(v) = headers.get("Authorization").and_then(|v| v.to_str().ok()) {
        let v = v.trim();
        if let Some(t) = v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")) {
            if t.trim() == want {
                return true;
            }
        }
    }
    if let Some(v) = headers
        .get("X-API-Token")
        .or_else(|| headers.get("x-api-token"))
        .and_then(|v| v.to_str().ok())
    {
        if v.trim() == want {
            return true;
        }
    }
    false
}

fn require_auth(headers: &HeaderMap, state: &AppState) -> Option<Response> {
    if authorized(headers, state.token.as_deref()) {
        None
    } else {
        Some(err(StatusCode::UNAUTHORIZED, "未授权：需要 Authorization: Bearer <token> 或 X-API-Token"))
    }
}

fn err(status: StatusCode, msg: impl ToString) -> Response {
    let body = Json(json!({"error": msg.to_string()}));
    (status, body).into_response()
}

fn ok(value: Value) -> Response {
    (StatusCode::OK, Json(value)).into_response()
}

async fn health(headers: HeaderMap, State(state): State<AppState>) -> Response {
    // 健康检查不要求令牌，便于探活
    let _ = headers;
    let _ = state;
    ok(json!({"ok": true, "timezone": TZ_LABEL}))
}

#[derive(Debug, Deserialize, Default)]
struct SearchQ {
    q: Option<String>,
    query: Option<String>,
    source: Option<String>,
    channel: Option<String>,
    tag: Option<String>,
    since: Option<String>,
    until: Option<String>,
    hours: Option<String>,
    lang: Option<String>,
    limit: Option<String>,
    live_only: Option<String>,
    archives_only: Option<String>,
    all_archives: Option<String>,
    topic: Option<String>,
    key: Option<String>,
    all: Option<String>,
}

fn truthy(s: Option<&str>) -> bool {
    matches!(
        s.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on" | "y")
    )
}

fn clamp_limit(raw: Option<&str>, default: usize) -> usize {
    let n = raw
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(default);
    n.max(1).min(MAX_LIMIT)
}

fn parse_hours(s: Option<&str>) -> Option<u64> {
    s.and_then(|x| x.parse().ok())
}

fn scope_from(q: &SearchQ, weeks: u32) -> std::result::Result<QueryScope, String> {
    QueryScope::from_flags(
        truthy(q.live_only.as_deref()),
        truthy(q.archives_only.as_deref()),
        truthy(q.all_archives.as_deref()),
        weeks,
    )
    .map_err(|e| e.to_string())
}

fn source_specs(q: &SearchQ) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(s) = &q.source {
        v.push(s.clone());
    }
    if let Some(s) = &q.channel {
        v.push(s.clone());
    }
    split_csv_args(&v)
}

fn tags_of(q: &SearchQ) -> Vec<String> {
    q.tag
        .as_ref()
        .map(|s| split_csv_args(&[s.clone()]))
        .unwrap_or_default()
}

fn keyword(q: &SearchQ) -> Option<String> {
    q.q.clone().or_else(|| q.query.clone()).filter(|s| !s.trim().is_empty())
}

fn build_req_filter(state: &AppState, q: &SearchQ, default_hours: Option<u64>) -> std::result::Result<(crate::store::ItemFilter, String, QueryScope), (StatusCode, String)> {
    let scope = scope_from(q, state.search_weeks).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let catalog = catalog_from_config(&state.cfg).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let specs = source_specs(q);
    let channels = if specs.is_empty() {
        Vec::new()
    } else {
        resolve_channel_ids(&catalog, &specs).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
    };
    let hours = parse_hours(q.hours.as_deref()).or(default_hours);
    let (filter, label) = build_filter(
        keyword(q).as_deref(),
        &tags_of(q),
        channels,
        q.lang.as_deref(),
        q.since.as_deref(),
        q.until.as_deref(),
        hours,
        Some(clamp_limit(q.limit.as_deref(), DEFAULT_LIMIT)),
        state.tz,
    )
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok((filter, label, scope))
}

fn with_store<T>(state: &AppState, scope: QueryScope, f: impl FnOnce(Option<&Store>) -> crate::error::Result<T>) -> crate::error::Result<T> {
    if scope.live && state.db_path.exists() {
        state.pool.with(|store| f(Some(store)))
    } else {
        f(None)
    }
}

async fn search_h(headers: HeaderMap, State(state): State<AppState>, Query(q): Query<SearchQ>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    let (filter, _label, scope) = match build_req_filter(&state, &q, None) {
        Ok(v) => v,
        Err((s, m)) => return err(s, m),
    };
    let dir = state.archive_dir.clone();
    let out = match with_store(&state, scope, |store| search_scoped(store, &dir, &filter, scope, None)) {
        Ok(o) => o,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    ok(json!({
        "timezone": TZ_LABEL,
        "count": out.items.len(),
        "range": out.range_sentence(),
        "weeks_opened": out.weeks_opened,
        "items": export_items(&out.items),
    }))
}

async fn what_h(headers: HeaderMap, State(state): State<AppState>, Query(q): Query<SearchQ>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    let default_hours = if q.since.is_none() && q.until.is_none() { Some(24) } else { None };
    let (mut filter, label, scope) = match build_req_filter(&state, &q, default_hours) {
        Ok(v) => v,
        Err((s, m)) => return err(s, m),
    };
    let topic = q.topic.as_deref().unwrap_or("all");
    let tag = match resolve_topic(topic) {
        Ok(t) => t,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    if filter.tag.is_none() && filter.tags.is_empty() {
        if let Some(t) = tag {
            filter.tags.push(t.to_string());
        }
    }
    let dir = state.archive_dir.clone();
    let out = match with_store(&state, scope, |store| search_scoped(store, &dir, &filter, scope, None)) {
        Ok(o) => o,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let topic_zh = tag.map(topic_label).unwrap_or("综合");
    ok(json!({
        "title": "刚刚发生了什么",
        "topic": topic_zh,
        "window": label,
        "timezone": TZ_LABEL,
        "range": out.range_sentence(),
        "count": out.items.len(),
        "items": export_items(&out.items),
    }))
}

async fn show_h(headers: HeaderMap, State(state): State<AppState>, Query(q): Query<SearchQ>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    let Some(key) = q.key.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return err(StatusCode::BAD_REQUEST, "缺少 key 参数");
    };
    lookup_one(&state, key)
}

async fn item_h(headers: HeaderMap, State(state): State<AppState>, Path(id): Path<String>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    lookup_one(&state, &id)
}

fn lookup_one(state: &AppState, key: &str) -> Response {
    let dir = state.archive_dir.clone();
    let found = if state.db_path.exists() {
        state.pool.with(|store| lookup_scoped(Some(store), &dir, key))
    } else {
        lookup_scoped(None, &dir, key)
    };
    match found {
        Ok(Some(it)) => ok(json!({"timezone": TZ_LABEL, "item": export_item(&it)})),
        Ok(None) => err(StatusCode::NOT_FOUND, format!("找不到条目: {key}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn sources_h(headers: HeaderMap, State(state): State<AppState>, Query(q): Query<SearchQ>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    let all = truthy(q.all.as_deref());
    let sources = match assemble(&state.cfg) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let rows: Vec<Value> = sources
        .iter()
        .filter(|s| all || is_enabled(&state.cfg, s.meta()))
        .map(|s| {
            let m = s.meta();
            json!({
                "id": m.id,
                "name": m.name,
                "category": m.category.as_zh(),
                "language": m.language,
                "enabled": is_enabled(&state.cfg, m),
                "plugin": m.plugin_file.is_some(),
            })
        })
        .collect();
    ok(json!({"timezone": TZ_LABEL, "count": rows.len(), "sources": rows}))
}

async fn tags_h(headers: HeaderMap, State(state): State<AppState>, Query(q): Query<SearchQ>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    let scope = match scope_from(&q, state.search_weeks) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let dir = state.archive_dir.clone();
    let rows = match with_store(&state, scope, |store| merged_tag_counts(store, &dir, scope)) {
        Ok(v) => v,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    ok(json!({
        "timezone": TZ_LABEL,
        "tags": rows.iter().map(|(t,n)| json!({"tag": t, "count": n})).collect::<Vec<_>>(),
    }))
}

async fn stats_h(headers: HeaderMap, State(state): State<AppState>, Query(q): Query<SearchQ>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    let scope = match scope_from(&q, state.search_weeks) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let dir = state.archive_dir.clone();
    let tz = state.tz;
    let db_size = std::fs::metadata(&state.db_path).map(|m| m.len()).unwrap_or(0);
    let built = with_store(&state, scope, |store| {
        let live = if let Some(s) = store { s.count()? } else { 0 };
        let arch = archive_item_count(&dir, scope)?;
        let latest_pub = store.and_then(|s| s.latest_published().ok()).flatten();
        let latest_ing = store.and_then(|s| s.latest_ingested().ok()).flatten();
        let by_source = merged_source_counts(store, &dir, scope)?;
        let by_tag = merged_tag_counts(store, &dir, scope)?;
        let by_lang = merged_lang_counts(store, &dir, scope)?;
        Ok(json!({
            "db": state.db_path,
            "db_bytes": db_size,
            "timezone": TZ_LABEL,
            "live_count": live,
            "archive_count": arch,
            "count": live + arch,
            "latest_published_utc": latest_pub.map(|t| t.to_rfc3339()),
            "latest_published_beijing": latest_pub.map(|t| format_local(t, tz)),
            "latest_ingested_utc": latest_ing.map(|t| t.to_rfc3339()),
            "latest_ingested_beijing": latest_ing.map(|t| format_local(t, tz)),
            "by_source": by_source,
            "by_tag": by_tag,
            "by_lang": by_lang,
        }))
    });
    match built {
        Ok(v) => ok(v),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn archives_h(headers: HeaderMap, State(state): State<AppState>) -> Response {
    if let Some(r) = require_auth(&headers, &state) {
        return r;
    }
    match list_archives(&state.archive_dir) {
        Ok(rows) => ok(json!({
            "dir": state.archive_dir,
            "timezone": TZ_LABEL,
            "slices": rows,
        })),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn fallback() -> Response {
    err(StatusCode::NOT_FOUND, "未知路径")
}

/// 供测试绑定临时端口。
pub async fn serve_test(listener: TcpListener, state_cfg: Config, token: Option<String>) -> Result<()> {
    let search_weeks = if state_cfg.archive.search_weeks == 0 {
        DEFAULT_SEARCH_WEEKS
    } else {
        state_cfg.archive.search_weeks
    };
    let archive_dir = state_cfg.archive_dir();
    let pool = Arc::new(ReadPool::new(state_cfg.db_path.clone(), 2));
    let tz = tz_from_name(&state_cfg.timezone);
    let state = AppState {
        db_path: state_cfg.db_path.clone(),
        archive_dir,
        cfg: state_cfg,
        token,
        tz,
        pool,
        search_weeks,
    };
    axum::serve(listener, router(state))
        .await
        .map_err(|e| crate::error::Error::Msg(e.to_string()))
}

pub fn parse_bind_addr(s: &str) -> std::result::Result<SocketAddr, String> {
    s.parse().map_err(|e| format!("无效监听地址 `{s}`: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RawItem;
    use chrono::TimeZone;

    fn sample_cfg(dir: &std::path::Path) -> Config {
        let mut cfg = Config::default();
        cfg.db_path = dir.join("pulse.db");
        cfg.archive.dir = Some(dir.join("archives"));
        cfg.archive.auto = false;
        cfg
    }

    #[tokio::test]
    async fn health_search_and_auth() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = sample_cfg(tmp.path());
        {
            let mut store = Store::open(&cfg.db_path).unwrap();
            let ts = chrono_tz::Asia::Shanghai
                .with_ymd_and_hms(2026, 12, 1, 20, 0, 0)
                .unwrap()
                .with_timezone(&chrono::Utc);
            store
                .upsert_many(&[RawItem {
                    source_id: "oilprice".into(),
                    source_name: "OilPrice".into(),
                    title: "Oil jumps on inventory".into(),
                    url: "https://ex.com/oil-test".into(),
                    published_at: Some(ts),
                    summary: Some("WTI crude".into()),
                    language: "en".into(),
                    tags: vec!["oil".into()],
                    content_hash: "h-oil-test".into(),
                }])
                .unwrap();
        }

        // no token
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cfg2 = cfg.clone();
        tokio::spawn(async move {
            let _ = serve_test(listener, cfg2, None).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();
        let h = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(h.status(), 200);
        let s = client
            .get(format!("{base}/search?q=Oil&source=oilprice"))
            .send()
            .await
            .unwrap();
        assert_eq!(s.status(), 200);
        let body: Value = s.json().await.unwrap();
        assert!(body["count"].as_u64().unwrap() >= 1);
        assert!(body["items"][0]["published_at_beijing"].is_string());
        assert_eq!(body["timezone"], TZ_LABEL);

        // with token
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cfg3 = cfg.clone();
        tokio::spawn(async move {
            let _ = serve_test(listener, cfg3, Some("secret-token".into())).await;
        });
        let base = format!("http://{addr}");
        let no = client.get(format!("{base}/search?q=Oil")).send().await.unwrap();
        assert_eq!(no.status(), 401);
        let bad = client
            .get(format!("{base}/search?q=Oil"))
            .header("Authorization", "Bearer wrong")
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 401);
        let okb = client
            .get(format!("{base}/search?q=Oil"))
            .header("Authorization", "Bearer secret-token")
            .send()
            .await
            .unwrap();
        assert_eq!(okb.status(), 200);
        let okx = client
            .get(format!("{base}/what?topic=oil&hours=48"))
            .header("X-API-Token", "secret-token")
            .send()
            .await
            .unwrap();
        assert_eq!(okx.status(), 200);
        let health = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health.status(), 200);
    }
}
