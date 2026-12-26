use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use thiserror::Error;

/// Unified error type returned by core crates and Tauri commands.
#[derive(Debug, Error)]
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
            Self::Internal(_) => "internal",
        }
    }

    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Api { code, .. } => Some(*code),
            _ => None,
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
