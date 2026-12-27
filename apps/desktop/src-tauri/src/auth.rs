use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use sonora_bili::{BiliClient, BiliCredentials, QrPollOutcome};
use sonora_shared::{
    AccountInfo, AuthLifecycleState, AuthSessionSnapshot, QrPollStatus, QrSession, SonoraError,
    SyncEvent,
};
use sonora_store::{ArtworkService, CoverSize, CredentialStore, Database, StoredCredentials};
use tokio::sync::{broadcast, watch, Mutex, RwLock};
use tracing::warn;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn to_stored(c: &BiliCredentials) -> StoredCredentials {
    StoredCredentials {
        sessdata: c.sessdata.clone(),
        bili_jct: c.bili_jct.clone(),
        dede_user_id: c.dede_user_id.clone(),
        dede_user_id_ck_md5: c.dede_user_id_ck_md5.clone(),
        refresh_token: c.refresh_token.clone(),
    }
}

fn from_stored(c: StoredCredentials) -> BiliCredentials {
    BiliCredentials {
        sessdata: c.sessdata,
        bili_jct: c.bili_jct,
        dede_user_id: c.dede_user_id,
        dede_user_id_ck_md5: c.dede_user_id_ck_md5,
        refresh_token: c.refresh_token,
    }
}

struct ActiveQrSession {
    qrcode_key: String,
    cancel_tx: watch::Sender<bool>,
    poll_in_flight: Arc<AtomicBool>,
}

struct PollFlightGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for PollFlightGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

/// Manages the complete Bilibili account lifecycle (L05):
/// - Distinguishes `LoggedOut`, `LocalProfile`, `Verified`, `Offline`, and `Expired`.
/// - Enforces non-overlapping QR polling and immediate cancellation on modal close.
/// - Guards against stale background responses overwriting a newer login/logout via `epoch`.
/// - Enforces account isolation by clearing previous account remote state on switch/logout.
#[derive(Clone)]
pub struct AuthManager {
    db: Database,
    bili: BiliClient,
    keychain: Arc<dyn CredentialStore>,
    artwork: Option<ArtworkService>,
    sync_tx: broadcast::Sender<SyncEvent>,
    epoch: Arc<AtomicU64>,
    state: Arc<RwLock<AuthSessionSnapshot>>,
    qr_session: Arc<Mutex<Option<ActiveQrSession>>>,
}

impl AuthManager {
    /// Hydrates initial local session state from SQLite + OS Keychain without blocking on network.
    pub async fn new_and_hydrate(
        db: Database,
        bili: BiliClient,
        keychain: Arc<dyn CredentialStore>,
        artwork: Option<ArtworkService>,
        sync_tx: broadcast::Sender<SyncEvent>,
    ) -> Self {
        let cached_account = db.get_latest_account().await.ok().flatten();
        let keychain_res = keychain.load();

        let snapshot = match keychain_res {
            Ok(Some(saved)) => {
                bili.set_credentials(Some(from_stored(saved))).await;
                let msg = if cached_account.is_some() {
                    "已加载本地账号资料，正在验证登录状态…"
                } else {
                    "已读取钥匙串凭证，正在恢复账号信息…"
                };
                AuthSessionSnapshot {
                    state: AuthLifecycleState::LocalProfile,
                    account: cached_account,
                    has_credentials: true,
                    needs_cookie_refresh: false,
                    cookie_refresh_timestamp: None,
                    last_verified_at: None,
                    status_message: Some(msg.into()),
                }
            }
            Ok(None) => {
                bili.set_credentials(None).await;
                if let Some(acc) = cached_account {
                    AuthSessionSnapshot {
                        state: AuthLifecycleState::Expired,
                        account: Some(acc),
                        has_credentials: false,
                        needs_cookie_refresh: false,
                        cookie_refresh_timestamp: None,
                        last_verified_at: None,
                        status_message: Some("登录凭证已失效或缺失，请重新扫码登录".into()),
                    }
                } else {
                    AuthSessionSnapshot {
                        state: AuthLifecycleState::LoggedOut,
                        account: None,
                        has_credentials: false,
                        needs_cookie_refresh: false,
                        cookie_refresh_timestamp: None,
                        last_verified_at: None,
                        status_message: None,
                    }
                }
            }
            Err(e) => {
                warn!("failed to read OS keychain during startup hydration: {e}");
                bili.set_credentials(None).await;
                if let Some(acc) = cached_account {
                    AuthSessionSnapshot {
                        state: AuthLifecycleState::Expired,
                        account: Some(acc),
                        has_credentials: false,
                        needs_cookie_refresh: false,
                        cookie_refresh_timestamp: None,
                        last_verified_at: None,
                        status_message: Some(format!("无法读取钥匙串凭证，请重新登录：{e}")),
                    }
                } else {
                    AuthSessionSnapshot::default()
                }
            }
        };

        Self {
            db,
            bili,
            keychain,
            artwork,
            sync_tx,
            epoch: Arc::new(AtomicU64::new(1)),
            state: Arc::new(RwLock::new(snapshot)),
            qr_session: Arc::new(Mutex::new(None)),
        }
    }

    pub fn current_epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    pub async fn get_session(&self) -> AuthSessionSnapshot {
        self.state.read().await.clone()
    }

    pub async fn get_account(&self) -> Result<Option<AccountInfo>, SonoraError> {
        let snap = self.state.read().await;
        if let Some(ref acc) = snap.account {
            return Ok(Some(acc.clone()));
        }
        drop(snap);
        self.db.get_latest_account().await
    }

    /// Returns the active account `mid` if a profile exists and is not logged out.
    pub async fn active_account_mid(&self) -> Option<i64> {
        let snap = self.state.read().await;
        if snap.state == AuthLifecycleState::LoggedOut {
            return None;
        }
        snap.account.as_ref().map(|a| a.mid)
    }

    /// Requires a usable account session (with credentials in memory) for authenticated Bilibili API calls.
    pub async fn require_authenticated_mid(&self) -> Result<i64, SonoraError> {
        let snap = self.state.read().await.clone();
        match snap.state {
            AuthLifecycleState::LoggedOut | AuthLifecycleState::Expired => {
                Err(SonoraError::AuthRequired)
            }
            AuthLifecycleState::LocalProfile
            | AuthLifecycleState::Verified
            | AuthLifecycleState::Offline => {
                if !snap.has_credentials {
                    return Err(SonoraError::AuthRequired);
                }
                snap.account
                    .map(|a| a.mid)
                    .ok_or(SonoraError::AuthRequired)
            }
        }
    }

    fn emit_session(&self, snap: &AuthSessionSnapshot) {
        let _ = self.sync_tx.send(SyncEvent::AccountSessionChanged {
            session: snap.clone(),
        });
        let is_logged_in = matches!(
            snap.state,
            AuthLifecycleState::Verified
                | AuthLifecycleState::LocalProfile
                | AuthLifecycleState::Offline
        ) && snap.account.is_some();
        let is_vip = is_logged_in
            && snap
                .account
                .as_ref()
                .is_some_and(|a| a.vip.is_vip());
        let _ = self.sync_tx.send(SyncEvent::AccountUpdated {
            is_logged_in,
            is_vip,
        });
        if snap.state == AuthLifecycleState::Verified && snap.needs_cookie_refresh {
            let _ = self.sync_tx.send(SyncEvent::CookieRefreshNeeded);
        }
    }

    /// Verifies the current session online via `/x/web-interface/nav` + cookie refresh check.
    /// Guards against stale responses via `epoch`, cleanly transitioning between
    /// `Verified`, `Offline`, `Expired`, and `LoggedOut`.
    pub async fn verify_session(&self) -> AuthSessionSnapshot {
        let start_epoch = self.epoch.load(Ordering::Acquire);
        let prev = self.state.read().await.clone();

        if self.bili.get_credentials().await.is_none() {
            let next = if let Some(acc) = prev.account {
                AuthSessionSnapshot {
                    state: AuthLifecycleState::Expired,
                    account: Some(acc),
                    has_credentials: false,
                    needs_cookie_refresh: false,
                    cookie_refresh_timestamp: None,
                    last_verified_at: prev.last_verified_at,
                    status_message: Some("登录凭证缺失或已过期，请重新扫码登录".into()),
                }
            } else {
                AuthSessionSnapshot::default()
            };
            if self.epoch.load(Ordering::Acquire) != start_epoch {
                return self.state.read().await.clone();
            }
            *self.state.write().await = next.clone();
            self.emit_session(&next);
            return next;
        }

        match self.bili.fetch_nav().await {
            Ok((Some(mut account), _)) => {
                if self.epoch.load(Ordering::Acquire) != start_epoch {
                    return self.state.read().await.clone();
                }

                // Isolate previous account's remote data if the verified credentials belong to a different mid.
                let switched_account = prev
                    .account
                    .as_ref()
                    .is_some_and(|old| old.mid != account.mid);
                if switched_account {
                    let _ = self
                        .db
                        .clear_remote_state_for_other_accounts(account.mid)
                        .await;
                }

                if let Some(ref artwork) = self.artwork {
                    if !account.face_url.is_empty() {
                        if let Ok((hash, _, _)) = artwork
                            .fetch_or_get_cover(&account.face_url, CoverSize::Thumb256)
                            .await
                        {
                            account.face_hash = Some(hash);
                        }
                    }
                }
                if account.face_hash.is_none() {
                    if let Some(prev_acc) = prev.account.as_ref() {
                        if prev_acc.mid == account.mid {
                            account.face_hash = prev_acc.face_hash.clone();
                        }
                    }
                }

                if self.epoch.load(Ordering::Acquire) != start_epoch {
                    return self.state.read().await.clone();
                }

                let _ = self.db.upsert_account(&account).await;

                let (needs_refresh, refresh_ts) = match self.bili.check_cookie_refresh().await {
                    Ok(st) => (st.needs_refresh, st.timestamp),
                    Err(e) => {
                        warn!("cookie refresh check skipped: {e}");
                        (prev.needs_cookie_refresh, prev.cookie_refresh_timestamp)
                    }
                };

                if self.epoch.load(Ordering::Acquire) != start_epoch {
                    return self.state.read().await.clone();
                }

                let next = AuthSessionSnapshot {
                    state: AuthLifecycleState::Verified,
                    account: Some(account),
                    has_credentials: true,
                    needs_cookie_refresh: needs_refresh,
                    cookie_refresh_timestamp: refresh_ts,
                    last_verified_at: Some(now_secs()),
                    status_message: if needs_refresh {
                        Some("登录凭证即将过期，建议重新扫码刷新".into())
                    } else {
                        None
                    },
                };
                *self.state.write().await = next.clone();
                self.emit_session(&next);
                if switched_account {
                    let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
                }
                next
            }
            Ok((None, _))
            | Err(SonoraError::AuthRequired)
            | Err(SonoraError::Api { code: -101, .. }) => {
                if self.epoch.load(Ordering::Acquire) != start_epoch {
                    return self.state.read().await.clone();
                }
                // Server explicitly rejected credentials as logged out / expired.
                self.bili.set_credentials(None).await;
                let _ = self.keychain.clear();
                let next = if let Some(acc) = prev.account {
                    AuthSessionSnapshot {
                        state: AuthLifecycleState::Expired,
                        account: Some(acc),
                        has_credentials: false,
                        needs_cookie_refresh: false,
                        cookie_refresh_timestamp: None,
                        last_verified_at: prev.last_verified_at,
                        status_message: Some("B 站登录状态已过期，请重新扫码登录".into()),
                    }
                } else {
                    AuthSessionSnapshot::default()
                };
                *self.state.write().await = next.clone();
                self.emit_session(&next);
                next
            }
            Err(err) => {
                if self.epoch.load(Ordering::Acquire) != start_epoch {
                    return self.state.read().await.clone();
                }
                // Transient network or rate-limit failure -> retain local profile & credentials as Offline.
                let next = AuthSessionSnapshot {
                    state: AuthLifecycleState::Offline,
                    account: prev.account,
                    has_credentials: true,
                    needs_cookie_refresh: prev.needs_cookie_refresh,
                    cookie_refresh_timestamp: prev.cookie_refresh_timestamp,
                    last_verified_at: prev.last_verified_at,
                    status_message: Some(format!("网络不可用，已保留本地账号资料：{err}")),
                };
                *self.state.write().await = next.clone();
                self.emit_session(&next);
                next
            }
        }
    }

    /// Starts a fresh QR login session, cancelling any previous active QR session immediately.
    pub async fn generate_qr(&self) -> Result<QrSession, SonoraError> {
        self.cancel_qr().await;
        let session = self.bili.generate_qr().await?;
        let (cancel_tx, _) = watch::channel(false);
        let mut guard = self.qr_session.lock().await;
        if let Some(prev) = guard.take() {
            let _ = prev.cancel_tx.send(true);
        }
        *guard = Some(ActiveQrSession {
            qrcode_key: session.qrcode_key.clone(),
            cancel_tx,
            poll_in_flight: Arc::new(AtomicBool::new(false)),
        });
        Ok(session)
    }

    /// Cancels any active QR login session and aborts any in-flight poll immediately.
    pub async fn cancel_qr(&self) {
        let mut guard = self.qr_session.lock().await;
        if let Some(active) = guard.take() {
            let _ = active.cancel_tx.send(true);
        }
    }

    /// Polls the active QR session once.
    /// - Rejects overlapping concurrent polls for the same session.
    /// - Aborts immediately if `cancel_qr()` or `logout()` is called while in flight.
    /// - Never writes credentials or account state after cancellation.
    pub async fn poll_qr(&self, qrcode_key: &str) -> Result<QrPollStatus, SonoraError> {
        let (mut cancel_rx, flight_flag) = {
            let guard = self.qr_session.lock().await;
            let Some(active) = guard.as_ref() else {
                return Ok(QrPollStatus::Cancelled);
            };
            if active.qrcode_key != qrcode_key {
                return Ok(QrPollStatus::Cancelled);
            }
            if active
                .poll_in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err(SonoraError::RateLimited { retry_after_ms: 500 });
            }
            (
                active.cancel_tx.subscribe(),
                active.poll_in_flight.clone(),
            )
        };
        let _flight_guard = PollFlightGuard { flag: flight_flag };

        if *cancel_rx.borrow() {
            return Ok(QrPollStatus::Cancelled);
        }

        let poll_outcome = tokio::select! {
            biased;
            _ = async {
                while !*cancel_rx.borrow() {
                    if cancel_rx.changed().await.is_err() {
                        break;
                    }
                }
            } => {
                return Ok(QrPollStatus::Cancelled);
            }
            res = self.bili.poll_qr(qrcode_key) => res?,
        };

        if *cancel_rx.borrow() {
            return Ok(QrPollStatus::Cancelled);
        }

        match poll_outcome {
            QrPollOutcome::Waiting => Ok(QrPollStatus::Waiting),
            QrPollOutcome::Scanned => Ok(QrPollStatus::Scanned),
            QrPollOutcome::Expired => {
                let mut guard = self.qr_session.lock().await;
                if guard
                    .as_ref()
                    .is_some_and(|a| a.qrcode_key == qrcode_key)
                {
                    guard.take();
                }
                Ok(QrPollStatus::Expired)
            }
            QrPollOutcome::Success {
                mut account,
                credentials,
            } => {
                // Atomically claim and finish this QR session; abort if cancelled before commit!
                {
                    let mut guard = self.qr_session.lock().await;
                    let still_active = guard
                        .as_ref()
                        .is_some_and(|a| a.qrcode_key == qrcode_key && !*a.cancel_tx.borrow());
                    if !still_active {
                        return Ok(QrPollStatus::Cancelled);
                    }
                    guard.take();
                }

                // Bump epoch so any prior in-flight verification/sync for an older account is discarded.
                self.epoch.fetch_add(1, Ordering::AcqRel);

                let prev_mid = self
                    .state
                    .read()
                    .await
                    .account
                    .as_ref()
                    .map(|a| a.mid);
                if prev_mid.is_some_and(|m| m != account.mid) {
                    self.db
                        .clear_remote_state_for_other_accounts(account.mid)
                        .await?;
                }

                self.keychain.save(&to_stored(&credentials))?;
                self.bili.set_credentials(Some(credentials)).await;

                if let Some(ref artwork) = self.artwork {
                    if !account.face_url.is_empty() {
                        if let Ok((hash, _, _)) = artwork
                            .fetch_or_get_cover(&account.face_url, CoverSize::Thumb256)
                            .await
                        {
                            account.face_hash = Some(hash);
                        }
                    }
                }
                self.db.upsert_account(&account).await?;

                let next = AuthSessionSnapshot {
                    state: AuthLifecycleState::Verified,
                    account: Some(account.clone()),
                    has_credentials: true,
                    needs_cookie_refresh: false,
                    cookie_refresh_timestamp: None,
                    last_verified_at: Some(now_secs()),
                    status_message: None,
                };
                *self.state.write().await = next.clone();
                self.emit_session(&next);
                let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);

                Ok(QrPollStatus::Success { account })
            }
        }
    }

    /// Logs out cleanly: bumps epoch, cancels any QR session, wipes keychain + memory creds +
    /// SQLite remote account/folder/sync state while preserving local music library, clips & lyrics.
    pub async fn logout(&self) -> Result<(), SonoraError> {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.cancel_qr().await;
        self.keychain.clear()?;
        self.bili.set_credentials(None).await;
        self.db.clear_accounts().await?;
        self.db.clear_all_remote_fav_state().await?;

        let next = AuthSessionSnapshot {
            state: AuthLifecycleState::LoggedOut,
            account: None,
            has_credentials: false,
            needs_cookie_refresh: false,
            cookie_refresh_timestamp: None,
            last_verified_at: None,
            status_message: None,
        };
        *self.state.write().await = next.clone();
        self.emit_session(&next);
        let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use sonora_shared::{FavFolder, FolderKind, VipInfo};
    use sonora_store::MemoryCredentialStore;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct MockAuthServerState {
        poll_calls: AtomicUsize,
        poll_mode: std::sync::Mutex<String>,
        poll_delay_ms: AtomicU64,
        nav_mode: std::sync::Mutex<String>,
        cookie_needs_refresh: AtomicBool,
    }

    async fn spawn_mock_auth_server(
        state: Arc<MockAuthServerState>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let st = state.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    let (status, extra_headers, body) =
                        if path.starts_with("/x/passport-login/web/qrcode/generate") {
                            let idx = st.poll_calls.load(Ordering::SeqCst);
                            (
                                "200 OK",
                                String::new(),
                                format!(
                                    r#"{{"code":0,"message":"0","data":{{"url":"https://passport.bilibili.com/h5-app/passport/login/scan?key=k{idx}","qrcode_key":"qr_key_{idx}"}}}}"#
                                ),
                            )
                        } else if path.starts_with("/x/passport-login/web/qrcode/poll") {
                            st.poll_calls.fetch_add(1, Ordering::SeqCst);
                            let delay = st.poll_delay_ms.load(Ordering::SeqCst);
                            if delay > 0 {
                                tokio::time::sleep(Duration::from_millis(delay)).await;
                            }
                            let mode = st.poll_mode.lock().unwrap().clone();
                            match mode.as_str() {
                                "waiting" => (
                                    "200 OK",
                                    String::new(),
                                    r#"{"code":0,"message":"0","data":{"code":86101,"url":"","refresh_token":""}}"#.to_string(),
                                ),
                                "scanned" => (
                                    "200 OK",
                                    String::new(),
                                    r#"{"code":0,"message":"0","data":{"code":86090,"url":"","refresh_token":""}}"#.to_string(),
                                ),
                                "expired" => (
                                    "200 OK",
                                    String::new(),
                                    r#"{"code":0,"message":"0","data":{"code":86038,"url":"","refresh_token":""}}"#.to_string(),
                                ),
                                _ => (
                                    "200 OK",
                                    "Set-Cookie: SESSDATA=mock_sess_b; Path=/\r\nSet-Cookie: bili_jct=mock_jct_b; Path=/\r\n".to_string(),
                                    r#"{"code":0,"message":"0","data":{"code":0,"url":"https://passport.bilibili.com/cross?DedeUserID=202&DedeUserID__ckMd5=md5b","refresh_token":"rt_b"}}"#.to_string(),
                                ),
                            }
                        } else if path.starts_with("/x/web-interface/nav") {
                            let mode = st.nav_mode.lock().unwrap().clone();
                            match mode.as_str() {
                                "account_a" => (
                                    "200 OK",
                                    String::new(),
                                    r#"{"code":0,"message":"0","data":{"isLogin":true,"mid":101,"uname":"Alice","face":"https://i0.hdslb.com/a.jpg","vipStatus":1,"vipType":2,"vip_label":{"text":"大会员"}}}"#.to_string(),
                                ),
                                "account_b" => (
                                    "200 OK",
                                    String::new(),
                                    r#"{"code":0,"message":"0","data":{"isLogin":true,"mid":202,"uname":"Bob","face":"https://i0.hdslb.com/b.jpg","vipStatus":0,"vipType":0}}"#.to_string(),
                                ),
                                "expired" => (
                                    "200 OK",
                                    String::new(),
                                    r#"{"code":-101,"message":"账号未登录","data":{"isLogin":false}}"#.to_string(),
                                ),
                                _ => (
                                    "503 Service Unavailable",
                                    String::new(),
                                    r#"{"code":-503,"message":"offline"}"#.to_string(),
                                ),
                            }
                        } else if path.starts_with("/x/passport-login/web/cookie/info") {
                            let needs = st.cookie_needs_refresh.load(Ordering::SeqCst);
                            (
                                "200 OK",
                                String::new(),
                                format!(
                                    r#"{{"code":0,"message":"0","data":{{"refresh":{needs},"timestamp":1760000000}}}}"#
                                ),
                            )
                        } else {
                            ("404 Not Found", String::new(), "{}".to_string())
                        };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn l05_qr_login_prevents_overlapping_polls_cancels_on_close_and_handles_expiry() {
        let srv_state = Arc::new(MockAuthServerState {
            poll_calls: AtomicUsize::new(0),
            poll_mode: std::sync::Mutex::new("waiting".into()),
            poll_delay_ms: AtomicU64::new(220),
            nav_mode: std::sync::Mutex::new("account_b".into()),
            cookie_needs_refresh: AtomicBool::new(false),
        });
        let (base, server_handle) = spawn_mock_auth_server(srv_state.clone()).await;

        let db = Database::open_in_memory().await.unwrap();
        let bili = BiliClient::new_with_base_urls(&base, &base).unwrap();
        let keychain: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
        let (sync_tx, _) = broadcast::channel(32);
        let auth = AuthManager::new_and_hydrate(db.clone(), bili, keychain.clone(), None, sync_tx)
            .await;

        // 1. Overlapping polls for the same QR session are strictly blocked.
        let qr = auth.generate_qr().await.unwrap();
        let auth_c1 = auth.clone();
        let auth_c2 = auth.clone();
        let k1 = qr.qrcode_key.clone();
        let k2 = qr.qrcode_key.clone();
        let h1 = tokio::spawn(async move { auth_c1.poll_qr(&k1).await });
        tokio::time::sleep(Duration::from_millis(40)).await;
        let overlap_res = auth_c2.poll_qr(&k2).await;
        assert!(
            matches!(overlap_res, Err(SonoraError::RateLimited { .. })),
            "overlapping QR poll must be rejected, got {overlap_res:?}"
        );
        let first_res = h1.await.unwrap().unwrap();
        assert_eq!(first_res, QrPollStatus::Waiting);
        assert_eq!(
            srv_state.poll_calls.load(Ordering::SeqCst),
            1,
            "server must receive exactly 1 non-overlapping poll request"
        );

        // 2. Closing modal (`cancel_qr`) immediately cancels in-flight poll and NEVER commits credentials!
        *srv_state.poll_mode.lock().unwrap() = "success".into();
        srv_state.poll_delay_ms.store(600, Ordering::SeqCst);
        let auth_c3 = auth.clone();
        let k3 = qr.qrcode_key.clone();
        let h_cancel = tokio::spawn(async move { auth_c3.poll_qr(&k3).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let t0 = std::time::Instant::now();
        auth.cancel_qr().await;
        let cancel_res = h_cancel.await.unwrap().unwrap();
        assert_eq!(cancel_res, QrPollStatus::Cancelled);
        assert!(t0.elapsed() < Duration::from_millis(350), "cancel must abort promptly");
        assert!(keychain.load().unwrap().is_none(), "cancelled poll must not save creds");
        assert_eq!(auth.get_session().await.state, AuthLifecycleState::LoggedOut);

        // 3. Expired QR -> Retry fresh QR -> Scanned -> Success commits session & keychain.
        srv_state.poll_delay_ms.store(0, Ordering::SeqCst);
        *srv_state.poll_mode.lock().unwrap() = "expired".into();
        let qr_exp = auth.generate_qr().await.unwrap();
        assert_eq!(
            auth.poll_qr(&qr_exp.qrcode_key).await.unwrap(),
            QrPollStatus::Expired
        );

        let qr_ok = auth.generate_qr().await.unwrap();
        *srv_state.poll_mode.lock().unwrap() = "scanned".into();
        assert_eq!(
            auth.poll_qr(&qr_ok.qrcode_key).await.unwrap(),
            QrPollStatus::Scanned
        );

        *srv_state.poll_mode.lock().unwrap() = "success".into();
        let ok_res = auth.poll_qr(&qr_ok.qrcode_key).await.unwrap();
        match ok_res {
            QrPollStatus::Success { account } => assert_eq!(account.mid, 202),
            other => panic!("expected Success, got {other:?}"),
        }
        let sess = auth.get_session().await;
        assert_eq!(sess.state, AuthLifecycleState::Verified);
        assert!(sess.has_credentials);
        assert_eq!(sess.account.unwrap().uname, "Bob");
        assert!(keychain.load().unwrap().is_some());

        server_handle.abort();
    }

    #[tokio::test]
    async fn l05_account_lifecycle_local_verified_offline_expired_refresh_logout_and_restart() {
        let srv_state = Arc::new(MockAuthServerState {
            poll_calls: AtomicUsize::new(0),
            poll_mode: std::sync::Mutex::new("success".into()),
            poll_delay_ms: AtomicU64::new(0),
            nav_mode: std::sync::Mutex::new("offline".into()),
            cookie_needs_refresh: AtomicBool::new(true),
        });
        let (base, server_handle) = spawn_mock_auth_server(srv_state.clone()).await;

        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(100).await.unwrap();
        // Seed local profile + keychain credentials simulating app restart with prior Account A.
        let acc_a = AccountInfo {
            mid: 101,
            uname: "AliceCached".into(),
            face_url: "https://i0.hdslb.com/a.jpg".into(),
            face_hash: None,
            vip: VipInfo {
                status: 1,
                vip_type: 2,
                label: "大会员".into(),
            },
            updated_at: 100,
        };
        db.upsert_account(&acc_a).await.unwrap();
        db.replace_fav_folders(
            101,
            &[FavFolder {
                media_id: 1001,
                owner_mid: 101,
                account_mid: 101,
                kind: FolderKind::Created,
                title: "Alice 默认夹".into(),
                intro: String::new(),
                cover_url: None,
                cover_hash: None,
                media_count: 1,
                is_private: false,
                is_default: true,
                sort_order: 0,
                synced_at: 100,
            }],
        )
        .await
        .unwrap();

        let keychain: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
        keychain
            .save(&StoredCredentials {
                sessdata: "sess_a".into(),
                bili_jct: "jct_a".into(),
                dede_user_id: "101".into(),
                dede_user_id_ck_md5: "md5a".into(),
                refresh_token: "rt_a".into(),
            })
            .unwrap();

        let (sync_tx, mut sync_rx) = broadcast::channel(32);
        let bili = BiliClient::new_with_base_urls(&base, &base).unwrap();
        let auth = AuthManager::new_and_hydrate(
            db.clone(),
            bili.clone(),
            keychain.clone(),
            None,
            sync_tx.clone(),
        )
        .await;

        // 1. Startup hydrates immediately as `LocalProfile` (distinguished from `Verified`).
        let s0 = auth.get_session().await;
        assert_eq!(s0.state, AuthLifecycleState::LocalProfile);
        assert!(s0.has_credentials);
        assert_eq!(s0.account.as_ref().unwrap().mid, 101);

        // 2. Network unavailable -> `Offline`, preserving local profile & credentials.
        let s_off = auth.verify_session().await;
        assert_eq!(s_off.state, AuthLifecycleState::Offline);
        assert!(s_off.has_credentials);
        assert_eq!(s_off.account.as_ref().unwrap().uname, "AliceCached");
        assert!(bili.get_credentials().await.is_some());

        // 3. Network recovers -> `Verified` + cookie refresh reminder emitted!
        *srv_state.nav_mode.lock().unwrap() = "account_a".into();
        let s_ver = auth.verify_session().await;
        assert_eq!(s_ver.state, AuthLifecycleState::Verified);
        assert_eq!(s_ver.account.as_ref().unwrap().uname, "Alice");
        assert!(s_ver.needs_cookie_refresh);
        assert_eq!(s_ver.cookie_refresh_timestamp, Some(1760000000));

        let mut saw_refresh_evt = false;
        while let Ok(evt) = sync_rx.try_recv() {
            if matches!(evt, SyncEvent::CookieRefreshNeeded) {
                saw_refresh_evt = true;
            }
        }
        assert!(saw_refresh_evt, "must emit CookieRefreshNeeded event");

        // 4. Server rejects session (`-101`) -> `Expired`, clears invalid credentials, keeps cached profile.
        *srv_state.nav_mode.lock().unwrap() = "expired".into();
        let s_exp = auth.verify_session().await;
        assert_eq!(s_exp.state, AuthLifecycleState::Expired);
        assert!(!s_exp.has_credentials);
        assert_eq!(s_exp.account.as_ref().unwrap().mid, 101);
        assert!(keychain.load().unwrap().is_none());

        // 5. Simulated restart after expiry stays `Expired` (consistent across restarts).
        let auth_restarted = AuthManager::new_and_hydrate(
            db.clone(),
            BiliClient::new_with_base_urls(&base, &base).unwrap(),
            keychain.clone(),
            None,
            sync_tx.clone(),
        )
        .await;
        assert_eq!(
            auth_restarted.get_session().await.state,
            AuthLifecycleState::Expired
        );

        // 6. Logging in as Account B switches cleanly and clears Account A's remote folders.
        *srv_state.nav_mode.lock().unwrap() = "account_b".into();
        *srv_state.poll_mode.lock().unwrap() = "success".into();
        let qr = auth_restarted.generate_qr().await.unwrap();
        let login_res = auth_restarted.poll_qr(&qr.qrcode_key).await.unwrap();
        assert!(matches!(login_res, QrPollStatus::Success { .. }));
        assert!(db.list_fav_folders_for_account(101).await.unwrap().is_empty());

        // 7. Logout clears keychain, accounts & remote folders; restart remains `LoggedOut`.
        auth_restarted.logout().await.unwrap();
        assert_eq!(
            auth_restarted.get_session().await.state,
            AuthLifecycleState::LoggedOut
        );
        assert!(keychain.load().unwrap().is_none());
        assert!(db.get_latest_account().await.unwrap().is_none());

        let auth_after_logout = AuthManager::new_and_hydrate(
            db.clone(),
            BiliClient::new_with_base_urls(&base, &base).unwrap(),
            keychain.clone(),
            None,
            sync_tx,
        )
        .await;
        assert_eq!(
            auth_after_logout.get_session().await.state,
            AuthLifecycleState::LoggedOut
        );

        server_handle.abort();
    }
}
