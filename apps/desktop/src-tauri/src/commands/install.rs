use super::*;
use std::time::Duration;
use tauri_plugin_updater::{Update, UpdaterExt};

const BASE: &str = "https://github.com/PushTracer/Sonora/releases/download";
#[derive(Default)]
pub struct Pending(tokio::sync::Mutex<Option<(Update, Vec<u8>)>>);

#[tauri::command]
pub fn update_supported() -> bool {
    cfg!(all(target_os = "windows", target_arch = "x86_64"))
        && std::env::current_exe().is_ok_and(|path| path.with_file_name("uninstall.exe").is_file())
}

fn validate_version(version: &str, state: &AppState) -> Result<(), SonoraError> {
    let status = state.updates.get_status();
    if !update_supported()
        || status.status != sonora_shared::UpdateCheckStatus::Available
        || status.latest_version.as_deref() != Some(version)
        || version.split('.').count() != 3
        || !version.split('.').all(|part| part.parse::<u32>().is_ok())
    {
        return Err(SonoraError::InvalidInput(
            "请重新检查版本。便携版与其他平台请使用发布页。".into(),
        ));
    }
    Ok(())
}
fn invalid() -> SonoraError {
    SonoraError::InvalidInput("版本、平台或签名校验失败，已停止安装".into())
}
fn network() -> SonoraError {
    SonoraError::Network("更新下载中断或文件不可用，请稍后重试".into())
}
async fn fetch(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>, SonoraError> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| network())?;
    let length = response.content_length();
    if length.is_some_and(|n| n > limit as u64) {
        return Err(invalid());
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
        if data.len().saturating_add(chunk.len()) > limit {
            return Err(invalid());
        }
        data.extend_from_slice(&chunk);
    }
    if data.is_empty() || length.is_some_and(|n| n != data.len() as u64) {
        return Err(network());
    }
    Ok(data)
}
fn package_url(version: &str) -> String {
    format!("{BASE}/v{version}/Sonora-{version}-windows-x64-setup.exe")
}
fn space_ok(available: u64, installer: u64, db: u64) -> Result<(), SonoraError> {
    let required = installer
        .saturating_mul(5)
        .saturating_add(db)
        .saturating_add(64 * 1024 * 1024);
    if available < required {
        return Err(SonoraError::Internal(
            "磁盘可用空间不足，未启动安装器".into(),
        ));
    }
    Ok(())
}
fn preflight(path: &std::path::Path, size: u64) -> Result<(), SonoraError> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let database = path
        .metadata()
        .map_err(|_| SonoraError::Database("无法读取数据库大小".into()))?
        .len();
    let exe = std::env::current_exe().map_err(|_| invalid())?;
    let temp = std::env::temp_dir();
    for target in [path, &exe, &temp] {
        if let Some(disk) = disks
            .iter()
            .filter(|d| target.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().as_os_str().len())
        {
            space_ok(
                disk.available_space(),
                size,
                if target == path { database } else { 0 },
            )?;
        }
    }
    Ok(())
}
fn busy() -> SonoraError {
    SonoraError::InvalidInput("已有更新操作进行中".into())
}

#[tauri::command]
pub async fn update_prepare(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    pending: State<'_, Pending>,
    version: String,
) -> Result<usize, SonoraError> {
    require_main(&window)?;
    validate_version(&version, &state)?;
    let mut slot = pending.0.try_lock().map_err(|_| busy())?;
    *slot = None;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(100))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 4
                && attempt.url().scheme() == "https"
                && matches!(
                    attempt.url().host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| network())?;
    let manifest = fetch(&client, &format!("{BASE}/v{version}/latest.json"), 65536).await?;
    let json: serde_json::Value = serde_json::from_slice(&manifest).map_err(|_| invalid())?;
    if json["platforms"]["windows-x86_64"]["url"] != package_url(&version) {
        return Err(invalid());
    }
    let update = app
        .updater()
        .map_err(|_| invalid())?
        .restore_update(json)
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    if update.version != version || update.download_url.as_str() != package_url(&version) {
        return Err(invalid());
    }
    let data = fetch(&client, update.download_url.as_str(), 100 * 1024 * 1024).await?;
    let size = data.len();
    let verified = tokio::task::spawn_blocking(move || {
        update.verify(&data).map_err(|_| invalid())?;
        Ok::<_, SonoraError>((update, data))
    })
    .await
    .map_err(|_| invalid())??;
    validate_version(&version, &state)?;
    *slot = Some(verified);
    Ok(size)
}

#[tauri::command]
pub async fn update_finish(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    pending: State<'_, Pending>,
    version: String,
    confirm: bool,
) -> Result<(), SonoraError> {
    require_main(&window)?;
    let mut slot = pending.0.try_lock().map_err(|_| busy())?;
    if !confirm {
        *slot = None;
        return Ok(());
    }
    validate_version(&version, &state)?;
    let (update, data) = slot.take().ok_or_else(invalid)?;
    if update.version != version {
        return Err(invalid());
    }
    let db_path = state.db.db_path().ok_or_else(invalid)?.to_owned();
    let size = data.len() as u64;
    tokio::task::spawn_blocking(move || preflight(&db_path, size))
        .await
        .map_err(|_| invalid())??;
    let session = state.audio.persisted_session_snapshot().await;
    state.db.save_playback_session(&session, now_secs()).await?;
    let dir = state
        .db
        .db_path()
        .and_then(|path| path.parent())
        .ok_or_else(invalid)?;
    let path = dir
        .join("backups")
        .join(format!("pre-install-{version}-{}.bak.sqlite", now_secs()));
    state.db.create_consistent_backup(&path).await?;
    tokio::task::spawn_blocking(move || update.install(data))
        .await
        .map_err(|_| invalid())?
        .map_err(|_| SonoraError::Internal("安装器启动失败，旧版和备份已保留".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn interrupted_or_oversized_download_cannot_be_staged() {
        use std::io::{Read, Write};
        for limit in [4, 1024] {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = server.local_addr().unwrap();
            let task = std::thread::spawn(move || {
                let (mut socket, _) = server.accept().unwrap();
                let _ = socket.read(&mut [0; 2048]);
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort",
                    )
                    .unwrap();
            });
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap();
            assert!(fetch(&client, &format!("http://{addr}/"), limit)
                .await
                .is_err());
            task.join().unwrap();
        }
        assert!(space_ok(16 * 1024 * 1024, 10 * 1024 * 1024, 1024).is_err());
        assert!(space_ok(u64::MAX, 1000, 1000).is_ok());
    }
    fn mock_app() -> tauri::App<tauri::test::MockRuntime> {
        let mut ctx = tauri::test::mock_context(tauri::test::noop_assets());
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        ctx.config_mut().plugins = serde_json::from_value(config["plugins"].clone()).unwrap();
        tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(ctx)
            .unwrap()
    }

    #[test]
    #[ignore = "release host only, requires CI installer and signed latest.json"]
    fn verify_release_signature() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/release");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("latest.json")).unwrap()).unwrap();
        let version = manifest["version"].as_str().unwrap();
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        let payload =
            std::fs::read(dir.join(format!("Sonora-{version}-windows-x64-setup.exe"))).unwrap();
        assert!(payload.starts_with(b"MZ"));
        let app = mock_app();
        let updater = app
            .updater_builder()
            .target("windows-x86_64")
            .version_comparator(|_, _| true)
            .build()
            .unwrap();
        let update = updater.restore_update(manifest).unwrap().unwrap();
        assert_eq!(update.download_url.as_str(), package_url(&update.version));
        update.verify(&payload).unwrap();
        assert!(update.verify(&payload[1..]).is_err());
    }

    #[test]
    fn official_verifier_rejects_tampering_and_version_substitution() {
        let app = mock_app();
        let updater = app
            .updater_builder()
            .target("windows-x86_64")
            .version_comparator(|_, _| true)
            .build()
            .unwrap();
        let fixture = |v: &str| {
            updater.restore_update(serde_json::json!({"version":v,"platforms":{"windows-x86_64":{"url":package_url(v),"signature":"dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRenBuT0xNc3Y2MjkwL05TOTFTQTBRQlFBQmJCaXpJVmlubnN2NHlTWG5QY21OS2dkYWU5OGZDWENHUDN4Tmhsd0JCREFOdUI2WE43S0pVV0gzR05VM0o2aU0vd2ZOUEEwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDIwMTg5CWZpbGU6c2lnbmluZy10ZXN0LnR4dAl2ZXJzaW9uOjAuNS4wClZpTHVGcG9NMGxOdUJhSEZ4NWVBUVhIVGFxSWlmSml4YnY5aUc4N3BpWlBqejNTUEI5RDlneDR3MFpHM3JMNFh6R3BTeTNoN05LMVpVOXdqVTVYTkNRPT0K"}}})).unwrap().unwrap()
        };
        let data = b"Sonora update signature check";
        let valid = fixture("0.5.0");
        valid.verify(data).unwrap();
        assert!(valid.verify(&data[1..]).is_err());
        assert!(fixture("0.6.1").verify(data).is_err());
    }
}
