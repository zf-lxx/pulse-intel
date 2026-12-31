use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Error, Result};

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 实际加载的配置文件路径；内置默认时为 None。不写入 toml。
    #[serde(skip)]
    pub loaded_from: Option<PathBuf>,
    pub db_path: PathBuf,
    pub concurrency: usize,
    pub timeout_secs: u64,
    pub connect_timeout_secs: u64,
    pub retries: u32,
    pub max_body_bytes: usize,
    pub user_agent: String,
    /// 前置代理前缀：所有 HTTP 请求改走 `{prefix}{原始URL}` 形式的中转网关。
    pub proxy_prefix: Option<String>,
    pub timezone: String,
    pub plugin_dir: Option<PathBuf>,
    pub enabled_sources: Vec<String>,
    pub disabled_sources: Vec<String>,
    pub yahoo: YahooConfig,
    pub newsapi: OptionalApiConfig,
    pub finnhub: FinnhubConfig,
    pub archive: ArchiveConfig,
    pub server: ServerConfig,
    pub llm: LlmConfig,
    pub translate: TranslateConfig,
    pub fulltext: FulltextConfig,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct YahooConfig {
    pub tickers: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct OptionalApiConfig {
    pub enabled: bool,
    pub query: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct FinnhubConfig {
    pub enabled: bool,
    pub category: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ArchiveConfig {
    /// 归档目录；空则使用数据库同级的 `archives/`。
    pub dir: Option<PathBuf>,
    /// 热库保留的日历天数（亚洲/上海）。
    pub keep_days: u32,
    /// ingest / watch 结束后如有可归档数据则自动归档。
    pub auto: bool,
    /// 无明确时间窗时，默认只搜最近这么多周的归档（热库始终搜）。`--all-archives` 可全量。
    pub search_weeks: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// 是否启用模型增强（enrich 子命令）；默认关闭，不影响采集。
    pub enabled: bool,
    /// OpenAI 兼容接口基址，如 http://127.0.0.1:8000/v1；拼接 /chat/completions。
    pub base_url: String,
    /// 模型名，如 deepseek-v4-flash。
    pub model: String,
    /// 保存密钥的环境变量名（不要把密钥写进仓库）。
    pub api_key_env: String,
    /// 每次请求包含的条目数。
    pub batch_size: usize,
    /// 同时进行的模型请求数。
    pub concurrency: usize,
    pub timeout_secs: u64,
    /// 每条标题+摘要送入模型的最大字符数。
    pub max_input_chars: usize,
    /// 模型生成摘要的最大字数（提示词约束）。
    pub max_summary_chars: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct TranslateConfig {
    /// 是否启用翻译（translate 子命令，以及 ingest/watch 时的自动翻译）；默认关闭。
    pub enabled: bool,
    /// 启用后在 ingest/watch 结束时自动翻译待处理条目；默认开启。
    pub auto: bool,
    /// 翻译服务基址（会拼接 /translate），如 https://mt.zhufu.de5.net 或 http://127.0.0.1:8989。
    pub base_url: String,
    /// 令牌所在环境变量名（也可在本地未入库的配置里写 token）。
    pub token_env: String,
    /// 令牌（可选；优先读取环境变量，不要把真实密钥提交进仓库）。
    pub token: Option<String>,
    /// 目标语言，如 zh-Hans。
    pub target_lang: String,
    /// 条目缺少 language 时假定的源语言。
    pub default_from: String,
    pub timeout_secs: u64,
    /// 同时进行的翻译请求数。
    pub concurrency: usize,
    /// 单次送入翻译服务的最大字符数。
    pub max_chars: usize,
}

impl Default for TranslateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto: true,
            base_url: "https://mt.zhufu.de5.net".into(),
            token_env: "MT_API_TOKEN".into(),
            token: None,
            target_lang: "zh-Hans".into(),
            default_from: "en".into(),
            timeout_secs: 30,
            concurrency: 4,
            max_chars: 1500,
        }
    }
}

impl TranslateConfig {
    pub fn resolved_base_url(&self) -> String {
        std::env::var("PULSE_TRANSLATE_BASE_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.base_url.trim().trim_end_matches('/').to_string())
    }

    pub fn endpoint(&self) -> String {
        let base = self.resolved_base_url();
        let base = base.trim_end_matches('/');
        if base.ends_with("/translate") {
            base.to_string()
        } else {
            format!("{base}/translate")
        }
    }

    pub fn resolved_token(&self) -> Option<String> {
        let env_name = if self.token_env.trim().is_empty() {
            "MT_API_TOKEN"
        } else {
            self.token_env.trim()
        };
        std::env::var(env_name)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::var("MT_API_TOKEN")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                self.token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            })
    }

    pub fn resolved_target_lang(&self) -> String {
        if self.target_lang.trim().is_empty() {
            "zh-Hans".into()
        } else {
            self.target_lang.trim().to_string()
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct FulltextConfig {
    /// 无头浏览器可执行文件（blood-browser）；配置后所有来源都可用它抓正文。
    pub browser_bin: Option<PathBuf>,
    /// 单篇抓取超时（秒）。
    pub browser_timeout_secs: u64,
    /// 同时抓取的浏览器进程数。
    pub browser_concurrency: usize,
}

impl Default for FulltextConfig {
    fn default() -> Self {
        Self {
            browser_bin: None,
            browser_timeout_secs: 30,
            browser_concurrency: 3,
        }
    }
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: "http://127.0.0.1:8000/v1".into(),
            model: String::new(),
            api_key_env: "PULSE_LLM_API_KEY".into(),
            batch_size: 20,
            concurrency: 2,
            timeout_secs: 60,
            max_input_chars: 800,
            max_summary_chars: 80,
        }
    }
}

impl LlmConfig {
    /// 环境变量优先，便于临时覆盖而不改配置文件。
    pub fn resolved_base_url(&self) -> String {
        std::env::var("PULSE_LLM_BASE_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.base_url.trim().trim_end_matches('/').to_string())
    }

    pub fn resolved_model(&self) -> String {
        std::env::var("PULSE_LLM_MODEL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.model.trim().to_string())
    }

    pub fn resolved_api_key(&self) -> Option<String> {
        std::env::var(&self.api_key_env)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::var("PULSE_LLM_API_KEY")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// 如 127.0.0.1:8787
    pub bind: String,
    /// 可选查询令牌。不要把真实密钥写进仓库，优先用环境变量 PULSE_INTEL_TOKEN。
    pub token: Option<String>,
}

impl Default for YahooConfig {
    fn default() -> Self {
        Self {
            tickers: vec![
                "CL=F".into(),
                "BZ=F".into(),
                "GC=F".into(),
                "NQ=F".into(),
                "^IXIC".into(),
                "^SOX".into(),
                "^TNX".into(),
                "LITE".into(),
            ],
        }
    }
}

impl Default for OptionalApiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            query: "oil OR gold OR semiconductor OR Nasdaq OR Treasury".into(),
        }
    }
}

impl Default for FinnhubConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            category: "general".into(),
        }
    }
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            dir: None,
            keep_days: 7,
            auto: true,
            search_weeks: 12,
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8787".into(),
            token: None,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            db_path: PathBuf::from("pulse.db"),
            concurrency: 12,
            loaded_from: None,
            timeout_secs: 20,
            connect_timeout_secs: 10,
            retries: 2,
            max_body_bytes: 1_500_000,
            user_agent: "PulseIntel/0.1 (info-collector; +https://local/pulse-intel)".into(),
            proxy_prefix: None,
            timezone: "Asia/Shanghai".into(),
            plugin_dir: Some(PathBuf::from("plugins")),
            enabled_sources: Vec::new(),
            disabled_sources: vec!["edgar_8k".into()],
            yahoo: YahooConfig::default(),
            newsapi: OptionalApiConfig::default(),
            finnhub: FinnhubConfig::default(),
            archive: ArchiveConfig::default(),
            server: ServerConfig::default(),
            llm: LlmConfig::default(),
            translate: TranslateConfig::default(),
            fulltext: FulltextConfig::default(),
        }
    }
}

impl Config {
    pub fn resolved_proxy_prefix(&self) -> Option<String> {
        let v = std::env::var("PULSE_PROXY_PREFIX")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| self.proxy_prefix.clone())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        v.map(|p| if p.ends_with('/') { p } else { format!("{p}/") })
    }

    pub fn load(path: Option<&Path>) -> Result<Self> {
        if let Some(p) = path {
            let text = std::fs::read_to_string(p)
                .map_err(|e| Error::Config(format!("无法读取配置 {}: {e}", p.display())))?;
            let mut cfg: Config = toml::from_str(&text)?;
            cfg.loaded_from = Some(p.to_path_buf());
            return Ok(cfg.validated()?);
        }
        for candidate in ["pulse.toml", "pulse-intel.toml"] {
            let p = Path::new(candidate);
            if p.exists() {
                let text = std::fs::read_to_string(p)?;
                let mut cfg: Config = toml::from_str(&text)?;
                cfg.loaded_from = Some(p.to_path_buf());
                return Ok(cfg.validated()?);
            }
        }
        Ok(Config::default())
    }

    fn validated(mut self) -> Result<Self> {
        if self.concurrency == 0 {
            return Err(Error::Config("concurrency 必须大于 0".into()));
        }
        if self.timeout_secs == 0 {
            return Err(Error::Config("timeout_secs 必须大于 0".into()));
        }
        if self.llm.batch_size == 0 {
            self.llm.batch_size = 20;
        }
        if self.llm.concurrency == 0 {
            self.llm.concurrency = 1;
        }
        if self.translate.concurrency == 0 {
            self.translate.concurrency = 1;
        }
        if self.translate.timeout_secs == 0 {
            self.translate.timeout_secs = 30;
        }
        if self.translate.max_chars < 50 {
            self.translate.max_chars = 1500;
        }
        if self.translate.target_lang.trim().is_empty() {
            self.translate.target_lang = "zh-Hans".into();
        }
        if self.max_body_bytes < 16_384 {
            return Err(Error::Config("max_body_bytes 过小".into()));
        }
        if self.user_agent.trim().is_empty() {
            self.user_agent = Config::default().user_agent;
        }
        Ok(self)
    }

    pub fn is_source_enabled(&self, id: &str, default_on: bool, requires_key: bool, key_present: bool) -> bool {
        if requires_key && !key_present {
            return false;
        }
        if !self.enabled_sources.is_empty() {
            return self.enabled_sources.iter().any(|s| s == id);
        }
        if self.disabled_sources.iter().any(|s| s == id) {
            return false;
        }
        default_on
    }

    /// 归档目录：显式配置优先，否则与数据库同级的 `archives/`。
    pub fn archive_dir(&self) -> PathBuf {
        if let Some(d) = &self.archive.dir {
            if !d.as_os_str().is_empty() {
                return d.clone();
            }
        }
        match self.db_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.join("archives"),
            _ => PathBuf::from("archives"),
        }
    }

    pub fn resolve_bind(&self, bind: Option<&str>, host: Option<&str>, port: Option<u16>) -> String {
        if let Some(b) = bind.map(str::trim).filter(|s| !s.is_empty()) {
            return b.to_string();
        }
        let default = if self.server.bind.trim().is_empty() {
            "127.0.0.1:8787"
        } else {
            self.server.bind.trim()
        };
        match (host, port) {
            (None, None) => default.to_string(),
            (Some(h), None) => {
                let p = default.rsplit_once(':').map(|(_, p)| p).unwrap_or("8787");
                format!("{h}:{p}")
            }
            (None, Some(p)) => {
                let h = default.rsplit_once(':').map(|(h, _)| h).unwrap_or("127.0.0.1");
                format!("{h}:{p}")
            }
            (Some(h), Some(p)) => format!("{h}:{p}"),
        }
    }

    /// CLI --token > 环境变量 PULSE_INTEL_TOKEN > 配置 server.token。
    pub fn resolve_token(&self, cli: Option<&str>) -> Option<String> {
        cli.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
                std::env::var("PULSE_INTEL_TOKEN")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                self.server
                    .token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_valid() {
        Config::default().validated().unwrap();
    }

    #[test]
    fn enabled_list_overrides() {
        let mut c = Config::default();
        c.enabled_sources = vec!["oilprice".into()];
        assert!(c.is_source_enabled("oilprice", true, false, false));
        assert!(!c.is_source_enabled("bbc_top", true, false, false));
    }
}
