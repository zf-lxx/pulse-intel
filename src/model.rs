use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    International,
    Markets,
    EnergyMetals,
    Official,
    Chinese,
    Aggregate,
    Exchange,
    Optional,
}

impl Category {
    pub fn as_zh(self) -> &'static str {
        match self {
            Category::International => "国际通稿",
            Category::Markets => "市场财经",
            Category::EnergyMetals => "能源金属",
            Category::Official => "官方宏观",
            Category::Chinese => "中文财经",
            Category::Aggregate => "聚合检索",
            Category::Exchange => "交易所公告",
            Category::Optional => "可选（需密钥）",
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Category::International => "international",
            Category::Markets => "markets",
            Category::EnergyMetals => "energy",
            Category::Official => "official",
            Category::Chinese => "chinese",
            Category::Aggregate => "aggregate",
            Category::Exchange => "exchange",
            Category::Optional => "optional",
        }
    }

    pub fn parse_name(s: &str) -> std::result::Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "international" | "world" | "general" | "国际" | "国际通稿" => Ok(Self::International),
            "markets" | "market" | "finance" | "市场" | "财经" | "市场财经" => Ok(Self::Markets),
            "energy" | "energy_metals" | "energymetals" | "metals" | "能源" | "金属" | "能源金属" => {
                Ok(Self::EnergyMetals)
            }
            "official" | "macro" | "gov" | "官方" | "宏观" | "官方宏观" => Ok(Self::Official),
            "chinese" | "china" | "zh" | "中文" | "中文财经" => Ok(Self::Chinese),
            "aggregate" | "search" | "gnews" | "聚合" | "聚合检索" => Ok(Self::Aggregate),
            "exchange" | "filing" | "pr" | "交易所" | "公告" | "交易所公告" => Ok(Self::Exchange),
            "optional" | "api" | "可选" => Ok(Self::Optional),
            other => Err(format!("未知分类 `{other}`")),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SourceMeta {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub language: String,
    pub endpoint: String,
    pub requires_key: bool,
    pub key_env: Option<String>,
    pub enabled_by_default: bool,
    pub notes: String,
    pub default_tags: Vec<String>,
    pub headers: Vec<(String, String)>,
    pub timeout_secs: Option<u64>,
    /// 插件可指定假设时区；空则按语言/分类/配置默认值解析无偏移时间。
    pub timezone: Option<String>,
    /// 来自插件文件时记录路径，内置源为 None。
    pub plugin_file: Option<String>,
}

impl SourceMeta {
    pub fn builtin(
        id: &str,
        name: &str,
        category: Category,
        language: &str,
        endpoint: &str,
        notes: &str,
        enabled: bool,
    ) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            category,
            language: language.to_string(),
            endpoint: endpoint.to_string(),
            requires_key: false,
            key_env: None,
            enabled_by_default: enabled,
            notes: notes.to_string(),
            default_tags: Vec::new(),
            headers: Vec::new(),
            timeout_secs: None,
            timezone: None,
            plugin_file: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawItem {
    pub source_id: String,
    pub source_name: String,
    pub title: String,
    pub url: String,
    pub published_at: Option<DateTime<Utc>>,
    pub summary: Option<String>,
    pub language: String,
    pub tags: Vec<String>,
    pub content_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemOrigin {
    Live,
    Archive { file: String },
}

impl Default for ItemOrigin {
    fn default() -> Self {
        Self::Live
    }
}

impl ItemOrigin {
    pub fn is_live(&self) -> bool {
        matches!(self, Self::Live)
    }

    pub fn export_value(&self) -> String {
        match self {
            Self::Live => "live".into(),
            Self::Archive { file } => format!("archive:{file}"),
        }
    }

    pub fn human_note(&self) -> Option<String> {
        match self {
            Self::Live => None,
            Self::Archive { file } => Some(format!("归档:{file}")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredItem {
    pub id: i64,
    pub source_id: String,
    pub source_name: String,
    pub title: String,
    pub url: String,
    pub published_at: Option<DateTime<Utc>>,
    pub ingested_at: DateTime<Utc>,
    pub summary: Option<String>,
    pub language: String,
    pub tags: Vec<String>,
    pub content_hash: String,
    /// 模型生成的简短摘要（enrich 后写入）；未处理为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_summary: Option<String>,
    /// 模型增强完成时间；None 表示尚未处理。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_at: Option<DateTime<Utc>>,
    /// 抓取到的原文正文（纯文本）；未抓取为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text: Option<String>,
    /// 原文抓取时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text_at: Option<DateTime<Utc>>,
    /// 标题译文（translate 后写入）；未翻译为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated_title: Option<String>,
    /// 摘要译文；未翻译为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated_summary: Option<String>,
    /// 翻译完成时间；None 表示尚未处理。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate_at: Option<DateTime<Utc>>,
    /// 最近一次翻译失败原因（运行时信息，不写入归档 JSONL）。
    #[serde(default, skip)]
    pub translate_error: Option<String>,
    /// 热库或某个归档文件。不写入归档 JSONL。
    #[serde(default, skip)]
    pub origin: ItemOrigin,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IngestStats {
    pub fetched: usize,
    pub inserted: usize,
    pub duplicates: usize,
}
