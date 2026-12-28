use super::*;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use symphonia::core::{io::MediaSourceStream, meta::StandardTagKey, probe::Hint};

#[tauri::command]
pub async fn listening_report(
    state: State<'_, AppState>,
    start: i64,
    end: i64,
    clear: bool,
) -> Result<Vec<sonora_store::db::media::ListeningRow>, SonoraError> {
    state.db.listening(start, end, clear).await
}
#[tauri::command]
pub async fn offline_choices(
    state: State<'_, AppState>,
) -> Result<Vec<(String, String)>, SonoraError> {
    state.db.local_choices().await
}
#[tauri::command]
pub async fn link_offline(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    local: Option<String>,
) -> Result<(), SonoraError> {
    if !bvid.starts_with("BV") || cid <= 0 {
        return Err(SonoraError::InvalidInput("请指定视频分 P".into()));
    }
    state.db.link_offline(&bvid, cid, local).await
}

fn enumerate(root: &Path) -> (Vec<PathBuf>, usize) {
    let mut folders = vec![root.to_owned()];
    let mut files = vec![];
    let mut skipped = 0;
    let mut seen = std::collections::HashSet::new();
    while let Some(dir) = folders.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            skipped += 1;
            continue;
        };
        for e in entries.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            let Ok(path) = e.path().canonicalize() else {
                continue;
            };
            if !path.starts_with(root) {
                continue;
            }
            if kind.is_dir() {
                folders.push(path)
            } else if kind.is_file()
                && matches!(
                    path.extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_lowercase()
                        .as_str(),
                    "mp3" | "flac" | "m4a"
                )
            {
                files.push(path)
            }
        }
    }
    (files, skipped)
}

fn inspect(path: &Path) -> Option<(Track, Option<Vec<u8>>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    std::io::Seek::rewind(&mut file).ok()?;
    let mut probe = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            MediaSourceStream::new(Box::new(file), Default::default()),
            &Default::default(),
            &Default::default(),
        )
        .ok()?;
    let params = &probe.format.default_track()?.codec_params;
    symphonia::default::get_codecs()
        .make(params, &Default::default())
        .ok()?;
    let duration_sec = params
        .n_frames
        .zip(params.time_base)
        .map_or(0, |(n, time)| time.calc_time(n).seconds as i64);
    let mut title = path.file_stem()?.to_string_lossy().into_owned();
    let mut artist = "本地音乐".to_owned();
    let mut cover = None;
    let mut read = |meta: &symphonia::core::meta::MetadataRevision| {
        for tag in meta.tags() {
            match tag.std_key {
                Some(StandardTagKey::TrackTitle) => title = tag.value.to_string(),
                Some(StandardTagKey::Artist) => artist = tag.value.to_string(),
                _ => (),
            }
        }
        if let Some(img) = meta
            .visuals()
            .first()
            .filter(|v| v.data.len() <= 5 * 1024 * 1024)
        {
            cover = Some(img.data.to_vec())
        }
    };
    if let Some(meta) = probe.metadata.get() {
        if let Some(rev) = meta.current() {
            read(rev)
        }
    }
    if let Some(rev) = probe.format.metadata().current() {
        read(rev)
    }
    Some((
        Track {
            bvid: format!("local_{:x}", hash.finalize()),
            aid: 0,
            title,
            owner_mid: 0,
            owner_name: artist,
            cover_url: String::new(),
            cover_hash: None,
            duration_sec,
            page_count: 1,
            is_invalid: false,
            palette: None,
            updated_at: now_secs(),
        },
        cover,
    ))
}

#[tauri::command]
pub async fn scan_audio(state: State<'_, AppState>) -> Result<Option<[usize; 4]>, SonoraError> {
    let Some(folder) = rfd::AsyncFileDialog::new()
        .set_title("扫描并导入此目录及子目录中的 MP3、FLAC、M4A")
        .pick_folder()
        .await
    else {
        return Ok(None);
    };
    let root = tokio::fs::canonicalize(folder.path())
        .await
        .map_err(|_| SonoraError::InvalidInput("目录无法访问".into()))?;
    let dir = root.clone();
    let (files, mut skipped) = tokio::task::spawn_blocking(move || enumerate(&dir))
        .await
        .map_err(|_| SonoraError::InvalidInput("扫描中断".into()))?;
    let mut batch = Vec::new();
    for path in files {
        let file = path.clone();
        let Some((mut track, cover)) = tokio::task::spawn_blocking(move || inspect(&file))
            .await
            .ok()
            .flatten()
        else {
            skipped += 1;
            continue;
        };
        if let Some(bytes) = cover {
            if let Ok((key, _)) = state.artwork.store_custom_cover_bytes(bytes).await {
                track.cover_hash = Some(key)
            }
        }
        batch.push((track, path.to_string_lossy().into_owned()));
    }
    let count = batch.len();
    let (added, moved) = state
        .db
        .index_audio(&root.to_string_lossy(), batch, now_secs())
        .await?;
    Ok(Some([
        added,
        moved,
        count.saturating_sub(added + moved),
        skipped,
    ]))
}
