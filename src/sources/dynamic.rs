//! 文本插件热加载：扫描 `plugin_dir` 下的 `.toml` / `.json`，无需改代码或重新编译。
//!
//! 规则：与内置源 id 相同时，**插件覆盖内置**。校验失败的文件会被跳过并报告，不会让程序退出。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::Result;
use crate::model::{Category, SourceMeta};

use super::rss::RssSource;
use super::Source;

#[derive(Clone, Debug, Default)]
pub struct PluginReport {
    pub dir: Option<PathBuf>,
    pub files_scanned: usize,
    pub loaded: Vec<String>,
    pub overridden: Vec<String>,
    pub errors: Vec<PluginError>,
}

#[derive(Clone, Debug)]
pub struct PluginError {
    pub path: String,
    pub message: String,
}

impl PluginReport {
    pub fn print_stderr(&self, verbose: bool) {
        if let Some(dir) = &self.dir {
            if verbose || !self.errors.is_empty() || !self.loaded.is_empty() {
                eprintln!(
                    "插件目录 {}：扫描 {} 个文件，加载 {} 个源，覆盖 {} 个内置，跳过 {} 个错误",
                    dir.display(),
                    self.files_scanned,
                    self.loaded.len(),
                    self.overridden.len(),
                    self.errors.len()
                );
            }
        } else if verbose {
            eprintln!("未配置 plugin_dir，跳过插件加载。");
        }
        if !self.overridden.is_empty() && verbose {
            eprintln!("  覆盖内置: {}", self.overridden.join(", "));
        }
        for e in &self.errors {
            eprintln!("  [插件跳过] {}: {}", e.path, e.message);
        }
        if verbose {
            for id in &self.loaded {
                eprintln!("  [插件加载] {id}");
            }
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct PluginFile {
    #[serde(default)]
    plugin: Vec<PluginSpec>,
    #[serde(default)]
    plugins: Vec<PluginSpec>,
    #[serde(flatten)]
    single: PluginSpec,
}

#[derive(Debug, Deserialize, Default, Clone)]
struct PluginSpec {
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "type", alias = "kind")]
    kind: Option<String>,
    category: Option<String>,
    language: Option<String>,
    endpoint: Option<String>,
    query: Option<String>,
    enabled: Option<bool>,
    notes: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    timeout_secs: Option<u64>,
    timezone: Option<String>,
    #[serde(default)]
    headers: HashMap<String, String>,
    hl: Option<String>,
    gl: Option<String>,
    ceid: Option<String>,
}

impl PluginSpec {
    fn is_blank(&self) -> bool {
        self.id.is_none() && self.name.is_none() && self.kind.is_none() && self.endpoint.is_none() && self.query.is_none()
    }
}

/// 扫描目录，把有效插件源追加/覆盖进 `into`。目录不存在时静默返回。
pub fn load_plugins(dir: Option<&Path>, into: &mut Vec<Box<dyn Source>>) -> PluginReport {
    let mut report = PluginReport { dir: dir.map(|p| p.to_path_buf()), ..Default::default() };
    let Some(dir) = dir else {
        return report;
    };
    if !dir.exists() {
        return report;
    }
    if !dir.is_dir() {
        report.errors.push(PluginError {
            path: dir.display().to_string(),
            message: "plugin_dir 不是目录".into(),
        });
        return report;
    }

    let mut files = Vec::new();
    collect_plugin_files(dir, dir, &mut files, &mut report);
    files.sort();

    for path in files {
        report.files_scanned += 1;
        let rel = path.display().to_string();
        match load_file(&path) {
            Ok(specs) => {
                for (i, spec) in specs.into_iter().enumerate() {
                    match spec_to_source(spec, &rel) {
                        Ok(src) => {
                            let id = src.meta().id.clone();
                            if let Some(pos) = into.iter().position(|s| s.meta().id == id) {
                                if into[pos].meta().plugin_file.is_none() {
                                    report.overridden.push(id.clone());
                                }
                                into[pos] = src;
                            } else {
                                into.push(src);
                            }
                            if !report.loaded.iter().any(|x| x == &id) {
                                report.loaded.push(id);
                            } else {
                                // 后一个同 id 插件覆盖前一个
                                report.errors.push(PluginError {
                                    path: format!("{rel}#{i}"),
                                    message: format!("插件 id `{id}` 重复，已用后出现的条目覆盖"),
                                });
                            }
                        }
                        Err(message) => report.errors.push(PluginError { path: format!("{rel}#{i}"), message }),
                    }
                }
            }
            Err(message) => report.errors.push(PluginError { path: rel, message }),
        }
    }
    report
}

fn collect_plugin_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>, report: &mut PluginReport) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            report.errors.push(PluginError {
                path: dir.display().to_string(),
                message: format!("无法读取目录: {e}"),
            });
            return;
        }
    };
    for ent in entries.flatten() {
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_plugin_files(root, &path, out, report);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "toml" || ext == "json" {
            out.push(path);
        }
    }
}

fn load_file(path: &Path) -> std::result::Result<Vec<PluginSpec>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("无法读取: {e}"))?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let file: PluginFile = if ext == "json" {
        serde_json::from_str(&text).map_err(|e| format!("JSON 解析失败: {e}"))?
    } else {
        toml::from_str(&text).map_err(|e| format!("TOML 解析失败: {e}"))?
    };
    let mut specs = Vec::new();
    specs.extend(file.plugin);
    specs.extend(file.plugins);
    if !file.single.is_blank() {
        if specs.is_empty() {
            specs.push(file.single);
        } else if file.single.id.is_some() {
            return Err("同一文件不能同时写顶层源字段和 [[plugin]] 列表。请只保留一种写法".into());
        }
    }
    if specs.is_empty() {
        return Err("文件中没有找到插件源（需要 id/type/endpoint，或 [[plugin]] 列表）".into());
    }
    Ok(specs)
}

fn spec_to_source(spec: PluginSpec, path: &str) -> std::result::Result<Box<dyn Source>, String> {
    let id = spec.id.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or("缺少必填字段 id")?.to_string();
    if !is_valid_id(&id) {
        return Err(format!("id `{id}` 不合法，只允许字母开头，后接字母/数字/._-"));
    }
    let name = spec
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少必填字段 name")?
        .to_string();
    let kind = spec
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少必填字段 type（rss / atom / google_news / feed）")?
        .to_ascii_lowercase();
    let category = match spec.category.as_deref() {
        Some(s) if !s.trim().is_empty() => Category::parse_name(s)?,
        _ => Category::Aggregate,
    };
    let language = spec
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("en")
        .to_string();
    let endpoint = resolve_endpoint(&kind, &spec, &language)?;
    let mut meta = SourceMeta::builtin(
        &id,
        &name,
        category,
        &language,
        &endpoint,
        spec.notes.as_deref().unwrap_or(""),
        spec.enabled.unwrap_or(true),
    );
    meta.default_tags = spec.tags.into_iter().filter(|t| !t.trim().is_empty()).collect();
    meta.headers = spec.headers.into_iter().collect();
    meta.timeout_secs = spec.timeout_secs;
    meta.timezone = spec.timezone.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    meta.plugin_file = Some(path.to_string());
    let _ = kind; // already validated in resolve_endpoint
    Ok(Box::new(RssSource::new(meta)))
}

fn resolve_endpoint(kind: &str, spec: &PluginSpec, language: &str) -> std::result::Result<String, String> {
    match kind {
        "rss" | "atom" | "feed" => {
            let ep = spec
                .endpoint
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("type=rss/atom/feed 时必须提供 endpoint")?;
            if !(ep.starts_with("http://") || ep.starts_with("https://")) {
                return Err("endpoint 必须以 http:// 或 https:// 开头".into());
            }
            Ok(ep.to_string())
        }
        "google_news" | "gnews" => {
            if let Some(ep) = spec.endpoint.as_deref().map(str::trim).filter(|s| s.starts_with("http://") || s.starts_with("https://")) {
                return Ok(ep.to_string());
            }
            let query = spec
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| spec.endpoint.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                .ok_or("type=google_news 时必须提供 query，或把检索式写在 endpoint")?;
            Ok(google_news_url(query, spec, language))
        }
        other => Err(format!(
            "不支持的 type `{other}`。当前支持: rss、atom、feed、google_news"
        )),
    }
}

fn google_news_url(query: &str, spec: &PluginSpec, language: &str) -> String {
    let (def_hl, def_gl, def_ceid) = if language.starts_with("zh") {
        // gl=US 时即使用 hl=zh-CN，Google News 仍常返回英文标题。
        ("zh-CN", "CN", "CN:zh-Hans")
    } else {
        ("en-US", "US", "US:en")
    };
    let hl = spec.hl.as_deref().unwrap_or(def_hl);
    let gl = spec.gl.as_deref().unwrap_or(def_gl);
    let ceid = spec.ceid.as_deref().unwrap_or(def_ceid);
    let mut u = url::Url::parse("https://news.google.com/rss/search").expect("gnews");
    u.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("hl", hl)
        .append_pair("gl", gl)
        .append_pair("ceid", ceid);
    u.to_string()
}

fn is_valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'),
        _ => false,
    }
}

pub fn load_dynamic_plugins(dir: Option<&Path>) -> Result<Vec<Box<dyn Source>>> {
    let mut out = Vec::new();
    let report = load_plugins(dir, &mut out);
    // 兼容旧接口：只返回成功加载的插件，错误已记入日志
    for e in &report.errors {
        tracing::warn!(path = e.path.as_str(), "{}", e.message);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Category;

    #[test]
    fn valid_ids() {
        assert!(is_valid_id("gnews_copper"));
        assert!(is_valid_id("npr-science"));
        assert!(!is_valid_id("1abc"));
        assert!(!is_valid_id("has space"));
    }

    #[test]
    fn loads_toml_and_overrides_and_skips_bad() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("ok.toml"),
            r#"
id = "demo_ok"
name = "演示源"
type = "rss"
category = "energy"
language = "en"
endpoint = "https://example.com/rss.xml"
tags = ["oil"]
notes = "ok"
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("zz-multi.toml"),
            r#"
[[plugin]]
id = "demo_two"
name = "第二源"
type = "google_news"
query = "copper price when:1d"
category = "energy"
language = "en"

[[plugin]]
id = "demo_ok"
name = "覆盖演示源"
type = "atom"
endpoint = "https://example.com/atom.xml"
category = "markets"
"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("bad.toml"), "this = [unterminated\n").unwrap();
        std::fs::write(
            dir.path().join("missing.toml"),
            "id = \"nope\"\nname = \"x\"\ntype = \"rss\"\n",
        )
        .unwrap();

        // 预置一个同 id 的“内置”
        let mut sources: Vec<Box<dyn Source>> = vec![Box::new(RssSource::new(SourceMeta::builtin(
            "demo_ok",
            "内置",
            Category::Markets,
            "en",
            "https://builtin.example/rss.xml",
            "builtin",
            true,
        )))];
        let report = load_plugins(Some(dir.path()), &mut sources);
        assert!(report.errors.iter().any(|e| e.path.ends_with("bad.toml")));
        assert!(report.errors.iter().any(|e| e.message.contains("endpoint")));
        assert!(report.overridden.contains(&"demo_ok".to_string()));
        let ids: Vec<_> = sources.iter().map(|s| s.meta().id.clone()).collect();
        assert!(ids.contains(&"demo_ok".into()));
        assert!(ids.contains(&"demo_two".into()));
        let ok = sources.iter().find(|s| s.meta().id == "demo_ok").unwrap();
        assert_eq!(ok.meta().name, "覆盖演示源");
        assert_eq!(ok.meta().endpoint, "https://example.com/atom.xml");
        assert!(ok.meta().plugin_file.is_some());
        let g = sources.iter().find(|s| s.meta().id == "demo_two").unwrap();
        assert!(g.meta().endpoint.contains("news.google.com"));
        assert!(g.meta().endpoint.contains("copper"));
    }

    #[test]
    fn zh_google_news_uses_cn_edition() {
        let spec = PluginSpec {
            query: Some("深度求索".into()),
            ..Default::default()
        };
        let url = google_news_url("深度求索 when:1d", &spec, "zh");
        assert!(url.contains("hl=zh-CN"), "{url}");
        assert!(url.contains("gl=CN"), "{url}");
        assert!(url.contains("ceid=CN") && url.contains("zh-Hans"), "{url}");
        assert!(!url.contains("gl=US"), "{url}");
    }

    #[test]
    fn json_single_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("one.json"),
            r#"{"id":"json_one","name":"JSON 源","type":"feed","endpoint":"https://example.com/f.xml","enabled":false}"#,
        )
        .unwrap();
        let mut sources = Vec::new();
        let report = load_plugins(Some(dir.path()), &mut sources);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(sources.len(), 1);
        assert!(!sources[0].meta().enabled_by_default);
        assert_eq!(sources[0].meta().id, "json_one");
    }
}
