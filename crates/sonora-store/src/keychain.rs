use std::fmt;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sonora_shared::SonoraError;

const KEYRING_SERVICE: &str = "com.sonora.desktop";
const KEYRING_USER: &str = "bili_credentials";

/// Sensitive Bilibili credentials stored exclusively in the OS keychain.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCredentials {
    pub sessdata: String,
    pub bili_jct: String,
    pub dede_user_id: String,
    pub dede_user_id_ck_md5: String,
    pub refresh_token: String,
}

impl fmt::Debug for StoredCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCredentials")
            .field("sessdata", &"[REDACTED]")
            .field("bili_jct", &"[REDACTED]")
            .field("dede_user_id", &"[REDACTED]")
            .field("dede_user_id_ck_md5", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .finish()
    }
}

pub trait CredentialStore: Send + Sync {
    fn load(&self) -> Result<Option<StoredCredentials>, SonoraError>;
    fn save(&self, creds: &StoredCredentials) -> Result<(), SonoraError>;
    fn clear(&self) -> Result<(), SonoraError>;
}

/// OS Keychain backed credential store (Windows Credential Manager / macOS Keychain / Secret Service).
pub struct OsKeychainStore {
    service: String,
    account: String,
}

impl Default for OsKeychainStore {
    fn default() -> Self {
        Self::new(KEYRING_SERVICE, KEYRING_USER)
    }
}

impl OsKeychainStore {
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }

    fn entry(&self) -> Result<keyring::Entry, SonoraError> {
        keyring::Entry::new(&self.service, &self.account)
            .map_err(|e| SonoraError::Keychain(format!("failed to open keychain entry: {e}")))
    }
}

impl CredentialStore for OsKeychainStore {
    fn load(&self) -> Result<Option<StoredCredentials>, SonoraError> {
        let entry = self.entry()?;
        match entry.get_password() {
            Ok(raw) => {
                let creds: StoredCredentials = serde_json::from_str(&raw).map_err(|e| {
                    SonoraError::Keychain(format!("corrupted keychain payload: {e}"))
                })?;
                Ok(Some(creds))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SonoraError::Keychain(format!(
                "failed to read keychain entry: {e}"
            ))),
        }
    }

    fn save(&self, creds: &StoredCredentials) -> Result<(), SonoraError> {
        let entry = self.entry()?;
        let payload = serde_json::to_string(creds)
            .map_err(|e| SonoraError::Keychain(format!("failed to serialize credentials: {e}")))?;
        entry
            .set_password(&payload)
            .map_err(|e| SonoraError::Keychain(format!("failed to write keychain entry: {e}")))
    }

    fn clear(&self) -> Result<(), SonoraError> {
        let entry = self.entry()?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SonoraError::Keychain(format!(
                "failed to delete keychain entry: {e}"
            ))),
        }
    }
}

/// In-memory store intended for unit tests.
#[derive(Default)]
pub struct MemoryCredentialStore {
    inner: Mutex<Option<StoredCredentials>>,
}

impl CredentialStore for MemoryCredentialStore {
    fn load(&self) -> Result<Option<StoredCredentials>, SonoraError> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| SonoraError::Internal("credential lock poisoned".into()))?
            .clone())
    }

    fn save(&self, creds: &StoredCredentials) -> Result<(), SonoraError> {
        *self
            .inner
            .lock()
            .map_err(|_| SonoraError::Internal("credential lock poisoned".into()))? =
            Some(creds.clone());
        Ok(())
    }

    fn clear(&self) -> Result<(), SonoraError> {
        *self
            .inner
            .lock()
            .map_err(|_| SonoraError::Internal("credential lock poisoned".into()))? = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_all_secret_fields() {
        let creds = StoredCredentials {
            sessdata: "super-secret-sess".into(),
            bili_jct: "super-secret-csrf".into(),
            dede_user_id: "123456".into(),
            dede_user_id_ck_md5: "md5hash".into(),
            refresh_token: "super-secret-refresh".into(),
        };
        let debug_str = format!("{creds:?}");
        assert!(!debug_str.contains("super-secret"));
        assert!(!debug_str.contains("123456"));
        assert!(debug_str.contains("[REDACTED]"));
    }

    #[test]
    fn memory_store_roundtrip() {
        let store = MemoryCredentialStore::default();
        assert!(store.load().unwrap().is_none());
        let creds = StoredCredentials {
            sessdata: "s".into(),
            bili_jct: "c".into(),
            dede_user_id: "1".into(),
            dede_user_id_ck_md5: "m".into(),
            refresh_token: "r".into(),
        };
        store.save(&creds).unwrap();
        assert_eq!(store.load().unwrap(), Some(creds));
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
    }
}
