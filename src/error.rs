use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("配置错误: {0}")]
    Config(String),
    #[error("HTTP 错误: {0}")]
    Http(String),
    #[error("HTTP {status}: {url}")]
    HttpStatus { status: u16, url: String, retryable: bool },
    #[error("响应过大（超过 {limit} 字节）: {url}")]
    BodyTooLarge { url: String, limit: usize },
    #[error("解析失败: {0}")]
    Parse(String),
    #[error("数据库错误: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("源 `{id}`: {message}")]
    Source { id: String, message: String },
    #[error("{0}")]
    Msg(String),
}

impl Error {
    pub fn is_retryable(&self) -> bool {
        match self {
            Error::HttpStatus { retryable, .. } => *retryable,
            Error::Http(msg) => {
                let m = msg.to_ascii_lowercase();
                m.contains("timed out")
                    || m.contains("timeout")
                    || m.contains("connection")
                    || m.contains("reset")
                    || m.contains("temporarily")
            }
            _ => false,
        }
    }

    pub fn http_status(status: u16, url: impl Into<String>) -> Self {
        let retryable = status == 429 || status == 408 || (500..600).contains(&status);
        Error::HttpStatus { status, url: url.into(), retryable }
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error::Http(e.without_url().to_string())
    }
}

impl From<feed_rs::parser::ParseFeedError> for Error {
    fn from(e: feed_rs::parser::ParseFeedError) -> Self {
        Error::Parse(e.to_string())
    }
}

impl From<toml::de::Error> for Error {
    fn from(e: toml::de::Error) -> Self {
        Error::Config(e.to_string())
    }
}

pub fn source_err(id: &str, e: impl fmt::Display) -> Error {
    Error::Source { id: id.to_string(), message: e.to_string() }
}
