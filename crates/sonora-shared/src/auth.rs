use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VipInfo {
    /// 1 means active big member (大会员).
    pub status: i32,
    /// 1 = monthly, 2 = annual.
    pub vip_type: i32,
    pub label: String,
}

impl VipInfo {
    pub fn is_vip(&self) -> bool {
        self.status == 1
    }
}

/// Non-secret account metadata safe to store in SQLite and send to the UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountInfo {
    pub mid: i64,
    pub uname: String,
    pub face_url: String,
    pub face_hash: Option<String>,
    pub vip: VipInfo,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QrSession {
    pub qrcode_key: String,
    pub url: String,
    pub svg: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QrPollStatus {
    Waiting,
    Scanned,
    Expired,
    Success { account: AccountInfo },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CookieRefreshStatus {
    pub needs_refresh: bool,
    pub timestamp: Option<i64>,
}
