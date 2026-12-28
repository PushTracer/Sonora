use std::cmp::Ordering;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sonora_shared::{
    SonoraError, SyncEvent, UpdateCheckStatus, UpdateErrorKind, UpdatePreferences,
    UpdateStatusSnapshot, OFFICIAL_RELEASES_API_URL, OFFICIAL_RELEASES_PAGE_URL,
};
use sonora_store::{Database, UpdatePrefsLoad};
use tokio::sync::{broadcast, watch, Notify};
use tracing::{info, warn};

pub const DEFAULT_INITIAL_DELAY_SECS: u64 = 15;
pub const DEFAULT_CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60; // 24 hours
pub const DEFAULT_ERROR_BACKOFF_SECS: i64 = 60 * 60; // 1 hour
pub const MAX_RELEASE_RESPONSE_BYTES: usize = 256 * 1024; // 256 KiB streaming cap
const MAX_NOTES_CHARS: usize = 320;
const SCHEDULER_MAX_SLEEP_SECS: u64 = 60;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// ---------------------------------------------------------------------------
// Strict SemVer parsing & comparison
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrereleaseIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PrereleaseIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNum(_)) => Ordering::Less,
            (Self::AlphaNum(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNum(a), Self::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub is_prerelease: bool,
    prerelease: Vec<PrereleaseIdent>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("empty version".into());
        }
        let without_v = trimmed.strip_prefix('v').unwrap_or(trimmed);
        if without_v.is_empty() || without_v.starts_with('v') || without_v.starts_with('V') {
            return Err(format!("invalid version prefix: {raw}"));
        }

        // Split build metadata (+...) which MUST NOT participate in precedence.
        let (before_build, build_meta) = match without_v.split_once('+') {
            Some((left, right)) => {
                if right.is_empty()
                    || right.split('.').any(|seg| {
                        seg.is_empty()
                            || !seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                    })
                {
                    return Err(format!("invalid build metadata: {raw}"));
                }
                (left, Some(right))
            }
            None => (without_v, None),
        };
        let _ = build_meta;

        // Split prerelease (-...).
        let (core, prerelease) = match before_build.split_once('-') {
            Some((left, right)) => {
                if right.is_empty() {
                    return Err(format!("invalid prerelease: {raw}"));
                }
                let mut idents = Vec::new();
                for seg in right.split('.') {
                    idents.push(parse_prerelease_ident(seg, raw)?);
                }
                (left, idents)
            }
            None => (before_build, Vec::new()),
        };

        let mut parts = core.split('.');
        let major_s = parts
            .next()
            .ok_or_else(|| format!("missing major: {raw}"))?;
        let minor_s = parts
            .next()
            .ok_or_else(|| format!("missing minor: {raw}"))?;
        let patch_s = parts
            .next()
            .ok_or_else(|| format!("missing patch: {raw}"))?;
        if parts.next().is_some() {
            return Err(format!("too many numeric segments: {raw}"));
        }

        let major = parse_semver_num(major_s)?;
        let minor = parse_semver_num(minor_s)?;
        let patch = parse_semver_num(patch_s)?;

        Ok(Self {
            major,
            minor,
            patch,
            is_prerelease: !prerelease.is_empty(),
            prerelease,
        })
    }

    pub fn canonical(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_prerelease_ident(seg: &str, raw: &str) -> Result<PrereleaseIdent, String> {
    if seg.is_empty() || !seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(format!("invalid prerelease: {raw}"));
    }
    if seg.bytes().all(|b| b.is_ascii_digit()) {
        Ok(PrereleaseIdent::Numeric(parse_semver_num(seg)?))
    } else {
        Ok(PrereleaseIdent::AlphaNum(seg.to_string()))
    }
}

fn parse_semver_num(seg: &str) -> Result<u64, String> {
    if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("non-numeric segment: {seg}"));
    }
    if seg.len() > 1 && seg.starts_with('0') {
        return Err(format!("leading zero in segment: {seg}"));
    }
    seg.parse::<u64>()
        .map_err(|_| format!("overflow in segment: {seg}"))
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(
                || match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => self.prerelease.cmp(&other.prerelease),
                },
            )
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// ---------------------------------------------------------------------------
// GitHub Release payload & pure evaluation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Deserialize)]
pub struct GithubReleasePayload {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvaluatedRelease {
    Available {
        latest_version: String,
        notes: Option<String>,
    },
    Current {
        latest_version: String,
    },
    Unavailable {
        error_kind: UpdateErrorKind,
        message: String,
    },
}

pub fn evaluate_release(current_version: &str, payload: &GithubReleasePayload) -> EvaluatedRelease {
    if payload.draft || payload.prerelease {
        return EvaluatedRelease::Unavailable {
            error_kind: UpdateErrorKind::NoRelease,
            message: "当前仅有草稿或预发布版本，尚无正式发布".into(),
        };
    }

    let current = match SemVer::parse(current_version) {
        Ok(v) => v,
        Err(_) => {
            return EvaluatedRelease::Unavailable {
                error_kind: UpdateErrorKind::InvalidPayload,
                message: "本地版本号格式异常".into(),
            };
        }
    };

    let remote = match SemVer::parse(&payload.tag_name) {
        Ok(v) => v,
        Err(_) => {
            return EvaluatedRelease::Unavailable {
                error_kind: UpdateErrorKind::InvalidPayload,
                message: format!("远端版本标签无效：{}", payload.tag_name.trim()),
            };
        }
    };

    if remote.is_prerelease {
        return EvaluatedRelease::Unavailable {
            error_kind: UpdateErrorKind::NoRelease,
            message: "远端最新标签为预发布版本，已忽略".into(),
        };
    }

    if remote > current {
        let notes = payload.body.as_deref().and_then(sanitize_release_notes);
        EvaluatedRelease::Available {
            latest_version: remote.canonical(),
            notes,
        }
    } else {
        EvaluatedRelease::Current {
            latest_version: remote.canonical(),
        }
    }
}

/// Converts raw GitHub release notes into safe plain text:
/// strips HTML tags, collapses Markdown links `[label](url)` to `label`,
/// strips raw `http(s)://` URLs, normalizes whitespace, and truncates cleanly.
pub fn sanitize_release_notes(raw: &str) -> Option<String> {
    // 1. Strip HTML tags `<...>`
    let mut no_html = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                no_html.push(' ');
            }
            _ if !in_tag => no_html.push(ch),
            _ => {}
        }
    }

    // 2. Replace Markdown links `[text](url)` with `text`
    let mut no_md_links = String::with_capacity(no_html.len());
    let chars: Vec<char> = no_html.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close_bracket) = chars[i + 1..].iter().position(|&c| c == ']') {
                let cb = i + 1 + close_bracket;
                if cb + 1 < chars.len() && chars[cb + 1] == '(' {
                    if let Some(close_paren) = chars[cb + 2..].iter().position(|&c| c == ')') {
                        let cp = cb + 2 + close_paren;
                        for &c in &chars[i + 1..cb] {
                            no_md_links.push(c);
                        }
                        i = cp + 1;
                        continue;
                    }
                }
            }
        }
        no_md_links.push(chars[i]);
        i += 1;
    }

    // 3. Filter out raw http(s):// / javascript: / file: tokens and tidy lines
    let mut lines: Vec<String> = Vec::new();
    for line in no_md_links.lines() {
        let cleaned_tokens: Vec<&str> = line
            .trim()
            .trim_start_matches(['#', '*', '-', '>', ' '])
            .split_whitespace()
            .filter(|tok| {
                let lower = tok.to_ascii_lowercase();
                !(lower.starts_with("http://")
                    || lower.starts_with("https://")
                    || lower.starts_with("javascript:")
                    || lower.starts_with("file://"))
            })
            .collect();
        let joined = cleaned_tokens.join(" ").replace(['`', '*', '_'], "");
        let trimmed = joined.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed.to_string());
        }
    }

    if lines.is_empty() {
        return None;
    }

    let combined = lines.join("\n");
    let count = combined.chars().count();
    if count <= MAX_NOTES_CHARS {
        Some(combined)
    } else {
        let truncated: String = combined.chars().take(MAX_NOTES_CHARS).collect();
        Some(format!("{}…", truncated.trim_end()))
    }
}

// ---------------------------------------------------------------------------
// Traits for clock, persistence, and network fetcher (offline testable)
// ---------------------------------------------------------------------------

pub trait Clock: Send + Sync {
    fn now_secs(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
    }
}

pub trait UpdatePrefsStore: Send + Sync {
    fn load(&self) -> BoxFuture<'_, Result<UpdatePrefsLoad, SonoraError>>;
    fn save(&self, prefs: &UpdatePreferences, now: i64) -> BoxFuture<'_, Result<(), SonoraError>>;
}

pub struct DbUpdatePrefsStore {
    db: Database,
}

impl DbUpdatePrefsStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

impl UpdatePrefsStore for DbUpdatePrefsStore {
    fn load(&self) -> BoxFuture<'_, Result<UpdatePrefsLoad, SonoraError>> {
        Box::pin(async move { self.db.get_update_preferences().await })
    }

    fn save(&self, prefs: &UpdatePreferences, now: i64) -> BoxFuture<'_, Result<(), SonoraError>> {
        let prefs = prefs.clone();
        Box::pin(async move { self.db.save_update_preferences(&prefs, now).await })
    }
}

#[derive(Debug, Clone)]
pub enum FetchError {
    Offline(String),
    Timeout(String),
    RateLimited {
        retry_after_secs: Option<i64>,
        message: String,
    },
    NoRelease(String),
    ServerError(String),
    InvalidPayload(String),
    PayloadTooLarge(String),
    Network(String),
}

impl FetchError {
    pub fn kind(&self) -> UpdateErrorKind {
        match self {
            Self::Offline(_) => UpdateErrorKind::Offline,
            Self::Timeout(_) => UpdateErrorKind::Timeout,
            Self::RateLimited { .. } => UpdateErrorKind::RateLimited,
            Self::NoRelease(_) => UpdateErrorKind::NoRelease,
            Self::ServerError(_) => UpdateErrorKind::ServerError,
            Self::InvalidPayload(_) => UpdateErrorKind::InvalidPayload,
            Self::PayloadTooLarge(_) => UpdateErrorKind::PayloadTooLarge,
            Self::Network(_) => UpdateErrorKind::Network,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Offline(m)
            | Self::Timeout(m)
            | Self::RateLimited { message: m, .. }
            | Self::NoRelease(m)
            | Self::ServerError(m)
            | Self::InvalidPayload(m)
            | Self::PayloadTooLarge(m)
            | Self::Network(m) => m,
        }
    }

    pub fn retry_after_secs(&self) -> Option<i64> {
        match self {
            Self::RateLimited {
                retry_after_secs, ..
            } => *retry_after_secs,
            _ => None,
        }
    }
}

pub trait ReleaseFetcher: Send + Sync {
    fn fetch_latest(&self) -> BoxFuture<'_, Result<GithubReleasePayload, FetchError>>;
}

pub struct GithubReleaseFetcher {
    client: reqwest::Client,
    endpoint: String,
    max_bytes: usize,
}

impl GithubReleaseFetcher {
    pub fn new(current_version: &str) -> Result<Self, SonoraError> {
        Self::with_endpoint(
            current_version,
            OFFICIAL_RELEASES_API_URL.to_string(),
            Duration::from_secs(12),
            MAX_RELEASE_RESPONSE_BYTES,
        )
    }

    pub fn with_endpoint(
        current_version: &str,
        endpoint: String,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Self, SonoraError> {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(format!("Sonora/{current_version}"))
            .build()
            .map_err(|e| {
                SonoraError::Internal(format!("failed to build update http client: {e}"))
            })?;
        Ok(Self {
            client,
            endpoint,
            max_bytes,
        })
    }
}

fn parse_retry_after_secs(headers: &reqwest::header::HeaderMap, now_secs: i64) -> Option<i64> {
    if let Some(val) = headers.get(reqwest::header::RETRY_AFTER) {
        if let Ok(s) = val.to_str() {
            if let Ok(secs) = s.trim().parse::<i64>() {
                return Some(secs.clamp(60, 24 * 60 * 60));
            }
        }
    }
    if let Some(val) = headers.get("x-ratelimit-reset") {
        if let Ok(s) = val.to_str() {
            if let Ok(reset_ts) = s.trim().parse::<i64>() {
                let delta = reset_ts.saturating_sub(now_secs);
                if delta > 0 {
                    return Some(delta.clamp(60, 24 * 60 * 60));
                }
            }
        }
    }
    None
}

impl ReleaseFetcher for GithubReleaseFetcher {
    fn fetch_latest(&self) -> BoxFuture<'_, Result<GithubReleasePayload, FetchError>> {
        Box::pin(async move {
            let mut resp = self
                .client
                .get(&self.endpoint)
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .send()
                .await
                .map_err(|e| {
                    if e.is_timeout() {
                        FetchError::Timeout("检查更新超时，请稍后重试".into())
                    } else if e.is_connect() {
                        FetchError::Offline("当前无法连接到更新服务器，请检查网络".into())
                    } else {
                        FetchError::Network(format!("检查更新请求失败：{e}"))
                    }
                })?;

            let status = resp.status();
            let now = SystemClock.now_secs();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Err(FetchError::NoRelease("当前尚无已发布的正式版本".into()));
            }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS
                || (status == reqwest::StatusCode::FORBIDDEN
                    && resp
                        .headers()
                        .get("x-ratelimit-remaining")
                        .and_then(|v| v.to_str().ok())
                        == Some("0"))
            {
                let retry_after_secs = parse_retry_after_secs(resp.headers(), now);
                return Err(FetchError::RateLimited {
                    retry_after_secs,
                    message: "更新查询触发频控，请稍后再试".into(),
                });
            }
            if status.is_redirection() {
                return Err(FetchError::InvalidPayload(
                    "更新接口返回未授权重定向，已中止".into(),
                ));
            }
            if status.is_server_error() {
                return Err(FetchError::ServerError(format!(
                    "更新服务器暂时不可用 (HTTP {})",
                    status.as_u16()
                )));
            }
            if !status.is_success() {
                return Err(FetchError::Network(format!(
                    "更新服务器返回异常状态 (HTTP {})",
                    status.as_u16()
                )));
            }

            if let Some(len) = resp.content_length() {
                if len as usize > self.max_bytes {
                    return Err(FetchError::PayloadTooLarge(
                        "更新响应体积超出安全上限".into(),
                    ));
                }
            }

            let mut body = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| {
                if e.is_timeout() {
                    FetchError::Timeout("读取更新响应超时".into())
                } else {
                    FetchError::Network(format!("读取更新响应失败：{e}"))
                }
            })? {
                if body.len().saturating_add(chunk.len()) > self.max_bytes {
                    return Err(FetchError::PayloadTooLarge(
                        "更新响应体积超出安全上限".into(),
                    ));
                }
                body.extend_from_slice(&chunk);
            }

            serde_json::from_slice::<GithubReleasePayload>(&body)
                .map_err(|_| FetchError::InvalidPayload("更新接口返回的数据格式无效".into()))
        })
    }
}

// ---------------------------------------------------------------------------
// UpdateService: state machine, single scheduler, coalesced & cancellable checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckTrigger {
    Auto,
    Manual,
}

struct InFlightCheck {
    id: u64,
    has_manual: bool,
    cancel_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<Option<UpdateStatusSnapshot>>,
}

struct InternalState {
    prefs: UpdatePreferences,
    snapshot: UpdateStatusSnapshot,
    preferences_corrupted: bool,
    auto_epoch: u64,
    next_flight_id: u64,
    in_flight: Option<InFlightCheck>,
    startup_delay_done: bool,
    prefs_dirty: bool,
}

fn encode_snoozed_prompt(version: &str, remind_after: i64) -> String {
    format!("{version}@{remind_after}")
}

fn is_prompt_snoozed(
    stored: Option<&str>,
    latest_version: &str,
    now: i64,
    max_snooze_secs: i64,
) -> bool {
    let Some(raw) = stored else {
        return false;
    };
    let Some((ver, ts_str)) = raw.rsplit_once('@') else {
        // Legacy version-only marker without expiry must not silence reminders forever.
        return false;
    };
    if ver != latest_version {
        return false;
    }
    let Ok(remind_after) = ts_str.parse::<i64>() else {
        return false;
    };
    let remaining = remind_after.saturating_sub(now);
    remaining > 0 && remaining <= max_snooze_secs
}

fn normalize_clock_rollback_locked(
    guard: &mut InternalState,
    now: i64,
    interval: i64,
    error_backoff_secs: i64,
) -> bool {
    let max_backoff = interval.max(error_backoff_secs);
    let mut mutated = false;

    if let Some(last_attempt) = guard.prefs.last_attempt_at {
        if last_attempt > now {
            guard.prefs.last_attempt_at = None;
            guard.snapshot.last_attempt_at = None;
            mutated = true;
        }
    }

    if let Some(last_ok) = guard.prefs.last_success_at {
        if last_ok > now {
            // System clock rolled backwards past last_success_at: clear the future timestamp and
            // anchor a single bounded wait at `now` so countdown progresses instead of deferring
            // forever across sleep slices or app restarts.
            guard.prefs.last_success_at = None;
            guard.snapshot.last_success_at = None;
            let target = now.saturating_add(interval);
            let max_allowed = now.saturating_add(max_backoff);
            let next_backoff = match guard.prefs.backoff_until {
                Some(existing) if existing > now && existing <= max_allowed => existing.max(target),
                _ => target,
            };
            guard.prefs.backoff_until = Some(next_backoff);
            mutated = true;
        }
    }

    if let Some(backoff_until) = guard.prefs.backoff_until {
        let max_allowed = now.saturating_add(max_backoff);
        if backoff_until > max_allowed {
            // System clock rolled backwards while in backoff: clamp deadline to one bounded window
            // from `now` so it counts down and eventually runs.
            guard.prefs.backoff_until = Some(max_allowed);
            mutated = true;
        }
    }

    if let Some(ref raw_snooze) = guard.prefs.last_notified_version {
        if let Some((_, ts_str)) = raw_snooze.rsplit_once('@') {
            if let Ok(remind_after) = ts_str.parse::<i64>() {
                if remind_after.saturating_sub(now) > interval {
                    guard.prefs.last_notified_version = None;
                    mutated = true;
                }
            }
        }
    }

    mutated
}

#[derive(Clone)]
pub struct UpdateService {
    inner: Arc<UpdateServiceInner>,
}

struct UpdateServiceInner {
    current_version: String,
    initial_delay: Duration,
    check_interval_secs: i64,
    error_backoff_secs: i64,
    clock: Arc<dyn Clock>,
    store: Arc<dyn UpdatePrefsStore>,
    fetcher: Arc<dyn ReleaseFetcher>,
    sync_tx: broadcast::Sender<SyncEvent>,
    persist_lock: tokio::sync::Mutex<()>,
    state: Mutex<InternalState>,
    scheduler_started: AtomicBool,
    scheduler_wake: Notify,
}

impl UpdateService {
    pub async fn new_production(
        db: Database,
        sync_tx: broadcast::Sender<SyncEvent>,
    ) -> Result<Self, SonoraError> {
        let current_version = env!("CARGO_PKG_VERSION").to_string();
        let fetcher = Arc::new(GithubReleaseFetcher::new(&current_version)?);
        let store = Arc::new(DbUpdatePrefsStore::new(db));
        let clock = Arc::new(SystemClock);
        Ok(Self::with_dependencies(
            current_version,
            Duration::from_secs(DEFAULT_INITIAL_DELAY_SECS),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            store,
            fetcher,
            sync_tx,
        )
        .await)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn with_dependencies(
        current_version: String,
        initial_delay: Duration,
        check_interval_secs: i64,
        error_backoff_secs: i64,
        clock: Arc<dyn Clock>,
        store: Arc<dyn UpdatePrefsStore>,
        fetcher: Arc<dyn ReleaseFetcher>,
        sync_tx: broadcast::Sender<SyncEvent>,
    ) -> Self {
        let (prefs, corrupted, init_status, init_error_kind, init_error_msg) =
            match store.load().await {
                Ok(UpdatePrefsLoad::Missing) => (
                    UpdatePreferences::default(),
                    false,
                    UpdateCheckStatus::Idle,
                    None,
                    None,
                ),
                Ok(UpdatePrefsLoad::Present(p)) => (p, false, UpdateCheckStatus::Idle, None, None),
                Ok(UpdatePrefsLoad::Corrupted(reason)) => {
                    warn!(
                    "update_preferences corrupted ({reason}); conservatively pausing auto checks"
                );
                    (
                        UpdatePreferences {
                            enabled: false,
                            ..Default::default()
                        },
                        true,
                        UpdateCheckStatus::Error,
                        Some(UpdateErrorKind::StorageCorrupted),
                        Some("更新设置读取异常，已自动暂停后台检查，可重新开启恢复".into()),
                    )
                }
                Err(e) => {
                    warn!(
                    "failed to load update_preferences ({e}); conservatively pausing auto checks"
                );
                    (
                        UpdatePreferences {
                            enabled: false,
                            ..Default::default()
                        },
                        true,
                        UpdateCheckStatus::Error,
                        Some(UpdateErrorKind::StorageCorrupted),
                        Some("无法读取更新设置，已安全暂停自动检查".into()),
                    )
                }
            };

        let snapshot = UpdateStatusSnapshot {
            enabled: prefs.enabled,
            current_version: current_version.clone(),
            status: init_status,
            latest_version: None,
            notes: None,
            last_success_at: prefs.last_success_at,
            last_attempt_at: prefs.last_attempt_at,
            error_kind: init_error_kind,
            error_message: init_error_msg,
            should_prompt: false,
            preferences_corrupted: corrupted,
            release_page_url: OFFICIAL_RELEASES_PAGE_URL.to_string(),
        };

        Self {
            inner: Arc::new(UpdateServiceInner {
                current_version,
                initial_delay,
                check_interval_secs: check_interval_secs.max(1),
                error_backoff_secs: error_backoff_secs.max(1),
                clock,
                store,
                fetcher,
                sync_tx,
                persist_lock: tokio::sync::Mutex::new(()),
                state: Mutex::new(InternalState {
                    prefs,
                    snapshot,
                    preferences_corrupted: corrupted,
                    auto_epoch: 0,
                    next_flight_id: 1,
                    in_flight: None,
                    startup_delay_done: false,
                    prefs_dirty: false,
                }),
                scheduler_started: AtomicBool::new(false),
                scheduler_wake: Notify::new(),
            }),
        }
    }

    /// Starts the single background scheduler once for the host process.
    pub fn start_scheduler(&self) {
        if self
            .inner
            .scheduler_started
            .swap(true, AtomicOrdering::AcqRel)
        {
            return;
        }
        let svc = self.clone();
        tauri::async_runtime::spawn(async move {
            svc.scheduler_loop().await;
        });
    }

    pub fn get_status(&self) -> UpdateStatusSnapshot {
        self.inner
            .state
            .lock()
            .expect("update state lock poisoned")
            .snapshot
            .clone()
    }

    pub async fn set_enabled(&self, enabled: bool) -> Result<UpdateStatusSnapshot, SonoraError> {
        let _persist_guard = self.inner.persist_lock.lock().await;
        let now = self.inner.clock.now_secs();
        let next_prefs = {
            let guard = self.inner.state.lock().expect("update state lock poisoned");
            let mut p = guard.prefs.clone();
            p.enabled = enabled;
            if enabled {
                p.backoff_until = None;
            }
            p
        };

        // Persist BEFORE mutating in-memory state so failures leave state consistent for UI rollback.
        self.inner.store.save(&next_prefs, now).await?;

        let snap = {
            let mut guard = self.inner.state.lock().expect("update state lock poisoned");
            guard.prefs = next_prefs;
            guard.prefs_dirty = false;
            guard.preferences_corrupted = false;
            guard.snapshot.enabled = enabled;
            guard.snapshot.preferences_corrupted = false;

            if !enabled {
                guard.auto_epoch = guard.auto_epoch.wrapping_add(1);
                guard.snapshot.should_prompt = false;
                let cancel_auto = guard
                    .in_flight
                    .as_ref()
                    .is_some_and(|flight| !flight.has_manual);
                if cancel_auto {
                    if let Some(flight) = guard.in_flight.take() {
                        let _ = flight.cancel_tx.send(true);
                    }
                    if guard.snapshot.status == UpdateCheckStatus::Checking {
                        guard.snapshot.status = UpdateCheckStatus::Idle;
                    }
                    guard.snapshot.error_kind = None;
                    guard.snapshot.error_message = None;
                }
            } else {
                guard.startup_delay_done = true;
                if guard.snapshot.error_kind == Some(UpdateErrorKind::StorageCorrupted) {
                    guard.snapshot.status = UpdateCheckStatus::Idle;
                    guard.snapshot.error_kind = None;
                    guard.snapshot.error_message = None;
                }
            }

            let snap = guard.snapshot.clone();
            self.emit_changed(&snap);
            snap
        };

        self.inner.scheduler_wake.notify_one();
        Ok(snap)
    }

    pub async fn dismiss_prompt(&self) -> Result<UpdateStatusSnapshot, SonoraError> {
        let _persist_guard = self.inner.persist_lock.lock().await;
        let now = self.inner.clock.now_secs();
        let interval = self.inner.check_interval_secs;
        let min_snooze = (interval / 2).max(1);
        let next_prefs = {
            let guard = self.inner.state.lock().expect("update state lock poisoned");
            let mut p = guard.prefs.clone();
            if let Some(ref latest) = guard.snapshot.latest_version {
                let default_remind_after = now.saturating_add(interval);
                let remind_after = match guard.prefs.last_success_at {
                    Some(last_ok) if last_ok <= now => {
                        let next_auto = last_ok.saturating_add(interval);
                        if next_auto.saturating_sub(now) >= min_snooze {
                            next_auto
                        } else {
                            default_remind_after
                        }
                    }
                    _ => default_remind_after,
                };
                p.last_notified_version = Some(encode_snoozed_prompt(latest, remind_after));
            }
            p
        };

        self.inner.store.save(&next_prefs, now).await?;

        let snap = {
            let mut guard = self.inner.state.lock().expect("update state lock poisoned");
            guard.prefs = next_prefs;
            guard.prefs_dirty = false;
            guard.snapshot.should_prompt = false;
            let snap = guard.snapshot.clone();
            self.emit_changed(&snap);
            snap
        };
        Ok(snap)
    }

    pub async fn check_now(&self) -> UpdateStatusSnapshot {
        self.run_check(CheckTrigger::Manual).await
    }

    pub fn open_release_page() -> Result<String, SonoraError> {
        let url = OFFICIAL_RELEASES_PAGE_URL;
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler", url])
                .spawn()
                .map_err(|e| SonoraError::Internal(format!("无法打开发布页: {e}")))?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(url)
                .spawn()
                .map_err(|e| SonoraError::Internal(format!("无法打开发布页: {e}")))?;
        }
        #[cfg(target_os = "linux")]
        {
            std::process::Command::new("xdg-open")
                .arg(url)
                .spawn()
                .map_err(|e| SonoraError::Internal(format!("无法打开发布页: {e}")))?;
        }
        Ok(url.to_string())
    }

    /// Computes how many seconds until the next automatic check is due, or `None` if disabled.
    pub fn compute_next_auto_wait_secs(&self, now: i64) -> Option<u64> {
        let mut guard = self.inner.state.lock().expect("update state lock poisoned");
        if !guard.prefs.enabled {
            return None;
        }
        let interval = self.inner.check_interval_secs;
        if normalize_clock_rollback_locked(&mut guard, now, interval, self.inner.error_backoff_secs)
        {
            guard.prefs_dirty = true;
        }
        let mut wait_secs: i64 = 0;

        if let Some(last_ok) = guard.prefs.last_success_at {
            let elapsed = now.saturating_sub(last_ok);
            if elapsed < interval {
                wait_secs = wait_secs.max(interval - elapsed);
            }
        }

        if let Some(backoff_until) = guard.prefs.backoff_until {
            let rem = backoff_until.saturating_sub(now);
            if rem > 0 {
                wait_secs = wait_secs.max(rem);
            }
        }

        Some(wait_secs.max(0) as u64)
    }

    async fn flush_dirty_prefs_if_needed(&self) {
        let needs_flush = {
            let guard = self.inner.state.lock().expect("update state lock poisoned");
            guard.prefs_dirty && !guard.preferences_corrupted
        };
        if !needs_flush {
            return;
        }
        let _persist_guard = self.inner.persist_lock.lock().await;
        let to_save = {
            let mut guard = self.inner.state.lock().expect("update state lock poisoned");
            if guard.prefs_dirty && !guard.preferences_corrupted {
                guard.prefs_dirty = false;
                Some((guard.prefs.clone(), self.inner.clock.now_secs()))
            } else {
                guard.prefs_dirty = false;
                None
            }
        };
        if let Some((prefs, now)) = to_save {
            if let Err(e) = self.inner.store.save(&prefs, now).await {
                warn!("failed to persist normalized update clock state: {e}");
            }
        }
    }

    async fn scheduler_loop(&self) {
        loop {
            let (enabled, need_startup_delay) = {
                let guard = self.inner.state.lock().expect("update state lock poisoned");
                (guard.prefs.enabled, !guard.startup_delay_done)
            };

            if !enabled {
                self.inner.scheduler_wake.notified().await;
                continue;
            }

            if need_startup_delay && !self.inner.initial_delay.is_zero() {
                tokio::select! {
                    _ = tokio::time::sleep(self.inner.initial_delay) => {
                        let mut guard = self.inner.state.lock().expect("update state lock poisoned");
                        guard.startup_delay_done = true;
                    }
                    _ = self.inner.scheduler_wake.notified() => {
                        continue;
                    }
                }
            } else if need_startup_delay {
                let mut guard = self.inner.state.lock().expect("update state lock poisoned");
                guard.startup_delay_done = true;
            }

            let now = self.inner.clock.now_secs();
            let Some(wait_secs) = self.compute_next_auto_wait_secs(now) else {
                continue;
            };
            self.flush_dirty_prefs_if_needed().await;

            if wait_secs > 0 {
                // Cap individual sleep slices so OS sleep/wake across days re-evaluates wall clock promptly.
                let slice = Duration::from_secs(wait_secs.min(SCHEDULER_MAX_SLEEP_SECS));
                tokio::select! {
                    _ = tokio::time::sleep(slice) => {}
                    _ = self.inner.scheduler_wake.notified() => {}
                }
                continue;
            }

            let _ = self.run_check(CheckTrigger::Auto).await;
        }
    }

    async fn run_check(&self, trigger: CheckTrigger) -> UpdateStatusSnapshot {
        // Coalesce concurrent requests or launch a new in-flight check.
        enum Action {
            Skip(UpdateStatusSnapshot),
            Join(watch::Receiver<Option<UpdateStatusSnapshot>>),
            Launch {
                flight_id: u64,
                epoch: u64,
                cancel_rx: watch::Receiver<bool>,
                done_tx: watch::Sender<Option<UpdateStatusSnapshot>>,
            },
        }

        let action = {
            let mut guard = self.inner.state.lock().expect("update state lock poisoned");
            if trigger == CheckTrigger::Auto && !guard.prefs.enabled {
                Action::Skip(guard.snapshot.clone())
            } else if let Some(ref mut flight) = guard.in_flight {
                if trigger == CheckTrigger::Manual {
                    flight.has_manual = true;
                }
                Action::Join(flight.done_rx.clone())
            } else {
                let (cancel_tx, cancel_rx) = watch::channel(false);
                let (done_tx, done_rx) = watch::channel(None);
                let epoch = guard.auto_epoch;
                let flight_id = guard.next_flight_id;
                guard.next_flight_id = guard.next_flight_id.wrapping_add(1);
                guard.in_flight = Some(InFlightCheck {
                    id: flight_id,
                    has_manual: trigger == CheckTrigger::Manual,
                    cancel_tx,
                    done_rx,
                });
                guard.snapshot.status = UpdateCheckStatus::Checking;
                guard.snapshot.error_kind = None;
                guard.snapshot.error_message = None;
                let snap = guard.snapshot.clone();
                self.emit_changed(&snap);
                Action::Launch {
                    flight_id,
                    epoch,
                    cancel_rx,
                    done_tx,
                }
            }
        };

        match action {
            Action::Skip(snap) => snap,
            Action::Join(mut done_rx) => loop {
                if let Some(snap) = done_rx.borrow().clone() {
                    return snap;
                }
                if done_rx.changed().await.is_err() {
                    return self.get_status();
                }
            },
            Action::Launch {
                flight_id,
                epoch,
                mut cancel_rx,
                done_tx,
            } => {
                let fetch_res = tokio::select! {
                    res = self.inner.fetcher.fetch_latest() => Some(res),
                    _ = async {
                        loop {
                            if *cancel_rx.borrow() {
                                break;
                            }
                            if cancel_rx.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                        }
                    } => None,
                };

                // Serialize completion against set_enabled / dismiss_prompt so stale check writes
                // can never overwrite a disable toggle or emit out-of-order status events.
                let _persist_guard = self.inner.persist_lock.lock().await;
                let now = self.inner.clock.now_secs();
                let (final_snap, prefs_to_save) = {
                    let mut guard = self.inner.state.lock().expect("update state lock poisoned");
                    let is_current_flight =
                        guard.in_flight.as_ref().is_some_and(|f| f.id == flight_id);
                    let had_manual = if is_current_flight {
                        guard.in_flight.take().is_some_and(|f| f.has_manual)
                    } else {
                        false
                    };

                    // If detached/cancelled or auto-disabled while in-flight without a manual waiter,
                    // silently discard without mutating newer state, writing prefs, or emitting stale events.
                    let stale_or_cancelled = !is_current_flight
                        || fetch_res.is_none()
                        || (!had_manual && (!guard.prefs.enabled || guard.auto_epoch != epoch));

                    if stale_or_cancelled {
                        if is_current_flight {
                            let mut changed = false;
                            if guard.snapshot.should_prompt {
                                guard.snapshot.should_prompt = false;
                                changed = true;
                            }
                            if guard.snapshot.status == UpdateCheckStatus::Checking {
                                guard.snapshot.status = UpdateCheckStatus::Idle;
                                changed = true;
                            }
                            if changed {
                                let snap = guard.snapshot.clone();
                                self.emit_changed(&snap);
                            }
                        }
                        (guard.snapshot.clone(), None)
                    } else if let Some(res) = fetch_res {
                        guard.prefs.last_attempt_at = Some(now);
                        guard.snapshot.last_attempt_at = Some(now);

                        match res {
                            Ok(payload) => {
                                match evaluate_release(&self.inner.current_version, &payload) {
                                    EvaluatedRelease::Available {
                                        latest_version,
                                        notes,
                                    } => {
                                        guard.prefs.last_success_at = Some(now);
                                        guard.prefs.backoff_until = None;
                                        let snoozed = is_prompt_snoozed(
                                            guard.prefs.last_notified_version.as_deref(),
                                            &latest_version,
                                            now,
                                            self.inner.check_interval_secs,
                                        );
                                        if !snoozed {
                                            guard.prefs.last_notified_version = None;
                                        }
                                        guard.snapshot.status = UpdateCheckStatus::Available;
                                        guard.snapshot.latest_version = Some(latest_version);
                                        guard.snapshot.notes = notes;
                                        guard.snapshot.last_success_at = Some(now);
                                        guard.snapshot.error_kind = None;
                                        guard.snapshot.error_message = None;
                                        // Prompt proactively when auto-check is enabled and not snoozed.
                                        guard.snapshot.should_prompt =
                                            guard.prefs.enabled && !snoozed;
                                        info!(
                                            "Sonora update available: {} -> {:?}",
                                            self.inner.current_version,
                                            guard.snapshot.latest_version
                                        );
                                    }
                                    EvaluatedRelease::Current { latest_version } => {
                                        guard.prefs.last_success_at = Some(now);
                                        guard.prefs.backoff_until = None;
                                        guard.prefs.last_notified_version = None;
                                        guard.snapshot.status = UpdateCheckStatus::Current;
                                        guard.snapshot.latest_version = Some(latest_version);
                                        guard.snapshot.notes = None;
                                        guard.snapshot.last_success_at = Some(now);
                                        guard.snapshot.error_kind = None;
                                        guard.snapshot.error_message = None;
                                        guard.snapshot.should_prompt = false;
                                    }
                                    EvaluatedRelease::Unavailable {
                                        error_kind,
                                        message,
                                    } => {
                                        guard.prefs.backoff_until =
                                            Some(now.saturating_add(self.inner.error_backoff_secs));
                                        guard.snapshot.status = UpdateCheckStatus::Unavailable;
                                        guard.snapshot.latest_version = None;
                                        guard.snapshot.notes = None;
                                        guard.snapshot.error_kind = Some(error_kind);
                                        guard.snapshot.error_message = Some(message);
                                        guard.snapshot.should_prompt = false;
                                    }
                                }
                            }
                            Err(err) => {
                                let backoff = err
                                    .retry_after_secs()
                                    .unwrap_or(self.inner.error_backoff_secs)
                                    .max(self.inner.error_backoff_secs);
                                guard.prefs.backoff_until = Some(now.saturating_add(backoff));
                                guard.snapshot.status = match err {
                                    FetchError::NoRelease(_) => UpdateCheckStatus::Unavailable,
                                    _ => UpdateCheckStatus::Error,
                                };
                                guard.snapshot.error_kind = Some(err.kind());
                                guard.snapshot.error_message = Some(err.message().to_string());
                                guard.snapshot.should_prompt = false;
                            }
                        }

                        guard.prefs_dirty = false;
                        let snap = guard.snapshot.clone();
                        self.emit_changed(&snap);
                        let prefs_clone = if guard.preferences_corrupted {
                            None
                        } else {
                            Some(guard.prefs.clone())
                        };
                        (snap, prefs_clone)
                    } else {
                        (guard.snapshot.clone(), None)
                    }
                };

                if let Some(prefs) = prefs_to_save {
                    if let Err(e) = self.inner.store.save(&prefs, now).await {
                        warn!("failed to persist update check timestamp: {e}");
                    }
                }

                let _ = done_tx.send(Some(final_snap.clone()));
                final_snap
            }
        }
    }

    fn emit_changed(&self, snap: &UpdateStatusSnapshot) {
        let _ = self.inner.sync_tx.send(SyncEvent::UpdateChanged {
            status: snap.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, AtomicUsize};

    struct FakeClock {
        now: AtomicI64,
    }

    impl FakeClock {
        fn new(t: i64) -> Self {
            Self {
                now: AtomicI64::new(t),
            }
        }
        fn set(&self, t: i64) {
            self.now.store(t, AtomicOrdering::SeqCst);
        }
        fn advance(&self, delta: i64) {
            self.now.fetch_add(delta, AtomicOrdering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now_secs(&self) -> i64 {
            self.now.load(AtomicOrdering::SeqCst)
        }
    }

    struct MemPrefsStore {
        data: Mutex<Result<UpdatePrefsLoad, String>>,
        fail_saves: AtomicBool,
    }

    impl MemPrefsStore {
        fn missing() -> Self {
            Self {
                data: Mutex::new(Ok(UpdatePrefsLoad::Missing)),
                fail_saves: AtomicBool::new(false),
            }
        }
        fn with_prefs(p: UpdatePreferences) -> Self {
            Self {
                data: Mutex::new(Ok(UpdatePrefsLoad::Present(p))),
                fail_saves: AtomicBool::new(false),
            }
        }
        fn corrupted() -> Self {
            Self {
                data: Mutex::new(Ok(UpdatePrefsLoad::Corrupted("bad json".into()))),
                fail_saves: AtomicBool::new(false),
            }
        }
    }

    impl UpdatePrefsStore for MemPrefsStore {
        fn load(&self) -> BoxFuture<'_, Result<UpdatePrefsLoad, SonoraError>> {
            let res = self.data.lock().unwrap().clone();
            Box::pin(async move { res.map_err(SonoraError::Database) })
        }
        fn save(
            &self,
            prefs: &UpdatePreferences,
            _now: i64,
        ) -> BoxFuture<'_, Result<(), SonoraError>> {
            let prefs = prefs.clone();
            Box::pin(async move {
                if self.fail_saves.load(AtomicOrdering::SeqCst) {
                    return Err(SonoraError::Database("disk read-only".into()));
                }
                *self.data.lock().unwrap() = Ok(UpdatePrefsLoad::Present(prefs));
                Ok(())
            })
        }
    }

    struct MockFetcher {
        calls: AtomicUsize,
        delay: Duration,
        response: Mutex<Result<GithubReleasePayload, FetchError>>,
    }

    impl MockFetcher {
        fn new(response: Result<GithubReleasePayload, FetchError>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                delay: Duration::from_millis(0),
                response: Mutex::new(response),
            }
        }
        fn with_delay(mut self, delay: Duration) -> Self {
            self.delay = delay;
            self
        }
        fn call_count(&self) -> usize {
            self.calls.load(AtomicOrdering::SeqCst)
        }
    }

    impl ReleaseFetcher for MockFetcher {
        fn fetch_latest(&self) -> BoxFuture<'_, Result<GithubReleasePayload, FetchError>> {
            self.calls.fetch_add(1, AtomicOrdering::SeqCst);
            let delay = self.delay;
            let res = self.response.lock().unwrap().clone();
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                res
            })
        }
    }

    #[test]
    fn semver_numeric_comparison_and_build_metadata() {
        assert!(SemVer::parse("v0.10.0").unwrap() > SemVer::parse("0.9.9").unwrap());
        assert_eq!(
            SemVer::parse("v1.2.3+build.1")
                .unwrap()
                .cmp(&SemVer::parse("1.2.3+build.99").unwrap()),
            Ordering::Equal
        );
        assert!(SemVer::parse("v1.2.3-beta.1").unwrap().is_prerelease);
        assert!(SemVer::parse("v01.2.3").is_err());
        assert!(SemVer::parse("latest").is_err());
        assert!(SemVer::parse("v1.2").is_err());
        assert!(SemVer::parse("vv1.2.3").is_err());
    }

    #[test]
    fn evaluate_release_handles_upgrade_same_downgrade_draft_prerelease_bad_tag() {
        // 0.9.9 -> v0.10.0 available
        let up = evaluate_release(
            "0.9.9",
            &GithubReleasePayload {
                tag_name: "v0.10.0".into(),
                draft: false,
                prerelease: false,
                body: Some("## Fixes\n<script>alert(1)</script> [Click](https://evil.test) https://bad.test/a\n- Better audio".into()),
            },
        );
        match up {
            EvaluatedRelease::Available {
                latest_version,
                notes,
            } => {
                assert_eq!(latest_version, "0.10.0");
                let text = notes.unwrap();
                assert!(!text.contains("<script>"));
                assert!(!text.contains("https://"));
                assert!(text.contains("Better audio"));
            }
            other => panic!("expected Available, got {other:?}"),
        }

        // Same version with build metadata -> Current
        let same = evaluate_release(
            "0.10.0",
            &GithubReleasePayload {
                tag_name: "v0.10.0+20261227".into(),
                draft: false,
                prerelease: false,
                body: None,
            },
        );
        assert!(matches!(same, EvaluatedRelease::Current { .. }));

        // Downgrade -> Current (no upgrade prompt)
        let down = evaluate_release(
            "0.10.0",
            &GithubReleasePayload {
                tag_name: "v0.9.9".into(),
                draft: false,
                prerelease: false,
                body: None,
            },
        );
        assert!(matches!(down, EvaluatedRelease::Current { .. }));

        // Draft / prerelease / prerelease tag / bad tag -> Unavailable (NOT Current!)
        for payload in [
            GithubReleasePayload {
                tag_name: "v0.11.0".into(),
                draft: true,
                prerelease: false,
                body: None,
            },
            GithubReleasePayload {
                tag_name: "v0.11.0".into(),
                draft: false,
                prerelease: true,
                body: None,
            },
            GithubReleasePayload {
                tag_name: "v0.11.0-rc.1".into(),
                draft: false,
                prerelease: false,
                body: None,
            },
            GithubReleasePayload {
                tag_name: "nightly-2026".into(),
                draft: false,
                prerelease: false,
                body: None,
            },
        ] {
            assert!(
                matches!(
                    evaluate_release("0.10.0", &payload),
                    EvaluatedRelease::Unavailable { .. }
                ),
                "expected Unavailable for {payload:?}"
            );
        }
    }

    #[tokio::test]
    async fn fresh_install_enabled_by_default_and_triggers_once_within_24h() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::missing());
        let fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            body: Some("New release".into()),
        })));

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(10),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher.clone(),
            sync_tx.clone(),
        )
        .await;

        assert!(svc.get_status().enabled);
        svc.start_scheduler();
        // Calling start_scheduler again must NOT create a second scheduler.
        svc.start_scheduler();

        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(fetcher.call_count(), 1);
        let snap = svc.get_status();
        assert_eq!(snap.status, UpdateCheckStatus::Available);
        assert_eq!(snap.latest_version.as_deref(), Some("0.2.0"));
        assert!(snap.should_prompt);
        assert_eq!(snap.release_page_url, OFFICIAL_RELEASES_PAGE_URL);

        // Dismiss prompt -> should_prompt false and persisted
        let dismissed = svc.dismiss_prompt().await.unwrap();
        assert!(!dismissed.should_prompt);

        // Simulate restart within 24h using the same store: 0 new auto checks
        clock.advance(3_600);
        let fetcher2 = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            body: None,
        })));
        let svc2 = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(5),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher2.clone(),
            sync_tx,
        )
        .await;
        svc2.start_scheduler();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(fetcher2.call_count(), 0);
        assert!(svc2.compute_next_auto_wait_secs(clock.now_secs()).unwrap() > 80_000);
    }

    #[tokio::test]
    async fn disabled_stays_off_and_manual_check_does_not_reenable() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::with_prefs(UpdatePreferences {
            enabled: false,
            ..Default::default()
        }));
        let fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            body: None,
        })));

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(5),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher.clone(),
            sync_tx,
        )
        .await;

        assert!(!svc.get_status().enabled);
        svc.start_scheduler();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(fetcher.call_count(), 0);

        // Manual check makes exactly 1 request and keeps enabled == false
        let manual = svc.check_now().await;
        assert_eq!(fetcher.call_count(), 1);
        assert!(!manual.enabled);
        assert_eq!(manual.status, UpdateCheckStatus::Available);
        assert!(!manual.should_prompt); // No unsolicited auto-banner when disabled

        // Verify persisted prefs remain disabled
        match store.load().await.unwrap() {
            UpdatePrefsLoad::Present(p) => assert!(!p.enabled),
            other => panic!("unexpected store state: {other:?}"),
        }
    }

    #[tokio::test]
    async fn disabling_while_in_flight_cancels_and_discards_auto_result() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::missing());
        let fetcher = Arc::new(
            MockFetcher::new(Ok(GithubReleasePayload {
                tag_name: "v0.9.0".into(),
                draft: false,
                prerelease: false,
                body: Some("Should be discarded".into()),
            }))
            .with_delay(Duration::from_millis(120)),
        );

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(5),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            store,
            fetcher.clone(),
            sync_tx,
        )
        .await;

        svc.start_scheduler();
        // Wait until auto request is in-flight
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(fetcher.call_count(), 1);

        // User disables auto update while request is in-flight
        let after_disable = svc.set_enabled(false).await.unwrap();
        assert!(!after_disable.enabled);
        assert!(!after_disable.should_prompt);

        // Wait past fetch completion time: stale result must NOT surface or prompt
        tokio::time::sleep(Duration::from_millis(160)).await;
        let final_snap = svc.get_status();
        assert!(!final_snap.enabled);
        assert!(!final_snap.should_prompt);
        assert_ne!(final_snap.status, UpdateCheckStatus::Available);
        assert_eq!(fetcher.call_count(), 1);
    }

    #[tokio::test]
    async fn manual_and_auto_checks_coalesce_and_manual_retains_result() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::missing());
        let fetcher = Arc::new(
            MockFetcher::new(Ok(GithubReleasePayload {
                tag_name: "v0.3.0".into(),
                draft: false,
                prerelease: false,
                body: None,
            }))
            .with_delay(Duration::from_millis(60)),
        );

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(5),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            store,
            fetcher.clone(),
            sync_tx,
        )
        .await;

        let (r1, r2) = tokio::join!(svc.check_now(), svc.check_now());
        assert_eq!(fetcher.call_count(), 1);
        assert_eq!(r1.status, UpdateCheckStatus::Available);
        assert_eq!(r2.status, UpdateCheckStatus::Available);
    }

    #[tokio::test]
    async fn error_handling_backoff_corrupted_prefs_rollback_and_clock_rollback() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));

        // 1. Corrupted preferences -> paused safely, recovery works
        let corrupt_store = Arc::new(MemPrefsStore::corrupted());
        let ok_fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.1.0".into(),
            draft: false,
            prerelease: false,
            body: None,
        })));
        let svc_corrupt = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(5),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            corrupt_store.clone(),
            ok_fetcher.clone(),
            sync_tx.clone(),
        )
        .await;
        let st = svc_corrupt.get_status();
        assert!(!st.enabled);
        assert!(st.preferences_corrupted);
        assert_eq!(st.error_kind, Some(UpdateErrorKind::StorageCorrupted));

        // Persistence failure keeps state unchanged for UI rollback
        corrupt_store.fail_saves.store(true, AtomicOrdering::SeqCst);
        assert!(svc_corrupt.set_enabled(true).await.is_err());
        assert!(!svc_corrupt.get_status().enabled);

        // Once writable, toggling recovers cleanly
        corrupt_store
            .fail_saves
            .store(false, AtomicOrdering::SeqCst);
        let recovered = svc_corrupt.set_enabled(true).await.unwrap();
        assert!(recovered.enabled);
        assert!(!recovered.preferences_corrupted);

        // 2. Rate limit error respects Retry-After backoff & 404 reports Unavailable (not Current)
        let store = Arc::new(MemPrefsStore::missing());
        let rl_fetcher = Arc::new(MockFetcher::new(Err(FetchError::RateLimited {
            retry_after_secs: Some(7200),
            message: "rate limited".into(),
        })));
        let svc_rl = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            rl_fetcher,
            sync_tx.clone(),
        )
        .await;
        let rl_snap = svc_rl.check_now().await;
        assert_eq!(rl_snap.status, UpdateCheckStatus::Error);
        assert_eq!(rl_snap.error_kind, Some(UpdateErrorKind::RateLimited));
        assert_eq!(
            svc_rl.compute_next_auto_wait_secs(clock.now_secs()),
            Some(7200)
        );

        // 404 -> Unavailable, NOT Current
        let not_found_fetcher =
            Arc::new(MockFetcher::new(Err(FetchError::NoRelease("404".into()))));
        let svc_404 = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            Arc::new(MemPrefsStore::missing()),
            not_found_fetcher,
            sync_tx.clone(),
        )
        .await;
        let snap_404 = svc_404.check_now().await;
        assert_eq!(snap_404.status, UpdateCheckStatus::Unavailable);
        assert_eq!(snap_404.error_kind, Some(UpdateErrorKind::NoRelease));

        // 3. System clock rollback does not panic or loop immediately
        let rollback_store = Arc::new(MemPrefsStore::with_prefs(UpdatePreferences {
            enabled: true,
            last_success_at: Some(1_800_000_000),
            ..Default::default()
        }));
        clock.set(1_700_000_000);
        let svc_rb = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            rollback_store,
            ok_fetcher,
            sync_tx,
        )
        .await;
        assert_eq!(
            svc_rb.compute_next_auto_wait_secs(clock.now_secs()),
            Some(DEFAULT_CHECK_INTERVAL_SECS as u64)
        );
    }

    #[tokio::test]
    async fn local_http_fetcher_enforces_size_limit_redirect_block_and_status_codes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn spawn_one_shot(raw_response: Vec<u8>) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut req_buf = [0u8; 1024];
                    let _ = sock.read(&mut req_buf).await;
                    let _ = sock.write_all(&raw_response).await;
                    let _ = sock.shutdown().await;
                }
            });
            format!("http://{addr}/releases/latest")
        }

        // Redirect 302 must be rejected
        let url_302 = spawn_one_shot(
            b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/redirect\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
        )
        .await;
        let f_302 =
            GithubReleaseFetcher::with_endpoint("0.1.0", url_302, Duration::from_secs(3), 1024)
                .unwrap();
        assert!(matches!(
            f_302.fetch_latest().await,
            Err(FetchError::InvalidPayload(_))
        ));

        // Oversized streaming body must be rejected
        let big_body = "x".repeat(2048);
        let raw_big = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            big_body.len(),
            big_body
        )
        .into_bytes();
        let url_big = spawn_one_shot(raw_big).await;
        let f_big =
            GithubReleaseFetcher::with_endpoint("0.1.0", url_big, Duration::from_secs(3), 512)
                .unwrap();
        assert!(matches!(
            f_big.fetch_latest().await,
            Err(FetchError::PayloadTooLarge(_))
        ));

        // 404 -> NoRelease
        let url_404 =
            spawn_one_shot(b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\n\r\n{}".to_vec()).await;
        let f_404 =
            GithubReleaseFetcher::with_endpoint("0.1.0", url_404, Duration::from_secs(3), 1024)
                .unwrap();
        assert!(matches!(
            f_404.fetch_latest().await,
            Err(FetchError::NoRelease(_))
        ));

        // 429 with Retry-After -> RateLimited
        let url_429 = spawn_one_shot(
            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 4500\r\nContent-Length: 2\r\n\r\n{}"
                .to_vec(),
        )
        .await;
        let f_429 =
            GithubReleaseFetcher::with_endpoint("0.1.0", url_429, Duration::from_secs(3), 1024)
                .unwrap();
        match f_429.fetch_latest().await {
            Err(FetchError::RateLimited {
                retry_after_secs, ..
            }) => {
                assert_eq!(retry_after_secs, Some(4500));
            }
            other => panic!("expected RateLimited, got {other:?}"),
        }

        // 503 -> ServerError
        let url_503 = spawn_one_shot(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_vec(),
        )
        .await;
        let f_503 =
            GithubReleaseFetcher::with_endpoint("0.1.0", url_503, Duration::from_secs(3), 1024)
                .unwrap();
        assert!(matches!(
            f_503.fetch_latest().await,
            Err(FetchError::ServerError(_))
        ));

        // Invalid JSON -> InvalidPayload
        let url_bad_json = spawn_one_shot(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\nnotjson"
                .to_vec(),
        )
        .await;
        let f_bad = GithubReleaseFetcher::with_endpoint(
            "0.1.0",
            url_bad_json,
            Duration::from_secs(3),
            1024,
        )
        .unwrap();
        assert!(matches!(
            f_bad.fetch_latest().await,
            Err(FetchError::InvalidPayload(_))
        ));

        // Valid JSON -> Ok
        let valid = r#"{"tag_name":"v0.10.0","draft":false,"prerelease":false,"body":"Hello"}"#;
        let url_ok = spawn_one_shot(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                valid.len(),
                valid
            )
            .into_bytes(),
        )
        .await;
        let f_ok =
            GithubReleaseFetcher::with_endpoint("0.9.9", url_ok, Duration::from_secs(3), 1024)
                .unwrap();
        let parsed = f_ok.fetch_latest().await.unwrap();
        assert_eq!(parsed.tag_name, "v0.10.0");
    }

    #[test]
    fn start_scheduler_from_sync_thread_without_tokio_runtime() {
        let (sync_tx, _sync_rx) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::missing());
        let fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            body: Some("Sync setup launch".into()),
        })));

        let svc = tauri::async_runtime::block_on(UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(5),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            store,
            fetcher.clone(),
            sync_tx,
        ));

        // Call start_scheduler from a plain OS thread with NO Tokio runtime context,
        // matching Tauri's synchronous `.setup(...)` callback.
        let svc_for_thread = svc.clone();
        std::thread::spawn(move || {
            assert!(
                tokio::runtime::Handle::try_current().is_err(),
                "test thread must not be inside a Tokio runtime"
            );
            svc_for_thread.start_scheduler();
            svc_for_thread.start_scheduler();
        })
        .join()
        .expect("start_scheduler must not panic outside Tokio context");

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while svc.get_status().status != UpdateCheckStatus::Available
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(fetcher.call_count(), 1);
        let snap = svc.get_status();
        assert_eq!(snap.status, UpdateCheckStatus::Available);
        assert_eq!(snap.latest_version.as_deref(), Some("0.2.0"));
        assert!(snap.should_prompt);

        let _ = tauri::async_runtime::block_on(svc.set_enabled(false));
    }

    struct GatedFetcher {
        calls: AtomicUsize,
        entered: Arc<Notify>,
        gate: Arc<Notify>,
        gate_first_only: bool,
        response: Mutex<Result<GithubReleasePayload, FetchError>>,
    }

    impl GatedFetcher {
        fn new(response: Result<GithubReleasePayload, FetchError>, gate_first_only: bool) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                entered: Arc::new(Notify::new()),
                gate: Arc::new(Notify::new()),
                gate_first_only,
                response: Mutex::new(response),
            }
        }
        fn call_count(&self) -> usize {
            self.calls.load(AtomicOrdering::SeqCst)
        }
    }

    impl ReleaseFetcher for GatedFetcher {
        fn fetch_latest(&self) -> BoxFuture<'_, Result<GithubReleasePayload, FetchError>> {
            let idx = self.calls.fetch_add(1, AtomicOrdering::SeqCst);
            let entered = self.entered.clone();
            let gate = self.gate.clone();
            let should_wait = !self.gate_first_only || idx == 0;
            let res = self.response.lock().unwrap().clone();
            Box::pin(async move {
                entered.notify_waiters();
                if should_wait {
                    gate.notified().await;
                }
                res
            })
        }
    }

    struct GatedPrefsStore {
        data: Mutex<Result<UpdatePrefsLoad, String>>,
        save_calls: AtomicUsize,
        pause_first_save: AtomicBool,
        save_entered: Arc<Notify>,
        save_gate: Arc<Notify>,
    }

    impl GatedPrefsStore {
        fn missing(pause_first_save: bool) -> Self {
            Self {
                data: Mutex::new(Ok(UpdatePrefsLoad::Missing)),
                save_calls: AtomicUsize::new(0),
                pause_first_save: AtomicBool::new(pause_first_save),
                save_entered: Arc::new(Notify::new()),
                save_gate: Arc::new(Notify::new()),
            }
        }
        fn save_count(&self) -> usize {
            self.save_calls.load(AtomicOrdering::SeqCst)
        }
    }

    impl UpdatePrefsStore for GatedPrefsStore {
        fn load(&self) -> BoxFuture<'_, Result<UpdatePrefsLoad, SonoraError>> {
            let res = self.data.lock().unwrap().clone();
            Box::pin(async move { res.map_err(SonoraError::Database) })
        }
        fn save(
            &self,
            prefs: &UpdatePreferences,
            _now: i64,
        ) -> BoxFuture<'_, Result<(), SonoraError>> {
            let prefs = prefs.clone();
            let entered = self.save_entered.clone();
            let gate = self.save_gate.clone();
            let should_pause = self.pause_first_save.swap(false, AtomicOrdering::SeqCst);
            Box::pin(async move {
                if should_pause {
                    entered.notify_waiters();
                    gate.notified().await;
                }
                self.save_calls.fetch_add(1, AtomicOrdering::SeqCst);
                *self.data.lock().unwrap() = Ok(UpdatePrefsLoad::Present(prefs));
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn manual_check_after_auto_cancel_does_not_join_cancelled_flight_or_panic() {
        let (sync_tx, mut sync_rx) = broadcast::channel(32);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::missing());
        let fetcher = Arc::new(GatedFetcher::new(
            Ok(GithubReleasePayload {
                tag_name: "v0.4.0".into(),
                draft: false,
                prerelease: false,
                body: Some("Fresh manual check".into()),
            }),
            true,
        ));

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            store.clone(),
            fetcher.clone(),
            sync_tx,
        )
        .await;

        // Launch an auto check directly and wait until it is actively in-flight.
        let entered = fetcher.entered.notified();
        let svc_auto = svc.clone();
        let auto_handle = tokio::spawn(async move { svc_auto.run_check(CheckTrigger::Auto).await });
        entered.await;
        assert_eq!(fetcher.call_count(), 1);

        // Disable auto-update -> cancels and detaches the in-flight auto request.
        let disabled = svc.set_enabled(false).await.unwrap();
        assert!(!disabled.enabled);
        assert_eq!(disabled.status, UpdateCheckStatus::Idle);

        // Immediately trigger a manual check BEFORE waiting for the auto task to unwind:
        // must launch a fresh request instead of joining the cancelled flight or panicking.
        let manual = svc.check_now().await;
        assert_eq!(manual.status, UpdateCheckStatus::Available);
        assert_eq!(manual.latest_version.as_deref(), Some("0.4.0"));
        assert!(!manual.enabled);
        assert!(!manual.should_prompt);
        assert_eq!(fetcher.call_count(), 2);

        // Ensure the cancelled auto task also completes cleanly without panicking or clobbering state.
        let _ = auto_handle
            .await
            .expect("cancelled auto task must not panic");

        let final_snap = svc.get_status();
        assert_eq!(final_snap.status, UpdateCheckStatus::Available);
        assert!(!final_snap.enabled);
        assert!(!final_snap.should_prompt);

        // Persisted preferences must remain disabled.
        match store.load().await.unwrap() {
            UpdatePrefsLoad::Present(p) => assert!(!p.enabled),
            other => panic!("unexpected store state: {other:?}"),
        }

        // Last emitted event must reflect disabled + Available (never re-enabling or prompting).
        let mut last_snap = None;
        while let Ok(SyncEvent::UpdateChanged { status }) = sync_rx.try_recv() {
            last_snap = Some(status);
        }
        let last = last_snap.expect("expected UpdateChanged events");
        assert!(!last.enabled);
        assert!(!last.should_prompt);
        assert_eq!(last.status, UpdateCheckStatus::Available);
    }

    #[tokio::test]
    async fn disable_concurrent_with_check_completion_never_overwrites_prefs_or_emits_stale_events()
    {
        // Case A: Auto check finishes fetching and pauses inside store.save() while set_enabled(false) runs.
        // Serialization via persist_lock ensures disable writes AFTER check completion and wins in DB & events.
        let (sync_tx, mut sync_rx) = broadcast::channel(32);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(GatedPrefsStore::missing(true));
        let fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.5.0".into(),
            draft: false,
            prerelease: false,
            body: Some("Release 0.5.0".into()),
        })));

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher,
            sync_tx,
        )
        .await;

        let save_entered = store.save_entered.notified();
        let svc_auto = svc.clone();
        let auto_task = tokio::spawn(async move { svc_auto.run_check(CheckTrigger::Auto).await });
        save_entered.await;

        // While the check's save is paused, invoke set_enabled(false).
        let svc_disable = svc.clone();
        let disable_task =
            tokio::spawn(async move { svc_disable.set_enabled(false).await.unwrap() });
        tokio::task::yield_now().await;

        // Release the first save and await both operations.
        store.save_gate.notify_waiters();
        let _ = auto_task.await.unwrap();
        let disable_snap = disable_task.await.unwrap();
        assert!(!disable_snap.enabled);
        assert!(!disable_snap.should_prompt);

        // Persisted state MUST remain disabled (stale check save did not overwrite disable).
        match store.load().await.unwrap() {
            UpdatePrefsLoad::Present(p) => {
                assert!(!p.enabled, "persisted prefs must stay disabled");
                assert_eq!(p.last_success_at, Some(1_700_000_000));
            }
            other => panic!("unexpected store state: {other:?}"),
        }

        // Last emitted event MUST be disabled and not prompting.
        let mut events = Vec::new();
        while let Ok(SyncEvent::UpdateChanged { status }) = sync_rx.try_recv() {
            events.push(status);
        }
        let last = events.last().expect("expected emitted events");
        assert!(!last.enabled);
        assert!(!last.should_prompt);

        // Case B: Auto check is cancelled while in-flight -> must NOT write prefs or emit stale events
        // after set_enabled(false).
        let (sync_tx2, mut sync_rx2) = broadcast::channel(32);
        let store2 = Arc::new(GatedPrefsStore::missing(false));
        let fetcher2 = Arc::new(GatedFetcher::new(
            Ok(GithubReleasePayload {
                tag_name: "v0.6.0".into(),
                draft: false,
                prerelease: false,
                body: None,
            }),
            false,
        ));
        let svc2 = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            store2.clone(),
            fetcher2.clone(),
            sync_tx2,
        )
        .await;

        let entered2 = fetcher2.entered.notified();
        let svc2_auto = svc2.clone();
        let auto_task2 = tokio::spawn(async move { svc2_auto.run_check(CheckTrigger::Auto).await });
        entered2.await;

        let disabled2 = svc2.set_enabled(false).await.unwrap();
        assert!(!disabled2.enabled);
        let saves_after_disable = store2.save_count();

        // Drain all events up to and including set_enabled(false).
        let mut drained = Vec::new();
        while let Ok(SyncEvent::UpdateChanged { status }) = sync_rx2.try_recv() {
            drained.push(status);
        }
        assert!(!drained.last().unwrap().enabled);

        // Unblock the cancelled fetch (if still alive) and wait for auto task completion.
        fetcher2.gate.notify_waiters();
        let _ = auto_task2.await.unwrap();

        // No stale event and no extra preference write may occur after disable.
        assert!(
            sync_rx2.try_recv().is_err(),
            "discarded auto check must not emit stale events after disable"
        );
        assert_eq!(
            store2.save_count(),
            saves_after_disable,
            "discarded auto check must not write prefs after disable"
        );
    }

    #[tokio::test]
    async fn clock_rollback_recovers_after_one_interval_instead_of_deferring_forever() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));

        // 1. Future last_success_at (3 years ahead) counts down cleanly and triggers after 1 interval.
        let store = Arc::new(MemPrefsStore::with_prefs(UpdatePreferences {
            enabled: true,
            last_success_at: Some(1_800_000_000),
            ..Default::default()
        }));
        let fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            body: None,
        })));
        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher.clone(),
            sync_tx.clone(),
        )
        .await;

        assert_eq!(
            svc.compute_next_auto_wait_secs(clock.now_secs()),
            Some(DEFAULT_CHECK_INTERVAL_SECS as u64)
        );
        // Advancing by 60s (one scheduler slice) MUST strictly reduce wait instead of staying stuck at 86400.
        clock.advance(60);
        assert_eq!(
            svc.compute_next_auto_wait_secs(clock.now_secs()),
            Some((DEFAULT_CHECK_INTERVAL_SECS - 60) as u64)
        );
        // Persisting dirty clock normalization survives app restart without resetting the countdown.
        svc.flush_dirty_prefs_if_needed().await;
        clock.advance(DEFAULT_CHECK_INTERVAL_SECS / 2);
        let svc_restarted = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher.clone(),
            sync_tx.clone(),
        )
        .await;
        assert_eq!(
            svc_restarted.compute_next_auto_wait_secs(clock.now_secs()),
            Some((DEFAULT_CHECK_INTERVAL_SECS / 2 - 60) as u64)
        );

        // Advancing to full interval reaches 0 so the scheduler actually runs a check.
        clock.advance(DEFAULT_CHECK_INTERVAL_SECS / 2 - 60);
        assert_eq!(
            svc_restarted.compute_next_auto_wait_secs(clock.now_secs()),
            Some(0)
        );

        // 2. Future backoff_until (3 years ahead) also counts down cleanly and does not stall forever.
        clock.set(1_700_000_000);
        let backoff_store = Arc::new(MemPrefsStore::with_prefs(UpdatePreferences {
            enabled: true,
            backoff_until: Some(1_800_000_000),
            ..Default::default()
        }));
        let svc_bo = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            backoff_store,
            fetcher,
            sync_tx,
        )
        .await;
        assert_eq!(
            svc_bo.compute_next_auto_wait_secs(clock.now_secs()),
            Some(DEFAULT_CHECK_INTERVAL_SECS as u64)
        );
        clock.advance(3600);
        assert_eq!(
            svc_bo.compute_next_auto_wait_secs(clock.now_secs()),
            Some((DEFAULT_CHECK_INTERVAL_SECS - 3600) as u64)
        );
        clock.advance(DEFAULT_CHECK_INTERVAL_SECS - 3600);
        assert_eq!(
            svc_bo.compute_next_auto_wait_secs(clock.now_secs()),
            Some(0)
        );
    }

    #[tokio::test]
    async fn dismiss_prompt_snoozes_temporarily_and_reminds_again_after_window() {
        let (sync_tx, _) = broadcast::channel(16);
        let clock = Arc::new(FakeClock::new(1_700_000_000));
        let store = Arc::new(MemPrefsStore::missing());
        let fetcher = Arc::new(MockFetcher::new(Ok(GithubReleasePayload {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            body: Some("Update 0.2.0".into()),
        })));

        let svc = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock.clone(),
            store.clone(),
            fetcher.clone(),
            sync_tx.clone(),
        )
        .await;

        // First discovery prompts the user.
        let first = svc.check_now().await;
        assert_eq!(first.status, UpdateCheckStatus::Available);
        assert!(first.should_prompt);

        // User clicks "稍后提醒" 5 minutes later -> immediately hides prompt.
        clock.advance(300);
        let dismissed = svc.dismiss_prompt().await.unwrap();
        assert!(!dismissed.should_prompt);

        // Within the snooze window (+1h), checking the same version stays snoozed.
        clock.advance(3_600);
        let mid = svc.check_now().await;
        assert_eq!(mid.status, UpdateCheckStatus::Available);
        assert!(!mid.should_prompt);

        // Once the snooze window expires (+24h from original check), same version prompts AGAIN.
        clock.set(1_700_000_000 + DEFAULT_CHECK_INTERVAL_SECS);
        let reminded = svc.check_now().await;
        assert_eq!(reminded.status, UpdateCheckStatus::Available);
        assert!(
            reminded.should_prompt,
            "dismissed prompt must remind again once snooze window expires"
        );

        // Dismissing v0.2.0 must still immediately prompt if a newer v0.3.0 arrives during snooze.
        let _ = svc.dismiss_prompt().await.unwrap();
        *fetcher.response.lock().unwrap() = Ok(GithubReleasePayload {
            tag_name: "v0.3.0".into(),
            draft: false,
            prerelease: false,
            body: Some("Update 0.3.0".into()),
        });
        clock.advance(60);
        let newer = svc.check_now().await;
        assert_eq!(newer.latest_version.as_deref(), Some("0.3.0"));
        assert!(newer.should_prompt);

        // Legacy version-only last_notified_version (without @timestamp) must NOT silence forever.
        let legacy_store = Arc::new(MemPrefsStore::with_prefs(UpdatePreferences {
            enabled: true,
            last_notified_version: Some("0.3.0".into()),
            ..Default::default()
        }));
        let svc_legacy = UpdateService::with_dependencies(
            "0.1.0".into(),
            Duration::from_millis(0),
            DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_ERROR_BACKOFF_SECS,
            clock,
            legacy_store,
            fetcher,
            sync_tx,
        )
        .await;
        let legacy_snap = svc_legacy.check_now().await;
        assert!(legacy_snap.should_prompt);
    }

    #[test]
    fn semver_edge_cases_and_prerelease_upgrade_precedence() {
        // SemVer 2.0.0 §11 full precedence chain
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            let a = SemVer::parse(pair[0]).unwrap();
            let b = SemVer::parse(pair[1]).unwrap();
            assert!(a < b, "expected {} < {}", pair[0], pair[1]);
            assert_ne!(a, b);
        }

        // Eq and Ord consistency with build metadata
        assert_eq!(
            SemVer::parse("1.2.3-rc.1+build.1").unwrap(),
            SemVer::parse("v1.2.3-rc.1+build.2").unwrap()
        );
        assert_eq!(
            SemVer::parse("1.2.3-rc.1+build.1")
                .unwrap()
                .cmp(&SemVer::parse("v1.2.3-rc.1+build.2").unwrap()),
            Ordering::Equal
        );

        // Local prerelease must upgrade to matching stable release (0.2.0-rc.1 -> v0.2.0)
        let upgrade_from_rc = evaluate_release(
            "0.2.0-rc.1",
            &GithubReleasePayload {
                tag_name: "v0.2.0".into(),
                draft: false,
                prerelease: false,
                body: Some("Stable release".into()),
            },
        );
        assert!(matches!(
            upgrade_from_rc,
            EvaluatedRelease::Available { ref latest_version, .. } if latest_version == "0.2.0"
        ));

        // Higher local prerelease (0.3.0-alpha.1) vs older remote stable (v0.2.0) -> Current
        let ahead_rc = evaluate_release(
            "0.3.0-alpha.1",
            &GithubReleasePayload {
                tag_name: "v0.2.0".into(),
                draft: false,
                prerelease: false,
                body: None,
            },
        );
        assert!(matches!(ahead_rc, EvaluatedRelease::Current { .. }));

        // Build metadata containing '-' must NOT be misclassified as prerelease
        let build_with_hyphen = evaluate_release(
            "0.1.0",
            &GithubReleasePayload {
                tag_name: "v0.2.0+git-abc123".into(),
                draft: false,
                prerelease: false,
                body: None,
            },
        );
        assert!(matches!(
            build_with_hyphen,
            EvaluatedRelease::Available { ref latest_version, .. } if latest_version == "0.2.0"
        ));

        // Valid boundary cases
        for valid in [
            "0.0.0",
            "v1.2.3-0",
            "v1.2.3-01a",
            "v1.2.3+001",
            "v18446744073709551615.0.0",
        ] {
            assert!(
                SemVer::parse(valid).is_ok(),
                "expected valid SemVer: {valid}"
            );
        }

        // Invalid boundary cases (empty dot segments, leading zeros in numeric prerelease, overflow, bad prefix)
        for invalid in [
            "",
            "V1.2.3",
            "vV1.2.3",
            "1.2.3.4",
            "1.2.3-",
            "1.2.3-.",
            "1.2.3-a..b",
            "1.2.3-.a",
            "1.2.3-a.",
            "1.2.3-01",
            "1.2.3+",
            "1.2.3+.",
            "1.2.3+a..b",
            "1.2.3+.a",
            "1.2.3+a.",
            "18446744073709551616.0.0",
        ] {
            assert!(
                SemVer::parse(invalid).is_err(),
                "expected invalid SemVer: {invalid}"
            );
        }
    }
}
