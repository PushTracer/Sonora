use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use thiserror::Error;

/// Unified error type returned by core crates and Tauri commands.
#[derive(Debug, Clone, Error)]
pub enum SonoraError {
    #[error("network error: {0}")]
    Network(String),

    #[error("bilibili api error ({code}): {message}")]
    Api { code: i64, message: String },

    #[error("rate limited, retry after {retry_after_ms}ms")]
    RateLimited { retry_after_ms: u64 },

    #[error("authentication required")]
    AuthRequired,

    #[error("qr code expired")]
    QrExpired,

    #[error("keychain error: {0}")]
    Keychain(String),

    #[error("database error: {0}")]
    Database(String),

    #[error("cache error: {0}")]
    Cache(String),

    #[error("audio engine error: {0}")]
    Audio(String),

    #[error("decode error: {0}")]
    Decode(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("request cancelled")]
    Cancelled,

    #[error("internal error: {0}")]
    Internal(String),
}

impl SonoraError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Network(_) => "network",
            Self::Api { .. } => "api",
            Self::RateLimited { .. } => "rate_limited",
            Self::AuthRequired => "auth_required",
            Self::QrExpired => "qr_expired",
            Self::Keychain(_) => "keychain",
            Self::Database(_) => "database",
            Self::Cache(_) => "cache",
            Self::Audio(_) => "audio",
            Self::Decode(_) => "decode",
            Self::InvalidInput(_) => "invalid_input",
            Self::NotFound(_) => "not_found",
            Self::Cancelled => "cancelled",
            Self::Internal(_) => "internal",
        }
    }

    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Api { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Classifies an error into a user-facing / recovery-machine `PlaybackErrorKind` (A02).
    pub fn playback_error_kind(&self) -> crate::PlaybackErrorKind {
        use crate::PlaybackErrorKind;
        match self {
            Self::AuthRequired | Self::QrExpired => PlaybackErrorKind::AuthExpired,
            Self::Api { code, .. } => match *code {
                -101 | -111 | -401 | -403 | 401 | 403 => PlaybackErrorKind::AuthExpired,
                -404 | -10403 | 62002 | 62004 | -400 => PlaybackErrorKind::QualityUnavailable,
                -412 | -352 => PlaybackErrorKind::NetworkOffline,
                _ => PlaybackErrorKind::Unknown,
            },
            Self::NotFound(_) => PlaybackErrorKind::QualityUnavailable,
            Self::Cancelled => PlaybackErrorKind::Cancelled,
            Self::Decode(_) => PlaybackErrorKind::DecodeCorrupted,
            Self::Network(_) | Self::RateLimited { .. } => PlaybackErrorKind::NetworkOffline,
            Self::Audio(msg) => {
                let lower = msg.to_ascii_lowercase();
                if lower.contains("cancel") {
                    PlaybackErrorKind::Cancelled
                } else if lower.contains("device") || lower.contains("output") {
                    PlaybackErrorKind::DeviceUnavailable
                } else {
                    PlaybackErrorKind::Unknown
                }
            }
            _ => PlaybackErrorKind::Unknown,
        }
    }
}

impl Serialize for SonoraError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut s = serializer.serialize_struct("SonoraError", 3)?;
        s.serialize_field("kind", self.kind())?;
        s.serialize_field("code", &self.code())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}
