use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use governor::clock::DefaultClock;
use governor::middleware::NoOpMiddleware;
use governor::state::{InMemoryState, NotKeyed};
use governor::{Quota, RateLimiter};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_LANGUAGE, COOKIE, ORIGIN, REFERER, USER_AGENT};
use reqwest::Response;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use sonora_shared::SonoraError;
use tokio::sync::RwLock;
use tracing::{debug, warn};

/// Deserializes JSON `null` as `T::default()` for Bilibili API fields that sporadically return `null`.
pub(crate) fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

use crate::wbi::{encode_signed_wbi_query, extract_key_from_url};

pub const CHROME_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
pub const BILI_REFERER: &str = "https://www.bilibili.com/";
pub const BILI_ORIGIN: &str = "https://www.bilibili.com";
pub const DEFAULT_API_BASE: &str = "https://api.bilibili.com";
pub const DEFAULT_PASSPORT_BASE: &str = "https://passport.bilibili.com";
const WBI_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, PartialEq, Eq)]
pub struct BiliCredentials {
    pub sessdata: String,
    pub bili_jct: String,
    pub dede_user_id: String,
    pub dede_user_id_ck_md5: String,
    pub refresh_token: String,
}

impl fmt::Debug for BiliCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BiliCredentials")
            .field("sessdata", &"[REDACTED]")
            .field("bili_jct", &"[REDACTED]")
            .field("dede_user_id", &"[REDACTED]")
            .field("dede_user_id_ck_md5", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct BuvidPair {
    pub buvid3: String,
    pub buvid4: String,
}

#[derive(Debug, Clone)]
pub struct WbiKeys {
    pub img_key: String,
    pub sub_key: String,
    pub fetched_at_secs: u64,
}

impl WbiKeys {
    pub fn is_expired(&self, now_secs: u64) -> bool {
        now_secs.saturating_sub(self.fetched_at_secs) >= WBI_TTL_SECS
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct BiliEnvelope<T> {
    pub code: i64,
    #[serde(default)]
    pub message: String,
    pub data: Option<T>,
}

type DirectLimiter = RateLimiter<NotKeyed, InMemoryState, DefaultClock, NoOpMiddleware>;

#[derive(Clone)]
pub struct BiliClient {
    pub(crate) http: reqwest::Client,
    limiter: Arc<DirectLimiter>,
    credentials: Arc<RwLock<Option<BiliCredentials>>>,
    buvid: Arc<RwLock<Option<BuvidPair>>>,
    wbi_keys: Arc<RwLock<Option<WbiKeys>>>,
    api_base: Arc<str>,
    passport_base: Arc<str>,
}

impl BiliClient {
    pub fn new() -> Result<Self, SonoraError> {
        Self::new_with_base_urls(DEFAULT_API_BASE, DEFAULT_PASSPORT_BASE)
    }

    pub fn new_with_base_urls(
        api_base: impl Into<String>,
        passport_base: impl Into<String>,
    ) -> Result<Self, SonoraError> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(CHROME_USER_AGENT));
        headers.insert(REFERER, HeaderValue::from_static(BILI_REFERER));
        headers.insert(ORIGIN, HeaderValue::from_static(BILI_ORIGIN));
        headers.insert(
            ACCEPT_LANGUAGE,
            HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
        );

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| SonoraError::Network(format!("failed to create HTTP client: {e}")))?;

        let quota = Quota::per_second(NonZeroU32::new(4).unwrap())
            .allow_burst(NonZeroU32::new(8).unwrap());
        let limiter = Arc::new(RateLimiter::direct(quota));

        let api_base_clean = api_base.into().trim_end_matches('/').to_string();
        let passport_base_clean = passport_base.into().trim_end_matches('/').to_string();

        Ok(Self {
            http,
            limiter,
            credentials: Arc::new(RwLock::new(None)),
            buvid: Arc::new(RwLock::new(None)),
            wbi_keys: Arc::new(RwLock::new(None)),
            api_base: Arc::from(api_base_clean),
            passport_base: Arc::from(passport_base_clean),
        })
    }

    pub(crate) fn api_url(&self, path: &str) -> String {
        format!("{}{}", self.api_base, path)
    }

    pub(crate) fn passport_url(&self, path: &str) -> String {
        format!("{}{}", self.passport_base, path)
    }

    pub async fn set_credentials(&self, creds: Option<BiliCredentials>) {
        *self.credentials.write().await = creds;
    }

    pub async fn get_credentials(&self) -> Option<BiliCredentials> {
        self.credentials.read().await.clone()
    }

    pub async fn require_csrf(&self) -> Result<String, SonoraError> {
        let creds = self.credentials.read().await;
        match creds.as_ref() {
            Some(c) if !c.bili_jct.is_empty() => Ok(c.bili_jct.clone()),
            _ => Err(SonoraError::AuthRequired),
        }
    }

    pub async fn build_cookie_header(&self) -> Option<String> {
        let creds = self.credentials.read().await.clone();
        self.build_cookie_header_for(creds.as_ref()).await
    }

    pub(crate) async fn build_cookie_header_for(
        &self,
        creds: Option<&BiliCredentials>,
    ) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(b) = self.buvid.read().await.as_ref() {
            if !b.buvid3.is_empty() {
                parts.push(format!("buvid3={}", b.buvid3));
            }
            if !b.buvid4.is_empty() {
                parts.push(format!("buvid4={}", b.buvid4));
            }
        }
        if let Some(c) = creds {
            if !c.sessdata.is_empty() {
                parts.push(format!("SESSDATA={}", c.sessdata));
            }
            if !c.bili_jct.is_empty() {
                parts.push(format!("bili_jct={}", c.bili_jct));
            }
            if !c.dede_user_id.is_empty() {
                parts.push(format!("DedeUserID={}", c.dede_user_id));
            }
            if !c.dede_user_id_ck_md5.is_empty() {
                parts.push(format!("DedeUserID__ckMd5={}", c.dede_user_id_ck_md5));
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("; "))
        }
    }

    pub(crate) async fn wait_rate_limit(&self) {
        self.limiter.until_ready().await;
    }

    /// Initialize `buvid3` / `buvid4` device fingerprint cookies to reduce `-352` / `-412` risk.
    pub async fn init_buvid(&self) -> Result<(), SonoraError> {
        #[derive(Deserialize)]
        struct SpiData {
            b_3: String,
            b_4: String,
        }
        let url = self.api_url("/x/frontend/finger/spi");
        let data: SpiData = self.get_json(&url).await?;
        *self.buvid.write().await = Some(BuvidPair {
            buvid3: data.b_3,
            buvid4: data.b_4,
        });
        debug!("initialized buvid device fingerprint");
        Ok(())
    }

    pub(crate) async fn set_wbi_keys_from_urls(&self, img_url: &str, sub_url: &str) -> Option<WbiKeys> {
        let img_key = extract_key_from_url(img_url)?;
        let sub_key = extract_key_from_url(sub_url)?;
        let keys = WbiKeys {
            img_key,
            sub_key,
            fetched_at_secs: now_unix_secs(),
        };
        *self.wbi_keys.write().await = Some(keys.clone());
        Some(keys)
    }

    pub(crate) async fn ensure_wbi_keys(&self, force_refresh: bool) -> Result<WbiKeys, SonoraError> {
        let now = now_unix_secs();
        if !force_refresh {
            if let Some(existing) = self.wbi_keys.read().await.as_ref() {
                if !existing.is_expired(now) {
                    return Ok(existing.clone());
                }
            }
        }
        let (_, keys) = self.fetch_nav().await?;
        keys.ok_or_else(|| SonoraError::Api {
            code: -1,
            message: "missing wbi_img keys in /x/web-interface/nav response".into(),
        })
    }

    pub(crate) async fn send_get_raw(&self, url: &str) -> Result<Response, SonoraError> {
        self.wait_rate_limit().await;
        let mut req = self.http.get(url);
        if let Some(cookie) = self.build_cookie_header().await {
            req = req.header(COOKIE, cookie);
        }
        req.send()
            .await
            .map_err(|e| SonoraError::Network(format!("HTTP GET failed: {e}")))
    }

    pub(crate) async fn send_get_raw_with_creds(
        &self,
        url: &str,
        creds: Option<&BiliCredentials>,
    ) -> Result<Response, SonoraError> {
        self.wait_rate_limit().await;
        let mut req = self.http.get(url);
        if let Some(cookie) = self.build_cookie_header_for(creds).await {
            req = req.header(COOKIE, cookie);
        }
        req.send()
            .await
            .map_err(|e| SonoraError::Network(format!("HTTP GET failed: {e}")))
    }

    pub(crate) async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SonoraError> {
        let mut backoff_ms = 450u64;
        for attempt in 0..3 {
            let resp = self.send_get_raw(url).await?;
            let status = resp.status();
            if status.as_u16() == 429 {
                if attempt < 2 {
                    let wait = backoff_ms + jitter_ms(attempt);
                    warn!("HTTP 429 rate limited, backing off {wait}ms");
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    backoff_ms *= 2;
                    continue;
                }
                return Err(SonoraError::RateLimited {
                    retry_after_ms: backoff_ms,
                });
            }
            if !status.is_success() {
                return Err(SonoraError::Network(format!("HTTP status {status}")));
            }
            let body = resp
                .text()
                .await
                .map_err(|e| SonoraError::Network(format!("failed to read response body: {e}")))?;
            let env: BiliEnvelope<serde_json::Value> = serde_json::from_str(&body)
                .map_err(|e| SonoraError::Network(format!("invalid JSON envelope: {e}")))?;

            if matches!(env.code, -412 | -352) {
                if attempt < 2 {
                    let wait = backoff_ms + jitter_ms(attempt);
                    warn!("Bilibili anti-risk code {}, backing off {wait}ms", env.code);
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    backoff_ms *= 2;
                    continue;
                }
                return Err(SonoraError::RateLimited {
                    retry_after_ms: backoff_ms,
                });
            }

            if env.code != 0 {
                return Err(SonoraError::Api {
                    code: env.code,
                    message: env.message,
                });
            }

            let data_val = env.data.ok_or_else(|| SonoraError::Api {
                code: env.code,
                message: "empty data payload".into(),
            })?;
            return serde_json::from_value::<T>(data_val)
                .map_err(|e| SonoraError::Network(format!("unexpected API payload shape: {e}")));
        }
        Err(SonoraError::RateLimited {
            retry_after_ms: backoff_ms,
        })
    }

    pub(crate) async fn get_wbi_json<T: DeserializeOwned>(
        &self,
        base_url: &str,
        params: Vec<(String, String)>,
    ) -> Result<T, SonoraError> {
        let mut refreshed = false;
        loop {
            let keys = self.ensure_wbi_keys(refreshed).await?;
            let query = encode_signed_wbi_query(
                params.clone(),
                &keys.img_key,
                &keys.sub_key,
                now_unix_secs(),
            );
            let full_url = format!("{base_url}?{query}");
            match self.get_json::<T>(&full_url).await {
                Ok(data) => return Ok(data),
                Err(SonoraError::Api { code: -403, .. }) if !refreshed => {
                    warn!("WBI -403 received, refreshing WBI keys and retrying once");
                    refreshed = true;
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub(crate) async fn post_form_json<T: DeserializeOwned>(
        &self,
        url: &str,
        form: &[(String, String)],
    ) -> Result<T, SonoraError> {
        self.wait_rate_limit().await;
        let mut req = self.http.post(url).form(form);
        if let Some(cookie) = self.build_cookie_header().await {
            req = req.header(COOKIE, cookie);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| SonoraError::Network(format!("HTTP POST failed: {e}")))?;
        let status = resp.status();
        if status.as_u16() == 429 {
            return Err(SonoraError::RateLimited {
                retry_after_ms: 1500,
            });
        }
        if !status.is_success() {
            return Err(SonoraError::Network(format!("HTTP status {status}")));
        }
        let body = resp
            .text()
            .await
            .map_err(|e| SonoraError::Network(format!("failed to read response body: {e}")))?;
        let env: BiliEnvelope<serde_json::Value> = serde_json::from_str(&body)
            .map_err(|e| SonoraError::Network(format!("invalid JSON envelope: {e}")))?;
        if env.code != 0 {
            return Err(SonoraError::Api {
                code: env.code,
                message: env.message,
            });
        }
        let data_val = env.data.ok_or_else(|| SonoraError::Api {
            code: env.code,
            message: "empty data payload".into(),
        })?;
        serde_json::from_value::<T>(data_val)
            .map_err(|e| SonoraError::Network(format!("unexpected API payload shape: {e}")))
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn jitter_ms(attempt: usize) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as u64;
    (nanos % 250) + (attempt as u64 * 90)
}
