use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use reqwest::{Client, StatusCode};
use tokio::sync::{Mutex, Semaphore};

use crate::config::Config;
use crate::timeutil::tz_from_name;
use chrono_tz::Tz;
use crate::error::{Error, Result};

/// 对敏感主机做额外限速，避免 Google News / GDELT 429。
struct HostPolicy {
    max_concurrent: usize,
    min_interval: Duration,
}

fn policy_for(host: &str) -> HostPolicy {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.ends_with("news.google.com") {
        HostPolicy { max_concurrent: 2, min_interval: Duration::from_millis(350) }
    } else if h.ends_with("gdeltproject.org") {
        HostPolicy { max_concurrent: 1, min_interval: Duration::from_millis(5500) }
    } else if h.ends_with("sec.gov") {
        HostPolicy { max_concurrent: 2, min_interval: Duration::from_millis(200) }
    } else if h.ends_with("douyin.com") {
        // 热榜公开接口：每主机同时 1 路，轮次间间隔，避免打爆落地页。
        HostPolicy { max_concurrent: 1, min_interval: Duration::from_millis(1500) }
    } else {
        HostPolicy { max_concurrent: 8, min_interval: Duration::from_millis(0) }
    }
}

struct HostGate {
    sem: Semaphore,
    last: Mutex<Instant>,
    min_interval: Duration,
}

impl HostGate {
    fn new(p: HostPolicy) -> Self {
        Self {
            sem: Semaphore::new(p.max_concurrent),
            last: Mutex::new(Instant::now() - Duration::from_secs(60)),
            min_interval: p.min_interval,
        }
    }

    async fn wait(&self) -> tokio::sync::SemaphorePermit<'_> {
        let permit = self.sem.acquire().await.expect("semaphore closed");
        if self.min_interval > Duration::ZERO {
            let mut last = self.last.lock().await;
            let elapsed = last.elapsed();
            if elapsed < self.min_interval {
                tokio::time::sleep(self.min_interval - elapsed).await;
            }
            *last = Instant::now();
        }
        permit
    }
}

#[derive(Clone)]
pub struct FetchContext {
    client: Client,
    global: Arc<Semaphore>,
    gates: Arc<Mutex<HashMap<String, Arc<HostGate>>>>,
    timeout: Duration,
    max_bytes: usize,
    retries: u32,
    proxy_prefix: Option<String>,
    pub default_tz: Tz,
}

impl FetchContext {
    pub fn new(cfg: &Config) -> Result<Self> {
        let client = Client::builder()
            .user_agent(&cfg.user_agent)
            .use_rustls_tls()
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(cfg.connect_timeout_secs))
            .timeout(Duration::from_secs(cfg.timeout_secs))
            .gzip(true)
            .brotli(true)
            .deflate(true)
            .redirect(reqwest::redirect::Policy::limited(6))
            .build()?;
        Ok(Self {
            client,
            global: Arc::new(Semaphore::new(cfg.concurrency)),
            gates: Arc::new(Mutex::new(HashMap::new())),
            timeout: Duration::from_secs(cfg.timeout_secs),
            max_bytes: cfg.max_body_bytes,
            retries: cfg.retries,
            proxy_prefix: cfg.resolved_proxy_prefix(),
            default_tz: tz_from_name(&cfg.timezone),
        })
    }

    async fn gate_for(&self, url: &str) -> Option<Arc<HostGate>> {
        let host = reqwest::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
        let mut map = self.gates.lock().await;
        Some(
            map.entry(host.clone())
                .or_insert_with(|| Arc::new(HostGate::new(policy_for(&host))))
                .clone(),
        )
    }

    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        self.get_bytes_ex(url, &[], None).await
    }

    pub async fn get_bytes_ex(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Option<Duration>,
    ) -> Result<Vec<u8>> {
        let mut last_err = None;
        for attempt in 0..=self.retries {
            if attempt > 0 {
                let backoff = Duration::from_millis(400 * 2u64.pow(attempt - 1));
                tracing::debug!(url, attempt, "重试");
                tokio::time::sleep(backoff).await;
            }
            match self.try_get(url, headers, timeout).await {
                Ok(b) => return Ok(b),
                Err(e) if e.is_retryable() => last_err = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last_err.unwrap_or_else(|| Error::Http("重试耗尽".into())))
    }

    pub async fn get_text(&self, url: &str) -> Result<String> {
        let bytes = self.get_bytes(url).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        let bytes = self.get_bytes(url).await?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Parse(format!("{url}: {e}")))
    }

    async fn try_get(&self, url: &str, headers: &[(String, String)], timeout: Option<Duration>) -> Result<Vec<u8>> {
        let _global = self.global.acquire().await.expect("global semaphore");
        let gate = self.gate_for(url).await;
        let _host = match &gate {
            Some(g) => Some(g.wait().await),
            None => None,
        };
        let target = match &self.proxy_prefix {
            Some(p) if url.starts_with("http://") || url.starts_with("https://") => {
                format!("{p}{url}")
            }
            _ => url.to_string(),
        };
        let mut req = self.client.get(&target).timeout(timeout.unwrap_or(self.timeout));
        for (k, v) in headers {
            match (reqwest::header::HeaderName::from_bytes(k.as_bytes()), reqwest::header::HeaderValue::from_str(v)) {
                (Ok(name), Ok(val)) => {
                    req = req.header(name, val);
                }
                _ => tracing::warn!(header = k.as_str(), "忽略无效请求头"),
            }
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS
            || status == StatusCode::REQUEST_TIMEOUT
            || status.is_server_error()
        {
            return Err(Error::http_status(status.as_u16(), url));
        }
        if !status.is_success() {
            return Err(Error::http_status(status.as_u16(), url));
        }
        if let Some(len) = resp.content_length() {
            if len as usize > self.max_bytes {
                return Err(Error::BodyTooLarge { url: url.into(), limit: self.max_bytes });
            }
        }
        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if buf.len().saturating_add(chunk.len()) > self.max_bytes {
                return Err(Error::BodyTooLarge { url: url.into(), limit: self.max_bytes });
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    }
}
