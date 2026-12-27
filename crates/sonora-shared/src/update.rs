use serde::{Deserialize, Serialize};

pub const UPDATE_PREFERENCES_KEY: &str = "update_preferences";
pub const OFFICIAL_RELEASES_PAGE_URL: &str =
    "https://github.com/PushTracer/Sonora/releases/latest";
pub const OFFICIAL_RELEASES_API_URL: &str =
    "https://api.github.com/repos/PushTracer/Sonora/releases/latest";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdatePreferences {
    pub enabled: bool,
    #[serde(default)]
    pub last_success_at: Option<i64>,
    #[serde(default)]
    pub last_attempt_at: Option<i64>,
    #[serde(default)]
    pub last_notified_version: Option<String>,
    #[serde(default)]
    pub backoff_until: Option<i64>,
}

impl Default for UpdatePreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            last_success_at: None,
            last_attempt_at: None,
            last_notified_version: None,
            backoff_until: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateCheckStatus {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Unavailable,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateErrorKind {
    Offline,
    Timeout,
    RateLimited,
    NoRelease,
    ServerError,
    InvalidPayload,
    PayloadTooLarge,
    StorageCorrupted,
    Network,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateStatusSnapshot {
    pub enabled: bool,
    pub current_version: String,
    pub status: UpdateCheckStatus,
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    pub error_kind: Option<UpdateErrorKind>,
    pub error_message: Option<String>,
    pub should_prompt: bool,
    pub preferences_corrupted: bool,
    pub release_page_url: String,
}
