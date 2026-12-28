use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sonora_shared::{
    normalize_clip_segments, normalize_clip_segments_clamped, AccountInfo, AppSettings,
    AudioCacheEntry, ClipScope, ColorPalette, DuplicateGroup, DuplicateMergeResult, FavFolder,
    FavSyncApplyOptions, FavSyncApplyResult, FavSyncCheckpoint, FavSyncCheckpointStatus,
    FavSyncPreview, FolderKind, FolderTrackItem, ImportPlaylistItem, LocalLibrarySearchHit,
    LocalLibrarySearchQuery, LocalLibrarySearchResult, LocalLibrarySortBy, LocalPlaylist,
    LocalPlaylistItem, LocalPlaylistTrackView, LyricsEntry, LyricsRevision,
    PersistedPlaybackSession, PlayHistoryEntry, PlaylistItemMetadataPatch, SchemaMigrationRecord,
    SmartPlaylist, SmartPlaylistMatchMode, SmartPlaylistRule, SmartPlaylistRuleSet, SmartRuleField,
    SmartRuleOp, SonoraError, SyncMetadataConflict, SyncRemovedCandidate, TagSummary,
    ThemeManifest, ThemePluginSource, Track, TrackClip, TrackClipSegment, TrackLoudnessInfo,
    TrackPart, TrackReplacementResult, UpdatePreferences, VipInfo, PLAYBACK_SESSION_KEY,
    UPDATE_PREFERENCES_KEY,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

pub mod backup;
pub mod history;
pub mod media;
mod replacement;
mod session;
pub mod studio;

pub const DEFAULT_LIBRARY_ID: &str = "default_library";
pub const DEFAULT_LIBRARY_TITLE: &str = "自建曲库";
pub const OFFICIAL_THEME_SOURCE_ID: &str = "official-sonora-themes";
pub const OFFICIAL_THEME_SOURCE_NAME: &str = "Sonora 官方社区主题库";
pub const OFFICIAL_THEME_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/registry.json";
pub const CURRENT_SCHEMA_VERSION: i64 = 6;
const MAX_PRE_UPGRADE_BACKUPS: usize = 10;

static ITEM_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn generate_stable_item_id() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seq = ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    format!(
        "pli_{:x}_{:08x}_{:x}_{:06x}",
        dur.as_secs(),
        dur.subsec_nanos(),
        pid,
        seq
    )
}

fn rename_for_restore(from: &Path, to: &Path) -> std::io::Result<()> {
    // Windows can briefly deny replacement after sqlx closes its worker.
    // Only retry sharing/lock violations and access denied, off the async runtime.
    for attempt in 0..=20 {
        match std::fs::rename(from, to) {
            Err(e)
                if cfg!(windows)
                    && matches!(e.raw_os_error(), Some(5 | 32 | 33))
                    && attempt < 20 =>
            {
                std::thread::sleep(Duration::from_millis(50))
            }
            result => return result,
        }
    }
    unreachable!()
}

fn replace_offline_database(dest: &Path, backup: &Path) -> std::io::Result<()> {
    use std::fs;
    let staging = dest.with_extension(format!("{}.restore", generate_stable_item_id()));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(&staging)?;
    let tmp = staging.join("snapshot");
    let mut moved = Vec::new();
    let result = (|| {
        fs::copy(backup, &tmp)?;
        // Keep the original database and its journals recoverable until commit.
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut name = dest.as_os_str().to_owned();
            name.push(suffix);
            let original = PathBuf::from(name);
            let saved = staging.join(suffix);
            match rename_for_restore(&original, &saved) {
                Ok(()) => moved.push((original, saved)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        // Same volume, single replacement. Never unlink the original first.
        rename_for_restore(&tmp, dest)
    })();
    if let Err(error) = &result {
        let _ = fs::remove_file(&tmp);
        for (original, saved) in moved.iter().rev() {
            rename_for_restore(saved, original).map_err(|e| {
                std::io::Error::new(
                    e.kind(),
                    format!(
                        "{error}; journal recovery failed, retained {}: {e}",
                        saved.display()
                    ),
                )
            })?;
        }
    } else {
        for (_, saved) in moved {
            let _ = fs::remove_file(saved);
        }
    }
    let _ = fs::remove_dir(&staging);
    result
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn now_unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn dedup_tags_preserving_order(tags: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::<String>::new();
    let mut out = Vec::new();
    for raw in tags {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn format_library_sort_by(sort_by: LocalLibrarySortBy) -> &'static str {
    match sort_by {
        LocalLibrarySortBy::AddedAtDesc => "added_at_desc",
        LocalLibrarySortBy::AddedAtAsc => "added_at_asc",
        LocalLibrarySortBy::PlayCountDesc => "play_count_desc",
        LocalLibrarySortBy::PlayCountAsc => "play_count_asc",
        LocalLibrarySortBy::OwnerNameAsc => "owner_name_asc",
        LocalLibrarySortBy::OwnerNameDesc => "owner_name_desc",
    }
}

fn parse_library_sort_by(raw: &str) -> LocalLibrarySortBy {
    match raw {
        "added_at_asc" => LocalLibrarySortBy::AddedAtAsc,
        "play_count_desc" => LocalLibrarySortBy::PlayCountDesc,
        "play_count_asc" => LocalLibrarySortBy::PlayCountAsc,
        "owner_name_asc" => LocalLibrarySortBy::OwnerNameAsc,
        "owner_name_desc" => LocalLibrarySortBy::OwnerNameDesc,
        _ => LocalLibrarySortBy::AddedAtDesc,
    }
}

fn eval_text_op(haystack: &str, op: SmartRuleOp, needle: &str) -> bool {
    let h = haystack.trim().to_lowercase();
    let n = needle.trim().to_lowercase();
    match op {
        SmartRuleOp::Contains => !n.is_empty() && h.contains(&n),
        SmartRuleOp::NotContains => n.is_empty() || !h.contains(&n),
        SmartRuleOp::Equals => h == n,
        SmartRuleOp::NotEquals => h != n,
        _ => !n.is_empty() && h.contains(&n),
    }
}

fn eval_num_op(actual: i64, op: SmartRuleOp, raw_value: &str) -> bool {
    let Ok(target) = raw_value.trim().parse::<i64>() else {
        return false;
    };
    match op {
        SmartRuleOp::Equals => actual == target,
        SmartRuleOp::NotEquals => actual != target,
        SmartRuleOp::Gt => actual > target,
        SmartRuleOp::Gte => actual >= target,
        SmartRuleOp::Lt => actual < target,
        SmartRuleOp::Lte => actual <= target,
        _ => actual >= target,
    }
}

fn eval_bool_op(actual: bool, op: SmartRuleOp, raw_value: &str) -> bool {
    match op {
        SmartRuleOp::IsTrue => actual,
        SmartRuleOp::IsFalse => !actual,
        SmartRuleOp::Equals => {
            let v = raw_value.trim().to_lowercase();
            let want = matches!(v.as_str(), "true" | "1" | "yes" | "是");
            actual == want
        }
        SmartRuleOp::NotEquals => {
            let v = raw_value.trim().to_lowercase();
            let want = matches!(v.as_str(), "true" | "1" | "yes" | "是");
            actual != want
        }
        _ => actual,
    }
}

fn eval_smart_rule(
    rule: &SmartPlaylistRule,
    playlist_id: &str,
    view: &LocalPlaylistTrackView,
    play_count: i64,
    has_clip: bool,
    is_favorited: bool,
    now: i64,
) -> bool {
    match rule.field {
        SmartRuleField::Title => {
            let eff = view
                .custom_title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&view.track.title);
            match rule.op {
                SmartRuleOp::NotContains | SmartRuleOp::NotEquals => {
                    eval_text_op(eff, rule.op, &rule.value)
                        && eval_text_op(&view.track.title, rule.op, &rule.value)
                }
                _ => {
                    eval_text_op(eff, rule.op, &rule.value)
                        || eval_text_op(&view.track.title, rule.op, &rule.value)
                }
            }
        }
        SmartRuleField::Artist => {
            let eff = view
                .custom_artist
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&view.track.owner_name);
            eval_text_op(eff, rule.op, &rule.value)
        }
        SmartRuleField::Album => {
            let album = view.custom_album.as_deref().unwrap_or("");
            eval_text_op(album, rule.op, &rule.value)
        }
        SmartRuleField::OwnerName => eval_text_op(&view.track.owner_name, rule.op, &rule.value),
        SmartRuleField::Tag => {
            let needle = rule.value.trim().to_lowercase();
            match rule.op {
                SmartRuleOp::Contains => {
                    !needle.is_empty()
                        && view
                            .tags
                            .iter()
                            .any(|t| t.trim().to_lowercase().contains(&needle))
                }
                SmartRuleOp::NotContains => {
                    needle.is_empty()
                        || !view
                            .tags
                            .iter()
                            .any(|t| t.trim().to_lowercase().contains(&needle))
                }
                SmartRuleOp::Equals => {
                    !needle.is_empty()
                        && view.tags.iter().any(|t| t.trim().to_lowercase() == needle)
                }
                SmartRuleOp::NotEquals => {
                    needle.is_empty()
                        || !view.tags.iter().any(|t| t.trim().to_lowercase() == needle)
                }
                _ => {
                    !needle.is_empty()
                        && view.tags.iter().any(|t| t.trim().to_lowercase() == needle)
                }
            }
        }
        SmartRuleField::PlaylistId => eval_text_op(playlist_id, rule.op, &rule.value),
        SmartRuleField::DurationSec => eval_num_op(view.track.duration_sec, rule.op, &rule.value),
        SmartRuleField::PlayCount => eval_num_op(play_count, rule.op, &rule.value),
        SmartRuleField::AddedWithinDays => {
            let Ok(days) = rule.value.trim().parse::<i64>() else {
                return false;
            };
            let cutoff = now.saturating_sub(days.max(0).saturating_mul(86_400));
            match rule.op {
                SmartRuleOp::NotEquals | SmartRuleOp::Gt | SmartRuleOp::Gte => {
                    view.added_at < cutoff
                }
                _ => view.added_at >= cutoff,
            }
        }
        SmartRuleField::HasClip => eval_bool_op(has_clip, rule.op, &rule.value),
        SmartRuleField::IsFavorited => eval_bool_op(is_favorited, rule.op, &rule.value),
        SmartRuleField::IsMultiPart => {
            eval_bool_op(view.track.page_count > 1, rule.op, &rule.value)
        }
    }
}

fn encode_tags_json(tags: &[String]) -> String {
    let cleaned: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    serde_json::to_string(&cleaned).unwrap_or_else(|_| "[]".to_string())
}

fn decode_tags_json(raw: Option<String>) -> Vec<String> {
    raw.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

fn row_to_fav_folder(r: sqlx::sqlite::SqliteRow) -> FavFolder {
    let kind_str: String = r.get("kind");
    let is_priv: i32 = r.get("is_private");
    let is_def: i32 = r.try_get("is_default").unwrap_or(0);
    let account_mid: i64 = r
        .try_get("account_mid")
        .unwrap_or_else(|_| r.get("owner_mid"));
    FavFolder {
        media_id: r.get("media_id"),
        owner_mid: r.get("owner_mid"),
        account_mid,
        kind: FolderKind::from_db_str(&kind_str),
        title: r.get("title"),
        intro: r.get("intro"),
        cover_url: r.get("cover_url"),
        cover_hash: r.get("cover_hash"),
        media_count: r.get("media_count"),
        is_private: is_priv != 0,
        is_default: is_def != 0,
        sort_order: r.get("sort_order"),
        synced_at: r.get("synced_at"),
    }
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS accounts (
    mid            INTEGER PRIMARY KEY,
    uname          TEXT NOT NULL,
    face_url       TEXT NOT NULL,
    face_hash      TEXT,
    vip_status     INTEGER NOT NULL DEFAULT 0,
    vip_type       INTEGER NOT NULL DEFAULT 0,
    vip_label      TEXT NOT NULL DEFAULT '',
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS fav_folders (
    media_id       INTEGER PRIMARY KEY,
    owner_mid      INTEGER NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('created', 'collected', 'season')),
    title          TEXT NOT NULL,
    intro          TEXT NOT NULL DEFAULT '',
    cover_url      TEXT,
    cover_hash     TEXT,
    media_count    INTEGER NOT NULL DEFAULT 0,
    is_private     INTEGER NOT NULL DEFAULT 0,
    sort_order     INTEGER NOT NULL DEFAULT 0,
    synced_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tracks (
    bvid           TEXT PRIMARY KEY,
    aid            INTEGER NOT NULL,
    title          TEXT NOT NULL,
    owner_mid      INTEGER NOT NULL,
    owner_name     TEXT NOT NULL,
    cover_url      TEXT NOT NULL,
    cover_hash     TEXT,
    duration_sec   INTEGER NOT NULL,
    page_count     INTEGER NOT NULL DEFAULT 1,
    is_invalid     INTEGER NOT NULL DEFAULT 0,
    palette_json   TEXT,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS track_parts (
    bvid           TEXT NOT NULL REFERENCES tracks(bvid) ON DELETE CASCADE,
    cid            INTEGER NOT NULL,
    page_num       INTEGER NOT NULL,
    part_title     TEXT NOT NULL,
    duration_sec   INTEGER NOT NULL,
    PRIMARY KEY (bvid, cid)
);

CREATE TABLE IF NOT EXISTS folder_tracks (
    media_id       INTEGER NOT NULL REFERENCES fav_folders(media_id) ON DELETE CASCADE,
    bvid           TEXT NOT NULL REFERENCES tracks(bvid) ON DELETE CASCADE,
    position       INTEGER NOT NULL,
    fav_time       INTEGER NOT NULL,
    PRIMARY KEY (media_id, bvid)
);
CREATE INDEX IF NOT EXISTS idx_folder_tracks_pos ON folder_tracks(media_id, position);

CREATE TABLE IF NOT EXISTS local_playlists (
    id             TEXT PRIMARY KEY,
    title          TEXT NOT NULL,
    description    TEXT NOT NULL DEFAULT '',
    cover_hash     TEXT,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS local_playlist_items (
    playlist_id    TEXT NOT NULL REFERENCES local_playlists(id) ON DELETE CASCADE,
    bvid           TEXT NOT NULL,
    cid            INTEGER NOT NULL,
    custom_title   TEXT,
    position       INTEGER NOT NULL,
    added_at       INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, position)
);

CREATE TABLE IF NOT EXISTS lyrics_cache (
    track_key      TEXT PRIMARY KEY,
    source         TEXT NOT NULL,
    format         TEXT NOT NULL,
    content        TEXT NOT NULL,
    offset_ms      INTEGER NOT NULL DEFAULT 0,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS lyrics_user_drafts (
    track_key      TEXT PRIMARY KEY,
    format         TEXT NOT NULL,
    content        TEXT NOT NULL,
    offset_ms      INTEGER NOT NULL DEFAULT 0,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS lyrics_revisions (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    track_key      TEXT NOT NULL,
    source         TEXT NOT NULL,
    format         TEXT NOT NULL,
    content        TEXT NOT NULL,
    offset_ms      INTEGER NOT NULL DEFAULT 0,
    note           TEXT NOT NULL DEFAULT '',
    created_at     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_lyrics_revisions_key ON lyrics_revisions(track_key, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS play_history (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    bvid           TEXT NOT NULL,
    cid            INTEGER NOT NULL,
    title          TEXT NOT NULL,
    owner_name     TEXT NOT NULL,
    cover_hash     TEXT,
    played_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_play_history_time ON play_history(played_at DESC);

CREATE TABLE IF NOT EXISTS audio_cache_entries (
    cache_key      TEXT PRIMARY KEY,
    file_path      TEXT NOT NULL,
    total_bytes    INTEGER NOT NULL,
    cached_bytes   INTEGER NOT NULL,
    chunk_bitmap   BLOB NOT NULL,
    last_access_at INTEGER NOT NULL,
    resource_etag  TEXT
);

CREATE TABLE IF NOT EXISTS app_settings (
    key            TEXT PRIMARY KEY,
    value_json     TEXT NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS track_clips (
    track_key      TEXT PRIMARY KEY,
    bvid           TEXT NOT NULL,
    cid            INTEGER NOT NULL,
    segments_json  TEXT NOT NULL,
    updated_at     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_track_clips_bvid ON track_clips(bvid);

CREATE TABLE IF NOT EXISTS installed_themes (
    id             TEXT PRIMARY KEY,
    manifest_json  TEXT NOT NULL,
    source_url     TEXT,
    installed_at   INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS theme_sources (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL,
    url            TEXT NOT NULL,
    enabled        INTEGER NOT NULL DEFAULT 1,
    is_official    INTEGER NOT NULL DEFAULT 0,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS track_loudness (
    track_key            TEXT PRIMARY KEY,
    album_key            TEXT NOT NULL,
    integrated_lufs      REAL,
    true_peak_dbtp       REAL NOT NULL,
    true_peak_linear     REAL NOT NULL,
    loudness_range_lu    REAL NOT NULL DEFAULT 0.0,
    block_histogram_json TEXT NOT NULL DEFAULT '[]',
    updated_at           INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_track_loudness_album ON track_loudness(album_key);
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePrefsLoad {
    Missing,
    Present(UpdatePreferences),
    Corrupted(String),
}

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
    db_path: Option<PathBuf>,
    playlist_write_lock: Arc<tokio::sync::Mutex<()>>,
}

fn db_err(e: sqlx::Error) -> SonoraError {
    SonoraError::Database(e.to_string())
}

impl Database {
    pub async fn open(path: &Path) -> Result<Self, SonoraError> {
        Self::open_internal(path, None).await
    }

    async fn open_internal(path: &Path, fail_on_version: Option<i64>) -> Result<Self, SonoraError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SonoraError::Database(format!("failed to create db dir: {e}")))?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .map_err(db_err)?;

        let db = Self {
            pool,
            db_path: Some(path.to_path_buf()),
            playlist_write_lock: Arc::new(tokio::sync::Mutex::new(())),
        };
        db.migrate_with_hook(fail_on_version).await?;
        Ok(db)
    }

    pub async fn open_in_memory() -> Result<Self, SonoraError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .map_err(db_err)?
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(db_err)?;
        let db = Self {
            pool,
            db_path: None,
            playlist_write_lock: Arc::new(tokio::sync::Mutex::new(())),
        };
        db.migrate_with_hook(None).await?;
        Ok(db)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub async fn schema_version(&self) -> Result<i64, SonoraError> {
        let user_ver: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;
        let has_table: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        if has_table > 0 {
            let max_mig: Option<i64> =
                sqlx::query_scalar("SELECT MAX(version) FROM schema_migrations")
                    .fetch_one(&self.pool)
                    .await
                    .map_err(db_err)?;
            return Ok(user_ver.max(max_mig.unwrap_or(0)));
        }
        Ok(user_ver)
    }

    pub async fn list_schema_migrations(&self) -> Result<Vec<SchemaMigrationRecord>, SonoraError> {
        let rows = sqlx::query(
            "SELECT version, name, applied_at FROM schema_migrations ORDER BY version ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(|r| SchemaMigrationRecord {
                version: r.get("version"),
                name: r.get("name"),
                applied_at: r.get("applied_at"),
            })
            .collect())
    }

    pub async fn check_foreign_keys(&self) -> Result<(), SonoraError> {
        let violations = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        if violations.is_empty() {
            return Ok(());
        }
        let details: Vec<String> = violations
            .iter()
            .take(5)
            .map(|r| {
                let table: String = r.try_get(0).unwrap_or_default();
                let rowid: i64 = r.try_get(1).unwrap_or(-1);
                let parent: String = r.try_get(2).unwrap_or_default();
                format!("{table}(rowid={rowid}) -> {parent}")
            })
            .collect();
        Err(SonoraError::Database(format!(
            "SQLite foreign_key_check failed ({} violation(s)): {}",
            violations.len(),
            details.join(", ")
        )))
    }

    /// Creates a WAL-consistent online SQLite backup using `VACUUM INTO`, verifying integrity.
    pub async fn create_consistent_backup(&self, dest: &Path) -> Result<PathBuf, SonoraError> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SonoraError::Database(format!("failed to create backup dir: {e}")))?;
        }
        if dest.exists() {
            let _ = std::fs::remove_file(dest);
        }
        let dest_str = dest.to_string_lossy().to_string();
        sqlx::query("VACUUM INTO ?1")
            .bind(&dest_str)
            .execute(&self.pool)
            .await
            .map_err(|e| SonoraError::Database(format!("VACUUM INTO backup failed: {e}")))?;

        Self::verify_sqlite_file_integrity(dest).await?;
        Ok(dest.to_path_buf())
    }

    /// Validates an existing SQLite file with `PRAGMA integrity_check`.
    pub async fn verify_sqlite_file_integrity(file_path: &Path) -> Result<(), SonoraError> {
        let meta = std::fs::metadata(file_path).map_err(|e| {
            SonoraError::Database(format!("backup file missing or unreadable: {e}"))
        })?;
        if meta.len() == 0 {
            return Err(SonoraError::Database("backup file is empty".into()));
        }
        let opts = SqliteConnectOptions::new()
            .filename(file_path)
            .read_only(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .map_err(db_err)?;
        let res: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&pool)
            .await
            .map_err(db_err)?;
        pool.close().await;
        if res.trim().eq_ignore_ascii_case("ok") {
            Ok(())
        } else {
            Err(SonoraError::Database(format!(
                "SQLite integrity_check failed: {res}"
            )))
        }
    }

    /// Offline restore only. All application pools must already be closed.
    pub async fn restore_from_backup(
        db_path: &Path,
        backup_path: &Path,
    ) -> Result<(), SonoraError> {
        Self::verify_sqlite_file_integrity(backup_path).await?;
        let dest = db_path.to_owned();
        let backup = backup_path.to_owned();
        tokio::task::spawn_blocking(move || replace_offline_database(&dest, &backup))
            .await
            .map_err(|e| SonoraError::Database(format!("restore worker failed: {e}")))?
            .map_err(|e| SonoraError::Database(format!("restore failed: {e}")))
    }

    fn backup_dir_for(db_path: &Path) -> PathBuf {
        db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("backups")
    }

    fn prune_old_backups(backup_dir: &Path, max_keep: usize) {
        let Ok(entries) = std::fs::read_dir(backup_dir) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let name = path.file_name()?.to_str()?;
                if !name.ends_with(".bak.sqlite") {
                    return None;
                }
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, path))
            })
            .collect();
        if files.len() <= max_keep {
            return;
        }
        files.sort_by_key(|(m, _)| *m);
        let remove_count = files.len().saturating_sub(max_keep);
        for (_, p) in files.into_iter().take(remove_count) {
            let _ = std::fs::remove_file(p);
        }
    }

    pub async fn migrate(&self) -> Result<(), SonoraError> {
        self.migrate_with_hook(None).await
    }

    async fn migrate_with_hook(&self, fail_on_version: Option<i64>) -> Result<(), SonoraError> {
        let current_version = self.schema_version().await?;
        if current_version > CURRENT_SCHEMA_VERSION {
            return Err(SonoraError::Database(format!(
                "database schema version v{current_version} is newer than supported v{CURRENT_SCHEMA_VERSION}"
            )));
        }

        // Only back up existing file-backed databases that already hold user tables and need upgrading.
        if current_version < CURRENT_SCHEMA_VERSION {
            if let Some(ref db_path) = self.db_path {
                let existing_tables: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name != 'schema_migrations'",
                )
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;

                if existing_tables > 0 {
                    let backup_dir = Self::backup_dir_for(db_path);
                    let stem = db_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("sonora");
                    let backup_name = format!(
                        "{stem}.v{current_version}_to_v{CURRENT_SCHEMA_VERSION}.{}.bak.sqlite",
                        now_unix_millis()
                    );
                    let backup_path = backup_dir.join(backup_name);
                    self.create_consistent_backup(&backup_path).await?;
                    Self::prune_old_backups(&backup_dir, MAX_PRE_UPGRADE_BACKUPS);
                }
            }
        }

        if current_version < 1 {
            self.apply_migration_v1(fail_on_version == Some(1)).await?;
        }
        if current_version < 2 {
            self.apply_migration_v2(fail_on_version == Some(2)).await?;
        }
        if current_version < 3 {
            self.apply_migration_v3(fail_on_version == Some(3)).await?;
        }
        if current_version < 4 {
            self.apply_migration_v4(fail_on_version == Some(4)).await?;
        }
        if current_version < 5 {
            self.apply_migration_v5(fail_on_version == Some(5)).await?;
        }

        if current_version < 6 {
            let mut tx = self.pool.begin().await.map_err(db_err)?;
            sqlx::query("CREATE TABLE replacement_undo(id INTEGER PRIMARY KEY CHECK(id=1),old TEXT,new TEXT,cid INTEGER,items TEXT,prev TEXT,next TEXT)").execute(&mut *tx).await.map_err(db_err)?;
            sqlx::query("CREATE TABLE local_media(bvid TEXT PRIMARY KEY REFERENCES tracks(bvid) ON DELETE CASCADE,root TEXT NOT NULL,path TEXT NOT NULL)").execute(&mut *tx).await.map_err(db_err)?;
            sqlx::query("CREATE TABLE offline_links(bvid TEXT,cid INTEGER,local TEXT REFERENCES local_media(bvid) ON DELETE CASCADE,PRIMARY KEY(bvid,cid))").execute(&mut *tx).await.map_err(db_err)?;
            sqlx::query("CREATE TABLE listening(bucket INTEGER NOT NULL,bvid TEXT NOT NULL,cid INTEGER NOT NULL,title TEXT NOT NULL,artist TEXT NOT NULL,played_us INTEGER NOT NULL,PRIMARY KEY(bucket,bvid,cid))").execute(&mut *tx).await.map_err(db_err)?;
            if fail_on_version == Some(6) {
                return Err(SonoraError::Database(
                    "injected migration failure v6".into(),
                ));
            }
            Self::record_migration_tx(&mut tx, 6, "006_library_and_listening").await?;
            tx.commit().await.map_err(db_err)?;
        }
        // Verify foreign key integrity after migration completes.
        self.check_foreign_keys().await?;
        Ok(())
    }

    async fn record_migration_tx(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        version: i64,
        name: &str,
    ) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS schema_migrations (
                version    INTEGER PRIMARY KEY,
                name       TEXT NOT NULL,
                applied_at INTEGER NOT NULL
            )
            "#,
        )
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;

        sqlx::query(
            "INSERT OR REPLACE INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
        )
        .bind(version)
        .bind(name)
        .bind(now_unix_secs())
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;

        let pragma_sql = format!("PRAGMA user_version = {version}");
        sqlx::query(&pragma_sql)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn apply_migration_v1(&self, inject_failure: bool) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        for stmt in SCHEMA_SQL.split(';') {
            let trimmed = stmt.trim();
            if !trimmed.is_empty() {
                sqlx::query(trimmed)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        // Backwards-compatible column upgrade for existing databases created before P06.
        let cols = sqlx::query("PRAGMA table_info(audio_cache_entries)")
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
        if !cols
            .iter()
            .any(|r| r.get::<String, _>("name") == "resource_etag")
        {
            sqlx::query("ALTER TABLE audio_cache_entries ADD COLUMN resource_etag TEXT")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
        if inject_failure {
            return Err(SonoraError::Database(
                "injected mid-migration failure at v1".into(),
            ));
        }
        Self::record_migration_tx(&mut tx, 1, "001_initial_schema").await?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// V2: Adds stable `item_id`, `segment_id` (virtual tracks), and searchable metadata
    /// (`custom_artist`, `custom_album`, `tags_json`) to `local_playlist_items` while preserving
    /// all legacy rows and maintaining `UNIQUE (playlist_id, position)`.
    async fn apply_migration_v2(&self, inject_failure: bool) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let cols = sqlx::query("PRAGMA table_info(local_playlist_items)")
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
        let has_item_id = cols.iter().any(|r| r.get::<String, _>("name") == "item_id");

        if !has_item_id {
            sqlx::query(
                r#"
                CREATE TABLE local_playlist_items_v2 (
                    item_id        TEXT PRIMARY KEY,
                    playlist_id    TEXT NOT NULL REFERENCES local_playlists(id) ON DELETE CASCADE,
                    bvid           TEXT NOT NULL,
                    cid            INTEGER NOT NULL,
                    segment_id     TEXT,
                    custom_title   TEXT,
                    custom_artist  TEXT,
                    custom_album   TEXT,
                    tags_json      TEXT NOT NULL DEFAULT '[]',
                    position       INTEGER NOT NULL,
                    added_at       INTEGER NOT NULL,
                    UNIQUE (playlist_id, position)
                )
                "#,
            )
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

            sqlx::query(
                r#"
                INSERT INTO local_playlist_items_v2 (
                    item_id, playlist_id, bvid, cid, segment_id,
                    custom_title, custom_artist, custom_album, tags_json,
                    position, added_at
                )
                SELECT
                    'pli_' || lower(hex(randomblob(12))),
                    playlist_id, bvid, cid, NULL,
                    custom_title, NULL, NULL, '[]',
                    position, added_at
                FROM local_playlist_items
                ORDER BY playlist_id ASC, position ASC
                "#,
            )
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

            if inject_failure {
                return Err(SonoraError::Database(
                    "injected mid-migration failure at v2".into(),
                ));
            }

            sqlx::query("DROP TABLE local_playlist_items")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;

            sqlx::query("ALTER TABLE local_playlist_items_v2 RENAME TO local_playlist_items")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        } else if inject_failure {
            return Err(SonoraError::Database(
                "injected mid-migration failure at v2".into(),
            ));
        }

        for idx_sql in [
            "CREATE INDEX IF NOT EXISTS idx_local_playlist_items_playlist_pos ON local_playlist_items(playlist_id, position)",
            "CREATE INDEX IF NOT EXISTS idx_local_playlist_items_bvid_cid ON local_playlist_items(bvid, cid)",
            "CREATE INDEX IF NOT EXISTS idx_local_playlist_items_added_at ON local_playlist_items(added_at DESC)",
        ] {
            sqlx::query(idx_sql).execute(&mut *tx).await.map_err(db_err)?;
        }

        Self::record_migration_tx(&mut tx, 2, "002_stable_item_ids_and_metadata").await?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// V3: Adds `track_play_stats` (backfilled from `play_history`) and indexes powering
    /// sub-50ms 10,000-track local library search and sorting (L03).
    async fn apply_migration_v3(&self, inject_failure: bool) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        for stmt in [
            r#"
            CREATE TABLE IF NOT EXISTS track_play_stats (
                bvid           TEXT NOT NULL,
                cid            INTEGER NOT NULL DEFAULT 0,
                play_count     INTEGER NOT NULL DEFAULT 0,
                last_played_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (bvid, cid)
            )
            "#,
            "CREATE INDEX IF NOT EXISTS idx_track_play_stats_count ON track_play_stats(play_count DESC)",
            "CREATE INDEX IF NOT EXISTS idx_play_history_bvid_cid ON play_history(bvid, cid)",
            "CREATE INDEX IF NOT EXISTS idx_tracks_owner_name ON tracks(owner_name COLLATE NOCASE)",
            "CREATE INDEX IF NOT EXISTS idx_tracks_title ON tracks(title COLLATE NOCASE)",
            "CREATE INDEX IF NOT EXISTS idx_track_parts_bvid_cid ON track_parts(bvid, cid)",
        ] {
            sqlx::query(stmt).execute(&mut *tx).await.map_err(db_err)?;
        }

        // Backfill per-part stats (cid > 0) and video-level aggregate stats (cid = 0).
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO track_play_stats (bvid, cid, play_count, last_played_at)
            SELECT bvid, cid, COUNT(*), MAX(played_at)
            FROM play_history
            WHERE cid > 0
            GROUP BY bvid, cid
            "#,
        )
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query(
            r#"
            INSERT OR REPLACE INTO track_play_stats (bvid, cid, play_count, last_played_at)
            SELECT bvid, 0, COUNT(*), MAX(played_at)
            FROM play_history
            GROUP BY bvid
            "#,
        )
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if inject_failure {
            return Err(SonoraError::Database(
                "injected mid-migration failure at v3".into(),
            ));
        }

        Self::record_migration_tx(&mut tx, 3, "003_play_stats_and_search_indexes").await?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// V4: Adds account-isolated folder ownership (`account_mid`, `is_default`), persistent
    /// `local_favorites`, resumable `fav_sync_checkpoints`, and `playlist_sync_links` (L04/L05).
    async fn apply_migration_v4(&self, inject_failure: bool) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let cols = sqlx::query("PRAGMA table_info(fav_folders)")
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
        if !cols
            .iter()
            .any(|r| r.get::<String, _>("name") == "account_mid")
        {
            sqlx::query(
                "ALTER TABLE fav_folders ADD COLUMN account_mid INTEGER NOT NULL DEFAULT 0",
            )
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            sqlx::query("UPDATE fav_folders SET account_mid = owner_mid WHERE account_mid = 0")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
        if !cols
            .iter()
            .any(|r| r.get::<String, _>("name") == "is_default")
        {
            sqlx::query("ALTER TABLE fav_folders ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        for stmt in [
            "CREATE INDEX IF NOT EXISTS idx_fav_folders_account_mid ON fav_folders(account_mid, kind, sort_order)",
            r#"
            CREATE TABLE IF NOT EXISTS local_favorites (
                bvid        TEXT PRIMARY KEY,
                cid         INTEGER NOT NULL DEFAULT 0,
                aid         INTEGER NOT NULL DEFAULT 0,
                added_at    INTEGER NOT NULL
            )
            "#,
            "CREATE INDEX IF NOT EXISTS idx_local_favorites_added ON local_favorites(added_at DESC)",
            r#"
            CREATE TABLE IF NOT EXISTS fav_sync_checkpoints (
                account_mid         INTEGER NOT NULL,
                media_id            INTEGER NOT NULL,
                kind                TEXT NOT NULL,
                target_playlist_id  TEXT,
                last_completed_page INTEGER NOT NULL DEFAULT 0,
                has_more            INTEGER NOT NULL DEFAULT 1,
                staged_items_json   TEXT NOT NULL DEFAULT '[]',
                status              TEXT NOT NULL DEFAULT 'in_progress',
                last_error          TEXT,
                updated_at          INTEGER NOT NULL,
                PRIMARY KEY (account_mid, media_id)
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS playlist_sync_links (
                playlist_id    TEXT PRIMARY KEY REFERENCES local_playlists(id) ON DELETE CASCADE,
                account_mid    INTEGER NOT NULL,
                media_id       INTEGER NOT NULL,
                kind           TEXT NOT NULL,
                folder_title   TEXT NOT NULL DEFAULT '',
                last_synced_at INTEGER NOT NULL DEFAULT 0
            )
            "#,
        ] {
            sqlx::query(stmt).execute(&mut *tx).await.map_err(db_err)?;
        }

        if inject_failure {
            return Err(SonoraError::Database(
                "injected mid-migration failure at v4".into(),
            ));
        }

        Self::record_migration_tx(&mut tx, 4, "004_favorites_sync_and_account_isolation").await?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// V5: Adds `custom_cover_hash` to `local_playlist_items` and `smart_playlists` table (L07).
    async fn apply_migration_v5(&self, inject_failure: bool) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let cols = sqlx::query("PRAGMA table_info(local_playlist_items)")
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
        if !cols
            .iter()
            .any(|r| r.get::<String, _>("name") == "custom_cover_hash")
        {
            sqlx::query("ALTER TABLE local_playlist_items ADD COLUMN custom_cover_hash TEXT")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS smart_playlists (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                description   TEXT NOT NULL DEFAULT '',
                rules_json    TEXT NOT NULL,
                sort_by       TEXT NOT NULL DEFAULT 'added_at_desc',
                limit_count   INTEGER,
                created_at    INTEGER NOT NULL,
                updated_at    INTEGER NOT NULL
            )
            "#,
        )
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if inject_failure {
            return Err(SonoraError::Database(
                "injected mid-migration failure at v5".into(),
            ));
        }

        Self::record_migration_tx(&mut tx, 5, "005_custom_covers_and_smart_playlists").await?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    // ---- Accounts (metadata only; NO cookies/tokens ever) ----

    pub async fn upsert_account(&self, account: &AccountInfo) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO accounts (mid, uname, face_url, face_hash, vip_status, vip_type, vip_label, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(mid) DO UPDATE SET
                uname = excluded.uname,
                face_url = excluded.face_url,
                face_hash = COALESCE(excluded.face_hash, accounts.face_hash),
                vip_status = excluded.vip_status,
                vip_type = excluded.vip_type,
                vip_label = excluded.vip_label,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(account.mid)
        .bind(&account.uname)
        .bind(&account.face_url)
        .bind(&account.face_hash)
        .bind(account.vip.status)
        .bind(account.vip.vip_type)
        .bind(&account.vip.label)
        .bind(account.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_latest_account(&self) -> Result<Option<AccountInfo>, SonoraError> {
        let row = sqlx::query(
            "SELECT mid, uname, face_url, face_hash, vip_status, vip_type, vip_label, updated_at FROM accounts ORDER BY updated_at DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(row.map(|r| AccountInfo {
            mid: r.get("mid"),
            uname: r.get("uname"),
            face_url: r.get("face_url"),
            face_hash: r.get("face_hash"),
            vip: VipInfo {
                status: r.get("vip_status"),
                vip_type: r.get("vip_type"),
                label: r.get("vip_label"),
            },
            updated_at: r.get("updated_at"),
        }))
    }

    pub async fn clear_accounts(&self) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM accounts")
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    /// Resolves the original remote cover/avatar URL for a given MD5 cover hash (used by `sonora-img://`).
    pub async fn get_cover_url_by_hash(&self, hash: &str) -> Result<Option<String>, SonoraError> {
        if let Some(row) = sqlx::query(
            "SELECT cover_url FROM tracks WHERE cover_hash = ?1 AND cover_url != '' LIMIT 1",
        )
        .bind(hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?
        {
            return Ok(Some(row.get("cover_url")));
        }

        if let Some(row) = sqlx::query(
            "SELECT cover_url FROM fav_folders WHERE cover_hash = ?1 AND cover_url IS NOT NULL AND cover_url != '' LIMIT 1",
        )
        .bind(hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?
        {
            return Ok(Some(row.get("cover_url")));
        }

        if let Some(row) = sqlx::query(
            "SELECT face_url FROM accounts WHERE face_hash = ?1 AND face_url != '' LIMIT 1",
        )
        .bind(hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?
        {
            return Ok(Some(row.get("face_url")));
        }

        Ok(None)
    }

    // ---- Favorite folders (account-isolated) ----

    pub async fn replace_fav_folders(
        &self,
        account_mid: i64,
        folders: &[FavFolder],
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        for folder in folders {
            let effective_account_mid = if folder.account_mid > 0 {
                folder.account_mid
            } else {
                account_mid
            };
            sqlx::query(
                r#"
                INSERT INTO fav_folders (media_id, owner_mid, account_mid, kind, title, intro, cover_url, cover_hash, media_count, is_private, is_default, sort_order, synced_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ON CONFLICT(media_id) DO UPDATE SET
                    owner_mid = excluded.owner_mid,
                    account_mid = excluded.account_mid,
                    kind = excluded.kind,
                    title = excluded.title,
                    intro = excluded.intro,
                    cover_url = excluded.cover_url,
                    cover_hash = COALESCE(excluded.cover_hash, fav_folders.cover_hash),
                    media_count = excluded.media_count,
                    is_private = excluded.is_private,
                    is_default = excluded.is_default,
                    sort_order = excluded.sort_order,
                    synced_at = excluded.synced_at
                "#,
            )
            .bind(folder.media_id)
            .bind(folder.owner_mid)
            .bind(effective_account_mid)
            .bind(folder.kind.as_str())
            .bind(&folder.title)
            .bind(&folder.intro)
            .bind(&folder.cover_url)
            .bind(&folder.cover_hash)
            .bind(folder.media_count)
            .bind(i32::from(folder.is_private))
            .bind(i32::from(folder.is_default))
            .bind(folder.sort_order)
            .bind(folder.synced_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        // Remove folders no longer present for this synced account (covers created, collected, and seasons).
        if folders.is_empty() {
            sqlx::query("DELETE FROM fav_folders WHERE account_mid = ?1")
                .bind(account_mid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        } else {
            let keep: Vec<String> = folders.iter().map(|f| f.media_id.to_string()).collect();
            let placeholders = keep.join(",");
            let sql = format!(
                "DELETE FROM fav_folders WHERE account_mid = ?1 AND media_id NOT IN ({placeholders})"
            );
            sqlx::query(&sql)
                .bind(account_mid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn list_fav_folders(&self) -> Result<Vec<FavFolder>, SonoraError> {
        let rows = sqlx::query(
            "SELECT media_id, owner_mid, account_mid, kind, title, intro, cover_url, cover_hash, media_count, is_private, is_default, sort_order, synced_at FROM fav_folders ORDER BY is_default DESC, kind ASC, sort_order ASC, media_id ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows.into_iter().map(row_to_fav_folder).collect())
    }

    pub async fn list_fav_folders_for_account(
        &self,
        account_mid: i64,
    ) -> Result<Vec<FavFolder>, SonoraError> {
        let rows = sqlx::query(
            "SELECT media_id, owner_mid, account_mid, kind, title, intro, cover_url, cover_hash, media_count, is_private, is_default, sort_order, synced_at FROM fav_folders WHERE account_mid = ?1 ORDER BY is_default DESC, kind ASC, sort_order ASC, media_id ASC",
        )
        .bind(account_mid)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows.into_iter().map(row_to_fav_folder).collect())
    }

    pub async fn get_default_fav_folder(
        &self,
        account_mid: i64,
    ) -> Result<Option<FavFolder>, SonoraError> {
        let row = sqlx::query(
            "SELECT media_id, owner_mid, account_mid, kind, title, intro, cover_url, cover_hash, media_count, is_private, is_default, sort_order, synced_at FROM fav_folders WHERE account_mid = ?1 AND kind = 'created' ORDER BY is_default DESC, sort_order ASC, media_id ASC LIMIT 1",
        )
        .bind(account_mid)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(row.map(row_to_fav_folder))
    }

    pub async fn delete_fav_folder(&self, media_id: i64) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM fav_folders WHERE media_id = ?1")
            .bind(media_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    /// Clears all remote Bilibili account state belonging to accounts other than `active_mid`.
    /// Never touches local playlists, local favorites, clips, or lyrics.
    pub async fn clear_remote_state_for_other_accounts(
        &self,
        active_mid: i64,
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM fav_folders WHERE account_mid != ?1")
            .bind(active_mid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        sqlx::query("DELETE FROM fav_sync_checkpoints WHERE account_mid != ?1")
            .bind(active_mid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        sqlx::query("DELETE FROM accounts WHERE mid != ?1")
            .bind(active_mid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Clears all remote Bilibili folders and sync checkpoints (used on logout).
    /// Preserves local playlists, local favorites, clips, and lyrics.
    pub async fn clear_all_remote_fav_state(&self) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM fav_folders")
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        sqlx::query("DELETE FROM fav_sync_checkpoints")
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn list_folder_track_bvids(&self, media_id: i64) -> Result<Vec<String>, SonoraError> {
        let rows =
            sqlx::query("SELECT bvid FROM folder_tracks WHERE media_id = ?1 ORDER BY position ASC")
                .bind(media_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
        Ok(rows.into_iter().map(|r| r.get("bvid")).collect())
    }

    pub async fn set_folder_track_membership(
        &self,
        media_id: i64,
        track: Option<&Track>,
        bvid: &str,
        present: bool,
        now: i64,
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let folder_exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM fav_folders WHERE media_id = ?1")
                .bind(media_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(db_err)?;
        if folder_exists == 0 {
            tx.commit().await.map_err(db_err)?;
            return Ok(());
        }
        if present {
            if let Some(t) = track {
                let palette_json = t
                    .palette
                    .as_ref()
                    .map(|p| serde_json::to_string(p).unwrap_or_default());
                sqlx::query(
                    r#"
                    INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                    ON CONFLICT(bvid) DO UPDATE SET
                        aid = CASE WHEN excluded.aid > 0 THEN excluded.aid ELSE tracks.aid END,
                        title = CASE WHEN excluded.title != '' THEN excluded.title ELSE tracks.title END,
                        owner_name = CASE WHEN excluded.owner_name != '' THEN excluded.owner_name ELSE tracks.owner_name END,
                        updated_at = excluded.updated_at
                    "#,
                )
                .bind(&t.bvid)
                .bind(t.aid)
                .bind(&t.title)
                .bind(t.owner_mid)
                .bind(&t.owner_name)
                .bind(&t.cover_url)
                .bind(&t.cover_hash)
                .bind(t.duration_sec)
                .bind(t.page_count.max(1))
                .bind(i32::from(t.is_invalid))
                .bind(palette_json)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            } else {
                // Ensure FK row exists if track wasn't passed.
                let track_exists: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM tracks WHERE bvid = ?1")
                        .bind(bvid)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(db_err)?;
                if track_exists == 0 {
                    tx.commit().await.map_err(db_err)?;
                    return Ok(());
                }
            }
            let min_pos: Option<i64> =
                sqlx::query_scalar("SELECT MIN(position) FROM folder_tracks WHERE media_id = ?1")
                    .bind(media_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db_err)?;
            let new_pos = min_pos.map(|p| p - 1).unwrap_or(0);
            sqlx::query(
                "INSERT OR REPLACE INTO folder_tracks (media_id, bvid, position, fav_time) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(media_id)
            .bind(bvid)
            .bind(new_pos)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        } else {
            sqlx::query("DELETE FROM folder_tracks WHERE media_id = ?1 AND bvid = ?2")
                .bind(media_id)
                .bind(bvid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    // ---- Local favorites (explicitly separated from remote Bilibili writes) ----

    pub async fn list_local_favorite_bvids(&self) -> Result<Vec<String>, SonoraError> {
        let rows = sqlx::query("SELECT bvid FROM local_favorites ORDER BY added_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(rows.into_iter().map(|r| r.get("bvid")).collect())
    }

    pub async fn is_local_favorited(&self, bvid: &str) -> Result<bool, SonoraError> {
        let cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_favorites WHERE bvid = ?1")
            .bind(bvid)
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(cnt > 0)
    }

    pub async fn set_local_favorite(
        &self,
        bvid: &str,
        cid: i64,
        aid: i64,
        favorited: bool,
        now: i64,
    ) -> Result<bool, SonoraError> {
        if favorited {
            sqlx::query(
                r#"
                INSERT INTO local_favorites (bvid, cid, aid, added_at)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(bvid) DO UPDATE SET
                    cid = CASE WHEN excluded.cid > 0 THEN excluded.cid ELSE local_favorites.cid END,
                    aid = CASE WHEN excluded.aid > 0 THEN excluded.aid ELSE local_favorites.aid END,
                    added_at = excluded.added_at
                "#,
            )
            .bind(bvid)
            .bind(cid)
            .bind(aid)
            .bind(now)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
            Ok(true)
        } else {
            sqlx::query("DELETE FROM local_favorites WHERE bvid = ?1")
                .bind(bvid)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
            Ok(false)
        }
    }

    // ---- Incremental favorite sync checkpoints & conflict preview/apply ----

    pub async fn get_fav_sync_checkpoint(
        &self,
        account_mid: i64,
        media_id: i64,
    ) -> Result<Option<(FavSyncCheckpoint, Vec<FolderTrackItem>)>, SonoraError> {
        let row = sqlx::query(
            r#"
            SELECT account_mid, media_id, kind, target_playlist_id, last_completed_page,
                   has_more, staged_items_json, status, last_error, updated_at
            FROM fav_sync_checkpoints
            WHERE account_mid = ?1 AND media_id = ?2
            "#,
        )
        .bind(account_mid)
        .bind(media_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        let Some(r) = row else {
            return Ok(None);
        };
        let staged_json: String = r.get("staged_items_json");
        let staged: Vec<FolderTrackItem> = serde_json::from_str(&staged_json).unwrap_or_default();
        let kind_str: String = r.get("kind");
        let status_str: String = r.get("status");
        let has_more_i: i32 = r.get("has_more");
        let page_i: i64 = r.get("last_completed_page");
        let cp = FavSyncCheckpoint {
            account_mid: r.get("account_mid"),
            media_id: r.get("media_id"),
            kind: FolderKind::from_db_str(&kind_str),
            target_playlist_id: r.get("target_playlist_id"),
            last_completed_page: page_i.max(0) as u32,
            has_more: has_more_i != 0,
            staged_count: staged.len(),
            status: FavSyncCheckpointStatus::from_db_str(&status_str),
            last_error: r.get("last_error"),
            updated_at: r.get("updated_at"),
        };
        Ok(Some((cp, staged)))
    }

    pub async fn save_fav_sync_checkpoint(
        &self,
        cp: &FavSyncCheckpoint,
        staged_items: &[FolderTrackItem],
    ) -> Result<(), SonoraError> {
        let staged_json = serde_json::to_string(staged_items).map_err(|e| {
            SonoraError::Database(format!("failed to serialize staged sync items: {e}"))
        })?;
        sqlx::query(
            r#"
            INSERT INTO fav_sync_checkpoints (
                account_mid, media_id, kind, target_playlist_id, last_completed_page,
                has_more, staged_items_json, status, last_error, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(account_mid, media_id) DO UPDATE SET
                kind = excluded.kind,
                target_playlist_id = excluded.target_playlist_id,
                last_completed_page = excluded.last_completed_page,
                has_more = excluded.has_more,
                staged_items_json = excluded.staged_items_json,
                status = excluded.status,
                last_error = excluded.last_error,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(cp.account_mid)
        .bind(cp.media_id)
        .bind(cp.kind.as_str())
        .bind(&cp.target_playlist_id)
        .bind(cp.last_completed_page as i64)
        .bind(i32::from(cp.has_more))
        .bind(&staged_json)
        .bind(cp.status.as_str())
        .bind(&cp.last_error)
        .bind(cp.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn delete_fav_sync_checkpoint(
        &self,
        account_mid: i64,
        media_id: i64,
    ) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM fav_sync_checkpoints WHERE account_mid = ?1 AND media_id = ?2")
            .bind(account_mid)
            .bind(media_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn set_playlist_sync_link(
        &self,
        playlist_id: &str,
        account_mid: i64,
        media_id: i64,
        kind: FolderKind,
        folder_title: &str,
        now: i64,
    ) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO playlist_sync_links (playlist_id, account_mid, media_id, kind, folder_title, last_synced_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(playlist_id) DO UPDATE SET
                account_mid = excluded.account_mid,
                media_id = excluded.media_id,
                kind = excluded.kind,
                folder_title = excluded.folder_title,
                last_synced_at = excluded.last_synced_at
            "#,
        )
        .bind(playlist_id)
        .bind(account_mid)
        .bind(media_id)
        .bind(kind.as_str())
        .bind(folder_title)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_playlist_sync_link(
        &self,
        playlist_id: &str,
    ) -> Result<Option<(i64, i64, FolderKind, String, i64)>, SonoraError> {
        let row = sqlx::query(
            "SELECT account_mid, media_id, kind, folder_title, last_synced_at FROM playlist_sync_links WHERE playlist_id = ?1",
        )
        .bind(playlist_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(row.map(|r| {
            let kind_str: String = r.get("kind");
            (
                r.get("account_mid"),
                r.get("media_id"),
                FolderKind::from_db_str(&kind_str),
                r.get("folder_title"),
                r.get("last_synced_at"),
            )
        }))
    }

    /// Computes a dry-run incremental sync & conflict preview from the staged checkpoint.
    /// IMPORTANT: `remote_removed` is ONLY populated when pagination completed cleanly (`!has_more`
    /// and `status == Completed`). Incomplete or failed syncs NEVER propose deletions!
    pub async fn compute_fav_sync_preview(
        &self,
        account_mid: i64,
        media_id: i64,
        folder_title: &str,
        kind: FolderKind,
        target_playlist_id: Option<&str>,
    ) -> Result<FavSyncPreview, SonoraError> {
        let Some((cp, staged)) = self.get_fav_sync_checkpoint(account_mid, media_id).await? else {
            return Err(SonoraError::NotFound(format!(
                "no sync checkpoint for folder {media_id}"
            )));
        };

        let complete = cp.status == FavSyncCheckpointStatus::Completed && !cp.has_more;
        let effective_playlist_id = target_playlist_id
            .map(String::from)
            .or_else(|| cp.target_playlist_id.clone());

        let staged_by_bvid: std::collections::HashMap<&str, &FolderTrackItem> = staged
            .iter()
            .map(|item| (item.track.bvid.as_str(), item))
            .collect();

        let invalid_remote: Vec<FolderTrackItem> = staged
            .iter()
            .filter(|i| i.track.is_invalid)
            .cloned()
            .collect();

        let mut to_add = Vec::new();
        let mut remote_removed = Vec::new();
        let mut metadata_conflicts = Vec::new();

        if let Some(ref pid) = effective_playlist_id {
            let local_items = self.get_local_playlist_items(pid).await?;
            let mut local_bvids: std::collections::HashSet<String> =
                std::collections::HashSet::with_capacity(local_items.len());

            for li in &local_items {
                local_bvids.insert(li.track.bvid.clone());
                if let Some(remote) = staged_by_bvid.get(li.track.bvid.as_str()) {
                    let has_custom = li
                        .custom_title
                        .as_deref()
                        .is_some_and(|t| !t.trim().is_empty() && t != li.track.title)
                        || li
                            .custom_artist
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        || li
                            .custom_album
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        || !li.tags.is_empty();
                    let remote_changed = remote.track.title != li.track.title
                        || remote.track.is_invalid != li.track.is_invalid;
                    if has_custom || remote_changed {
                        metadata_conflicts.push(SyncMetadataConflict {
                            item_id: Some(li.item_id.clone()),
                            bvid: li.track.bvid.clone(),
                            local_title: li.track.title.clone(),
                            remote_title: remote.track.title.clone(),
                            local_custom_title: li.custom_title.clone(),
                            local_custom_artist: li.custom_artist.clone(),
                            local_custom_album: li.custom_album.clone(),
                            local_tags: li.tags.clone(),
                            remote_is_invalid: remote.track.is_invalid,
                            local_is_invalid: li.track.is_invalid,
                        });
                    }
                } else if complete {
                    let has_custom = li
                        .custom_title
                        .as_deref()
                        .is_some_and(|t| !t.trim().is_empty() && t != li.track.title)
                        || li
                            .custom_artist
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        || li
                            .custom_album
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        || !li.tags.is_empty();
                    let has_clips = self.track_has_any_clip(&li.track.bvid).await?;
                    let has_lyrics = self.track_has_any_lyrics(&li.track.bvid, li.cid).await?;
                    remote_removed.push(SyncRemovedCandidate {
                        item_id: Some(li.item_id.clone()),
                        bvid: li.track.bvid.clone(),
                        cid: li.cid,
                        title: li
                            .custom_title
                            .clone()
                            .unwrap_or_else(|| li.track.title.clone()),
                        owner_name: li.track.owner_name.clone(),
                        has_local_custom_fields: has_custom,
                        has_clips,
                        has_lyrics,
                    });
                }
            }

            for item in &staged {
                if !local_bvids.contains(&item.track.bvid) {
                    to_add.push(item.clone());
                }
            }
        } else {
            // Compare against cached `folder_tracks` for this remote folder.
            let cached_items = self.get_folder_tracks(media_id).await?;
            let mut cached_bvids: std::collections::HashSet<String> =
                std::collections::HashSet::with_capacity(cached_items.len());
            for ci in &cached_items {
                cached_bvids.insert(ci.track.bvid.clone());
                if let Some(remote) = staged_by_bvid.get(ci.track.bvid.as_str()) {
                    if remote.track.title != ci.track.title
                        || remote.track.is_invalid != ci.track.is_invalid
                    {
                        metadata_conflicts.push(SyncMetadataConflict {
                            item_id: None,
                            bvid: ci.track.bvid.clone(),
                            local_title: ci.track.title.clone(),
                            remote_title: remote.track.title.clone(),
                            local_custom_title: None,
                            local_custom_artist: None,
                            local_custom_album: None,
                            local_tags: Vec::new(),
                            remote_is_invalid: remote.track.is_invalid,
                            local_is_invalid: ci.track.is_invalid,
                        });
                    }
                } else if complete {
                    let has_clips = self.track_has_any_clip(&ci.track.bvid).await?;
                    let has_lyrics = self.track_has_any_lyrics(&ci.track.bvid, 0).await?;
                    remote_removed.push(SyncRemovedCandidate {
                        item_id: None,
                        bvid: ci.track.bvid.clone(),
                        cid: 0,
                        title: ci.track.title.clone(),
                        owner_name: ci.track.owner_name.clone(),
                        has_local_custom_fields: false,
                        has_clips,
                        has_lyrics,
                    });
                }
            }
            for item in &staged {
                if !cached_bvids.contains(&item.track.bvid) {
                    to_add.push(item.clone());
                }
            }
        }

        Ok(FavSyncPreview {
            account_mid,
            media_id,
            kind,
            folder_title: folder_title.to_string(),
            target_playlist_id: effective_playlist_id,
            complete,
            loaded_pages: cp.last_completed_page,
            total_staged: staged.len(),
            has_more: cp.has_more,
            last_error: cp.last_error,
            to_add,
            remote_removed,
            metadata_conflicts,
            invalid_remote,
        })
    }

    /// Commits a staged sync preview in a single atomic transaction.
    /// Guarantees:
    /// 1. Incomplete pagination NEVER removes existing items (even if `remove_missing_from_playlist` is true).
    /// 2. Local custom metadata (`custom_title`, `custom_artist`, `custom_album`, `tags_json`) is preserved when
    ///    `preserve_local_custom_fields` is true.
    pub async fn apply_fav_sync_preview(
        &self,
        account_mid: i64,
        options: &FavSyncApplyOptions,
        now: i64,
    ) -> Result<FavSyncApplyResult, SonoraError> {
        let Some((cp, staged)) = self
            .get_fav_sync_checkpoint(account_mid, options.media_id)
            .await?
        else {
            return Err(SonoraError::NotFound(format!(
                "no sync checkpoint for folder {}",
                options.media_id
            )));
        };

        let _guard = self.playlist_write_lock.lock().await;
        let complete = cp.status == FavSyncCheckpointStatus::Completed && !cp.has_more;
        let deletion_skipped_incomplete = options.remove_missing_from_playlist && !complete;
        let effective_playlist_id = options
            .target_playlist_id
            .clone()
            .or_else(|| cp.target_playlist_id.clone());

        let mut tx = self.pool.begin().await.map_err(db_err)?;

        // 1. Upsert all staged tracks metadata (preserving existing palette and cover_hash).
        for item in &staged {
            let t = &item.track;
            let palette_json = t
                .palette
                .as_ref()
                .map(|p| serde_json::to_string(p).unwrap_or_default());
            sqlx::query(
                r#"
                INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(bvid) DO UPDATE SET
                    aid = CASE WHEN excluded.aid > 0 THEN excluded.aid ELSE tracks.aid END,
                    title = CASE WHEN excluded.is_invalid = 1 AND tracks.title != '' AND tracks.title != '已失效视频' THEN tracks.title ELSE excluded.title END,
                    owner_mid = CASE WHEN excluded.owner_mid > 0 THEN excluded.owner_mid ELSE tracks.owner_mid END,
                    owner_name = CASE WHEN excluded.owner_name != '' THEN excluded.owner_name ELSE tracks.owner_name END,
                    cover_url = CASE WHEN excluded.cover_url != '' THEN excluded.cover_url ELSE tracks.cover_url END,
                    cover_hash = COALESCE(excluded.cover_hash, tracks.cover_hash),
                    duration_sec = CASE WHEN excluded.duration_sec > 0 THEN excluded.duration_sec ELSE tracks.duration_sec END,
                    page_count = CASE WHEN excluded.page_count > 0 THEN excluded.page_count ELSE tracks.page_count END,
                    is_invalid = excluded.is_invalid,
                    palette_json = COALESCE(excluded.palette_json, tracks.palette_json),
                    updated_at = excluded.updated_at
                "#,
            )
            .bind(&t.bvid)
            .bind(t.aid)
            .bind(&t.title)
            .bind(t.owner_mid)
            .bind(&t.owner_name)
            .bind(&t.cover_url)
            .bind(&t.cover_hash)
            .bind(t.duration_sec)
            .bind(t.page_count.max(1))
            .bind(i32::from(t.is_invalid))
            .bind(palette_json)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        // 2. Update cached `folder_tracks` if the folder exists in `fav_folders`.
        let folder_exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM fav_folders WHERE media_id = ?1 AND account_mid = ?2",
        )
        .bind(options.media_id)
        .bind(account_mid)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        if folder_exists > 0 {
            if complete {
                sqlx::query("DELETE FROM folder_tracks WHERE media_id = ?1")
                    .bind(options.media_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
            for item in &staged {
                sqlx::query(
                    "INSERT OR REPLACE INTO folder_tracks (media_id, bvid, position, fav_time) VALUES (?1, ?2, ?3, ?4)",
                )
                .bind(options.media_id)
                .bind(&item.track.bvid)
                .bind(item.position)
                .bind(item.fav_time)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            }
            sqlx::query("UPDATE fav_folders SET synced_at = ?1 WHERE media_id = ?2")
                .bind(now)
                .bind(options.media_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        let mut added_count = 0usize;
        let mut removed_count = 0usize;
        let mut updated_count = staged.len();
        let mut preserved_custom_count = 0usize;

        // 3. Apply incremental diff to target local playlist if specified.
        if let Some(ref pid) = effective_playlist_id {
            let pl_exists: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM local_playlists WHERE id = ?1")
                    .bind(pid)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db_err)?;
            if pl_exists == 0 {
                return Err(SonoraError::NotFound(format!(
                    "target playlist does not exist: {pid}"
                )));
            }

            let existing_rows = sqlx::query(
                "SELECT item_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
            )
            .bind(pid)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;

            let mut existing_items: Vec<LocalPlaylistItem> = existing_rows
                .into_iter()
                .map(|r| LocalPlaylistItem {
                    item_id: r.get("item_id"),
                    playlist_id: pid.clone(),
                    bvid: r.get("bvid"),
                    cid: r.get("cid"),
                    segment_id: r.get("segment_id"),
                    custom_title: r.get("custom_title"),
                    custom_artist: r.get("custom_artist"),
                    custom_album: r.get("custom_album"),
                    custom_cover_hash: r.get("custom_cover_hash"),
                    tags: decode_tags_json(r.get("tags_json")),
                    position: r.get("position"),
                    added_at: r.get("added_at"),
                })
                .collect();

            let staged_map: std::collections::HashMap<&str, &FolderTrackItem> =
                staged.iter().map(|i| (i.track.bvid.as_str(), i)).collect();
            let existing_bvids: std::collections::HashSet<String> =
                existing_items.iter().map(|i| i.bvid.clone()).collect();

            let mut survivors: Vec<LocalPlaylistItem> = Vec::with_capacity(existing_items.len());
            for mut item in existing_items.drain(..) {
                if let Some(remote) = staged_map.get(item.bvid.as_str()) {
                    let has_custom = item
                        .custom_title
                        .as_deref()
                        .is_some_and(|t| !t.trim().is_empty())
                        || item
                            .custom_artist
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        || item
                            .custom_album
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        || !item.tags.is_empty();
                    if options.preserve_local_custom_fields {
                        if has_custom {
                            preserved_custom_count += 1;
                        }
                    } else if !remote.track.is_invalid && !remote.track.title.is_empty() {
                        item.custom_title = Some(remote.track.title.clone());
                    }
                    survivors.push(item);
                } else if complete && options.remove_missing_from_playlist {
                    removed_count += 1;
                } else {
                    survivors.push(item);
                }
            }

            if options.add_new {
                for item in &staged {
                    if options.skip_invalid_new && item.track.is_invalid {
                        continue;
                    }
                    if existing_bvids.contains(&item.track.bvid) {
                        continue;
                    }
                    survivors.push(LocalPlaylistItem {
                        item_id: generate_stable_item_id(),
                        playlist_id: pid.clone(),
                        bvid: item.track.bvid.clone(),
                        cid: 0,
                        segment_id: None,
                        custom_title: None,
                        custom_artist: None,
                        custom_album: None,
                        custom_cover_hash: None,
                        tags: Vec::new(),
                        position: 0,
                        added_at: now,
                    });
                    added_count += 1;
                }
            }

            if added_count > 0 || removed_count > 0 || !options.preserve_local_custom_fields {
                sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
                    .bind(pid)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                for (new_pos, item) in survivors.into_iter().enumerate() {
                    let tags_json = encode_tags_json(&item.tags);
                    sqlx::query(
                        "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    )
                    .bind(&item.item_id)
                    .bind(pid)
                    .bind(&item.bvid)
                    .bind(item.cid)
                    .bind(&item.segment_id)
                    .bind(&item.custom_title)
                    .bind(&item.custom_artist)
                    .bind(&item.custom_album)
                    .bind(&item.custom_cover_hash)
                    .bind(&tags_json)
                    .bind(new_pos as i64)
                    .bind(item.added_at)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }
                sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
                    .bind(now)
                    .bind(pid)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }

            sqlx::query(
                "UPDATE playlist_sync_links SET last_synced_at = ?1 WHERE playlist_id = ?2 AND media_id = ?3",
            )
            .bind(now)
            .bind(pid)
            .bind(options.media_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        if complete {
            sqlx::query(
                "DELETE FROM fav_sync_checkpoints WHERE account_mid = ?1 AND media_id = ?2",
            )
            .bind(account_mid)
            .bind(options.media_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        updated_count = updated_count.saturating_sub(added_count);
        tx.commit().await.map_err(db_err)?;
        Ok(FavSyncApplyResult {
            media_id: options.media_id,
            added_count,
            removed_count,
            updated_count,
            preserved_custom_count,
            deletion_skipped_incomplete,
        })
    }

    // ---- Invalid video inspection & replacement preserving clips + lyrics ----

    pub async fn get_track_by_bvid(&self, bvid: &str) -> Result<Option<Track>, SonoraError> {
        let row = sqlx::query(
            "SELECT bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at FROM tracks WHERE bvid = ?1",
        )
        .bind(bvid)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(row.map(|r| {
            let is_invalid: i32 = r.get("is_invalid");
            let palette_json: Option<String> = r.get("palette_json");
            let palette = palette_json.and_then(|s| serde_json::from_str(&s).ok());
            Track {
                bvid: r.get("bvid"),
                aid: r.get("aid"),
                title: r.get("title"),
                owner_mid: r.get("owner_mid"),
                owner_name: r.get("owner_name"),
                cover_url: r.get("cover_url"),
                cover_hash: r.get("cover_hash"),
                duration_sec: r.get("duration_sec"),
                page_count: r.get("page_count"),
                is_invalid: is_invalid != 0,
                palette,
                updated_at: r.get("updated_at"),
            }
        }))
    }

    pub async fn set_track_invalid(
        &self,
        bvid: &str,
        is_invalid: bool,
        now: i64,
    ) -> Result<(), SonoraError> {
        sqlx::query("UPDATE tracks SET is_invalid = ?1, updated_at = ?2 WHERE bvid = ?3")
            .bind(i32::from(is_invalid))
            .bind(now)
            .bind(bvid)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn track_has_any_clip(&self, bvid: &str) -> Result<bool, SonoraError> {
        let cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM track_clips WHERE bvid = ?1")
            .bind(bvid)
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(cnt > 0)
    }

    pub async fn track_has_any_lyrics(&self, bvid: &str, cid: i64) -> Result<bool, SonoraError> {
        let exact = format!("{bvid}:{cid}");
        let prefix = format!("{bvid}:%");
        let cache_cnt: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM lyrics_cache WHERE (track_key = ?1 OR track_key = ?2 OR track_key LIKE ?3) AND source != 'none' AND TRIM(content) != ''",
        )
        .bind(&exact)
        .bind(bvid)
        .bind(&prefix)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        if cache_cnt > 0 {
            return Ok(true);
        }
        let draft_cnt: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM lyrics_user_drafts WHERE (track_key = ?1 OR track_key = ?2 OR track_key LIKE ?3) AND TRIM(content) != ''",
        )
        .bind(&exact)
        .bind(bvid)
        .bind(&prefix)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(draft_cnt > 0)
    }

    /// Lists distinct `(bvid, cid)` entries in a playlist (or all local playlists) for batch invalid scanning.
    pub async fn list_library_tracks_for_scan(
        &self,
        playlist_id: Option<&str>,
    ) -> Result<Vec<(String, i64, Track, Vec<String>, Vec<String>)>, SonoraError> {
        let rows = if let Some(pid) = playlist_id {
            sqlx::query(
                r#"
                SELECT i.item_id, i.playlist_id, i.bvid, i.cid,
                       COALESCE(t.aid, 0) AS aid,
                       COALESCE(t.title, i.custom_title, i.bvid) AS title,
                       COALESCE(t.owner_mid, 0) AS owner_mid,
                       COALESCE(t.owner_name, '') AS owner_name,
                       COALESCE(t.cover_url, '') AS cover_url,
                       t.cover_hash,
                       COALESCE(t.duration_sec, 0) AS duration_sec,
                       COALESCE(t.page_count, 1) AS page_count,
                       COALESCE(t.is_invalid, 0) AS is_invalid,
                       t.palette_json,
                       COALESCE(t.updated_at, i.added_at) AS updated_at
                FROM local_playlist_items i
                LEFT JOIN tracks t ON t.bvid = i.bvid
                WHERE i.playlist_id = ?1
                ORDER BY i.position ASC
                "#,
            )
            .bind(pid)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?
        } else {
            sqlx::query(
                r#"
                SELECT i.item_id, i.playlist_id, i.bvid, i.cid,
                       COALESCE(t.aid, 0) AS aid,
                       COALESCE(t.title, i.custom_title, i.bvid) AS title,
                       COALESCE(t.owner_mid, 0) AS owner_mid,
                       COALESCE(t.owner_name, '') AS owner_name,
                       COALESCE(t.cover_url, '') AS cover_url,
                       t.cover_hash,
                       COALESCE(t.duration_sec, 0) AS duration_sec,
                       COALESCE(t.page_count, 1) AS page_count,
                       COALESCE(t.is_invalid, 0) AS is_invalid,
                       t.palette_json,
                       COALESCE(t.updated_at, i.added_at) AS updated_at
                FROM local_playlist_items i
                LEFT JOIN tracks t ON t.bvid = i.bvid
                ORDER BY i.playlist_id ASC, i.position ASC
                "#,
            )
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?
        };

        let mut order: Vec<(String, i64)> = Vec::new();
        type ScanGroup = (Track, Vec<String>, Vec<String>);
        let mut grouped: std::collections::HashMap<(String, i64), ScanGroup> =
            std::collections::HashMap::new();

        for r in rows {
            let bvid: String = r.get("bvid");
            let cid: i64 = r.get("cid");
            let pid: String = r.get("playlist_id");
            let item_id: String = r.get("item_id");
            let key = (bvid.clone(), cid);
            if let Some(entry) = grouped.get_mut(&key) {
                if !entry.1.contains(&pid) {
                    entry.1.push(pid);
                }
                entry.2.push(item_id);
            } else {
                let is_invalid: i32 = r.get("is_invalid");
                let palette_json: Option<String> = r.get("palette_json");
                let palette = palette_json.and_then(|s| serde_json::from_str(&s).ok());
                let track = Track {
                    bvid: bvid.clone(),
                    aid: r.get("aid"),
                    title: r.get("title"),
                    owner_mid: r.get("owner_mid"),
                    owner_name: r.get("owner_name"),
                    cover_url: r.get("cover_url"),
                    cover_hash: r.get("cover_hash"),
                    duration_sec: r.get("duration_sec"),
                    page_count: r.get("page_count"),
                    is_invalid: is_invalid != 0,
                    palette,
                    updated_at: r.get("updated_at"),
                };
                order.push(key.clone());
                grouped.insert(key, (track, vec![pid], vec![item_id]));
            }
        }

        Ok(order
            .into_iter()
            .filter_map(|k| {
                grouped
                    .remove(&k)
                    .map(|(t, pids, iids)| (k.0, k.1, t, pids, iids))
            })
            .collect())
    }

    pub async fn count_affected_playlist_items(
        &self,
        old_bvid: &str,
        old_cid: i64,
    ) -> Result<usize, SonoraError> {
        let cnt: i64 = if old_cid > 0 {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM local_playlist_items WHERE bvid = ?1 AND cid = ?2",
            )
            .bind(old_bvid)
            .bind(old_cid)
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?
        } else {
            sqlx::query_scalar("SELECT COUNT(*) FROM local_playlist_items WHERE bvid = ?1")
                .bind(old_bvid)
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?
        };
        Ok(cnt.max(0) as usize)
    }

    pub async fn inspect_lyrics_for_replacement(
        &self,
        old_bvid: &str,
        old_cid: i64,
    ) -> Result<(bool, bool, usize), SonoraError> {
        let mut keys = vec![format!("{old_bvid}:{old_cid}")];
        if old_cid > 0 {
            keys.push(format!("{old_bvid}:0"));
        }
        keys.push(old_bvid.to_string());

        let mut has_cache = false;
        let mut has_draft = false;
        let mut rev_total = 0usize;

        for k in &keys {
            if !has_cache {
                let c: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM lyrics_cache WHERE track_key = ?1 AND source != 'none' AND TRIM(content) != ''",
                )
                .bind(k)
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;
                if c > 0 {
                    has_cache = true;
                }
            }
            if !has_draft {
                let d: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM lyrics_user_drafts WHERE track_key = ?1 AND TRIM(content) != ''",
                )
                .bind(k)
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;
                if d > 0 {
                    has_draft = true;
                }
            }
            let r: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM lyrics_revisions WHERE track_key = ?1")
                    .bind(k)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(db_err)?;
            rev_total += r.max(0) as usize;
        }

        Ok((has_cache, has_draft, rev_total))
    }

    /// Atomically replaces an invalid (or outdated) track across local playlists & local favorites
    /// while migrating its clips (clamped to new duration) and lyrics (cache, user draft, revisions).
    /// Preserves stable `item_id`, positions, and all user custom metadata (`custom_title`,
    /// `custom_artist`, `custom_album`, `tags`).
    #[allow(clippy::too_many_arguments)]
    pub async fn replace_track_preserving_mappings(
        &self,
        old_bvid: &str,
        old_cid: i64,
        new_track: &Track,
        new_parts: &[TrackPart],
        new_cid: i64,
        migrate_clips: bool,
        migrate_lyrics: bool,
        now: i64,
    ) -> Result<TrackReplacementResult, SonoraError> {
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let before = replacement::snapshot(&mut tx, old_bvid, &new_track.bvid, new_cid).await?;
        let items: Vec<(String, i64)> = sqlx::query_as(
            "SELECT item_id,cid FROM local_playlist_items WHERE bvid=?1 AND (?2=0 OR cid=?2)",
        )
        .bind(old_bvid)
        .bind(old_cid)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;
        if items.is_empty() {
            return Err(SonoraError::NotFound("待替换条目已变更".into()));
        }
        // 1. Upsert replacement track and its parts.
        let palette_json = new_track
            .palette
            .as_ref()
            .map(|p| serde_json::to_string(p).unwrap_or_default());
        sqlx::query(
            r#"
            INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11)
            ON CONFLICT(bvid) DO UPDATE SET
                aid = excluded.aid,
                title = excluded.title,
                owner_mid = excluded.owner_mid,
                owner_name = excluded.owner_name,
                cover_url = excluded.cover_url,
                cover_hash = COALESCE(excluded.cover_hash, tracks.cover_hash),
                duration_sec = excluded.duration_sec,
                page_count = excluded.page_count,
                is_invalid = 0,
                palette_json = COALESCE(excluded.palette_json, tracks.palette_json),
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&new_track.bvid)
        .bind(new_track.aid)
        .bind(&new_track.title)
        .bind(new_track.owner_mid)
        .bind(&new_track.owner_name)
        .bind(&new_track.cover_url)
        .bind(&new_track.cover_hash)
        .bind(new_track.duration_sec)
        .bind(new_track.page_count.max(1))
        .bind(palette_json)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if !new_parts.is_empty() {
            sqlx::query("DELETE FROM track_parts WHERE bvid = ?1")
                .bind(&new_track.bvid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            for part in new_parts {
                sqlx::query(
                    "INSERT INTO track_parts (bvid, cid, page_num, part_title, duration_sec) VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .bind(&new_track.bvid)
                .bind(part.cid)
                .bind(part.page_num)
                .bind(&part.part_title)
                .bind(part.duration_sec)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            }
        }

        // 2. Update matching local_playlist_items in place (preserving item_id, position, custom metadata).
        let updated_res = if old_cid > 0 {
            sqlx::query(
                "UPDATE local_playlist_items SET bvid = ?1, cid = ?2 WHERE bvid = ?3 AND cid = ?4",
            )
            .bind(&new_track.bvid)
            .bind(new_cid)
            .bind(old_bvid)
            .bind(old_cid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?
        } else {
            sqlx::query("UPDATE local_playlist_items SET bvid = ?1, cid = ?2 WHERE bvid = ?3")
                .bind(&new_track.bvid)
                .bind(new_cid)
                .bind(old_bvid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?
        };
        let updated_items_count = updated_res.rows_affected() as usize;

        // Touch affected playlists' updated_at.
        sqlx::query(
            "UPDATE local_playlists SET updated_at = ?1 WHERE id IN (SELECT DISTINCT playlist_id FROM local_playlist_items WHERE bvid = ?2)",
        )
        .bind(now)
        .bind(&new_track.bvid)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        // 3. Migrate local favorite membership if `old_bvid` was favorited locally.
        if let Some(fav_row) = sqlx::query("SELECT added_at FROM local_favorites WHERE bvid = ?1")
            .bind(old_bvid)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
        {
            let added_at: i64 = fav_row.get("added_at");
            sqlx::query(
                "INSERT OR IGNORE INTO local_favorites (bvid, cid, aid, added_at) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(&new_track.bvid)
            .bind(new_cid)
            .bind(new_track.aid)
            .bind(added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            if old_bvid != new_track.bvid && old_cid == 0 {
                sqlx::query("DELETE FROM local_favorites WHERE bvid = ?1")
                    .bind(old_bvid)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
        }

        // 4. Migrate clips (clamping to replacement track/part duration when known).
        let target_duration_sec = new_parts
            .iter()
            .find(|p| p.cid == new_cid)
            .map(|p| p.duration_sec)
            .filter(|&d| d > 0)
            .unwrap_or(new_track.duration_sec);
        let max_dur_ms = if target_duration_sec > 0 {
            Some((target_duration_sec as u64) * 1000)
        } else {
            None
        };

        let mut migrated_clips_count = 0usize;
        let mut clip_clamped = false;

        if migrate_clips && (old_bvid != new_track.bvid || old_cid != new_cid) {
            let old_exact_key = format!("{old_bvid}:{old_cid}");
            let old_default_key = format!("{old_bvid}:0");

            // Migrate exact clip (or fallback default clip if exact is absent) to `(new_bvid, new_cid)`.
            let source_clip_row =
                sqlx::query("SELECT segments_json FROM track_clips WHERE track_key = ?1")
                    .bind(&old_exact_key)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?;

            let source_clip_row = match source_clip_row {
                Some(r) => Some(r),
                None if old_cid > 0 => {
                    sqlx::query("SELECT segments_json FROM track_clips WHERE track_key = ?1")
                        .bind(&old_default_key)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(db_err)?
                }
                None => None,
            };

            if let Some(r) = source_clip_row {
                let raw_json: String = r.get("segments_json");
                if let Ok(orig_segs) = serde_json::from_str::<Vec<TrackClipSegment>>(&raw_json) {
                    let orig_norm = normalize_clip_segments(orig_segs.clone());
                    let clamped = normalize_clip_segments_clamped(orig_segs, max_dur_ms);
                    if clamped != orig_norm {
                        clip_clamped = true;
                    }
                    if !clamped.is_empty() {
                        let new_key = format!("{}:{}", new_track.bvid, new_cid);
                        let new_json = serde_json::to_string(&clamped).unwrap_or_default();
                        sqlx::query(
                            r#"
                            INSERT INTO track_clips (track_key, bvid, cid, segments_json, updated_at)
                            VALUES (?1, ?2, ?3, ?4, ?5)
                            ON CONFLICT(track_key) DO UPDATE SET
                                segments_json = excluded.segments_json,
                                updated_at = excluded.updated_at
                            "#,
                        )
                        .bind(&new_key)
                        .bind(&new_track.bvid)
                        .bind(new_cid)
                        .bind(&new_json)
                        .bind(now)
                        .execute(&mut *tx)
                        .await
                        .map_err(db_err)?;
                        migrated_clips_count += 1;
                    }
                }
            }

            // If replacing whole video (old_cid == 0) and old default exists while new_cid > 0,
            // also mirror default if `new_bvid:0` doesn't already exist.
            if old_cid > 0 && new_cid > 0 && old_bvid != new_track.bvid {
                if let Some(def_row) =
                    sqlx::query("SELECT segments_json FROM track_clips WHERE track_key = ?1")
                        .bind(&old_default_key)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(db_err)?
                {
                    let new_def_key = format!("{}:0", new_track.bvid);
                    let exists_new_def: i64 =
                        sqlx::query_scalar("SELECT COUNT(*) FROM track_clips WHERE track_key = ?1")
                            .bind(&new_def_key)
                            .fetch_one(&mut *tx)
                            .await
                            .map_err(db_err)?;
                    if exists_new_def == 0 {
                        let raw_json: String = def_row.get("segments_json");
                        if let Ok(orig_segs) =
                            serde_json::from_str::<Vec<TrackClipSegment>>(&raw_json)
                        {
                            let clamped = normalize_clip_segments_clamped(orig_segs, max_dur_ms);
                            if !clamped.is_empty() {
                                let new_json = serde_json::to_string(&clamped).unwrap_or_default();
                                sqlx::query(
                                    "INSERT INTO track_clips (track_key, bvid, cid, segments_json, updated_at) VALUES (?1, ?2, 0, ?3, ?4)",
                                )
                                .bind(&new_def_key)
                                .bind(&new_track.bvid)
                                .bind(&new_json)
                                .bind(now)
                                .execute(&mut *tx)
                                .await
                                .map_err(db_err)?;
                                migrated_clips_count += 1;
                            }
                        }
                    }
                }
            }
        }

        // 5. Migrate lyrics cache, independent user drafts, and revision history.
        let mut migrated_lyrics_entries = 0usize;
        let mut migrated_lyrics_drafts = 0usize;
        let mut migrated_lyrics_revisions = 0usize;

        if migrate_lyrics && (old_bvid != new_track.bvid || old_cid != new_cid) {
            let new_key = format!("{}:{}", new_track.bvid, new_cid);
            let mut candidate_keys = vec![format!("{old_bvid}:{old_cid}")];
            if old_cid > 0 {
                candidate_keys.push(format!("{old_bvid}:0"));
            }
            candidate_keys.push(old_bvid.to_string());

            for old_key in &candidate_keys {
                if old_key == &new_key {
                    continue;
                }
                if migrated_lyrics_entries == 0 {
                    if let Some(row) = sqlx::query(
                        "SELECT source, format, content, offset_ms, updated_at FROM lyrics_cache WHERE track_key = ?1 AND source != 'none' AND TRIM(content) != ''",
                    )
                    .bind(old_key)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?
                    {
                        let source: String = row.get("source");
                        let format: String = row.get("format");
                        let content: String = row.get("content");
                        let offset_ms: i64 = row.get("offset_ms");
                        sqlx::query(
                            r#"
                            INSERT INTO lyrics_cache (track_key, source, format, content, offset_ms, updated_at)
                            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                            ON CONFLICT(track_key) DO UPDATE SET
                                source = excluded.source,
                                format = excluded.format,
                                content = excluded.content,
                                offset_ms = excluded.offset_ms,
                                updated_at = excluded.updated_at
                            "#,
                        )
                        .bind(&new_key)
                        .bind(&source)
                        .bind(&format)
                        .bind(&content)
                        .bind(offset_ms)
                        .bind(now)
                        .execute(&mut *tx)
                        .await
                        .map_err(db_err)?;
                        migrated_lyrics_entries += 1;
                    }
                }

                if migrated_lyrics_drafts == 0 {
                    if let Some(row) = sqlx::query(
                        "SELECT format, content, offset_ms, updated_at FROM lyrics_user_drafts WHERE track_key = ?1 AND TRIM(content) != ''",
                    )
                    .bind(old_key)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?
                    {
                        let format: String = row.get("format");
                        let content: String = row.get("content");
                        let offset_ms: i64 = row.get("offset_ms");
                        sqlx::query(
                            r#"
                            INSERT INTO lyrics_user_drafts (track_key, format, content, offset_ms, updated_at)
                            VALUES (?1, ?2, ?3, ?4, ?5)
                            ON CONFLICT(track_key) DO UPDATE SET
                                format = excluded.format,
                                content = excluded.content,
                                offset_ms = excluded.offset_ms,
                                updated_at = excluded.updated_at
                            "#,
                        )
                        .bind(&new_key)
                        .bind(&format)
                        .bind(&content)
                        .bind(offset_ms)
                        .bind(now)
                        .execute(&mut *tx)
                        .await
                        .map_err(db_err)?;
                        migrated_lyrics_drafts += 1;
                    }
                }

                let rev_rows = sqlx::query(
                    "SELECT source, format, content, offset_ms, note, created_at FROM lyrics_revisions WHERE track_key = ?1 ORDER BY id ASC",
                )
                .bind(old_key)
                .fetch_all(&mut *tx)
                .await
                .map_err(db_err)?;
                for rr in rev_rows {
                    let source: String = rr.get("source");
                    let format: String = rr.get("format");
                    let content: String = rr.get("content");
                    let offset_ms: i64 = rr.get("offset_ms");
                    let note: String = rr.get("note");
                    let created_at: i64 = rr.get("created_at");
                    sqlx::query(
                        "INSERT INTO lyrics_revisions (track_key, source, format, content, offset_ms, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .bind(&new_key)
                    .bind(&source)
                    .bind(&format)
                    .bind(&content)
                    .bind(offset_ms)
                    .bind(&note)
                    .bind(created_at)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    migrated_lyrics_revisions += 1;
                }
            }
        }

        let after = replacement::snapshot(&mut tx, old_bvid, &new_track.bvid, new_cid).await?;
        sqlx::query("INSERT OR REPLACE INTO replacement_undo VALUES(1,?,?,?,?,?,?)")
            .bind(old_bvid)
            .bind(&new_track.bvid)
            .bind(new_cid)
            .bind(serde_json::json!(items).to_string())
            .bind(serde_json::json!(before).to_string())
            .bind(serde_json::json!(after).to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;

        Ok(TrackReplacementResult {
            old_bvid: old_bvid.to_string(),
            old_cid,
            new_bvid: new_track.bvid.clone(),
            new_cid,
            updated_items_count,
            migrated_clips_count,
            migrated_lyrics_entries,
            migrated_lyrics_drafts,
            migrated_lyrics_revisions,
            clip_clamped,
        })
    }

    // ---- Tracks & parts ----

    pub async fn upsert_track(&self, track: &Track) -> Result<(), SonoraError> {
        let palette_json = track
            .palette
            .as_ref()
            .map(|p| serde_json::to_string(p).unwrap_or_default());

        sqlx::query(
            r#"
            INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(bvid) DO UPDATE SET
                aid = excluded.aid,
                title = excluded.title,
                owner_mid = excluded.owner_mid,
                owner_name = excluded.owner_name,
                cover_url = excluded.cover_url,
                cover_hash = COALESCE(excluded.cover_hash, tracks.cover_hash),
                duration_sec = excluded.duration_sec,
                page_count = excluded.page_count,
                is_invalid = excluded.is_invalid,
                palette_json = COALESCE(excluded.palette_json, tracks.palette_json),
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&track.bvid)
        .bind(track.aid)
        .bind(&track.title)
        .bind(track.owner_mid)
        .bind(&track.owner_name)
        .bind(&track.cover_url)
        .bind(&track.cover_hash)
        .bind(track.duration_sec)
        .bind(track.page_count)
        .bind(i32::from(track.is_invalid))
        .bind(palette_json)
        .bind(track.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn update_track_palette(
        &self,
        bvid: &str,
        cover_hash: &str,
        palette: &ColorPalette,
    ) -> Result<(), SonoraError> {
        let json = serde_json::to_string(palette)
            .map_err(|e| SonoraError::Database(format!("palette serialize error: {e}")))?;
        sqlx::query("UPDATE tracks SET cover_hash = ?1, palette_json = ?2 WHERE bvid = ?3")
            .bind(cover_hash)
            .bind(json)
            .bind(bvid)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn replace_track_parts(
        &self,
        bvid: &str,
        parts: &[TrackPart],
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM track_parts WHERE bvid = ?1")
            .bind(bvid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        for part in parts {
            sqlx::query(
                "INSERT INTO track_parts (bvid, cid, page_num, part_title, duration_sec) VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .bind(&part.bvid)
            .bind(part.cid)
            .bind(part.page_num)
            .bind(&part.part_title)
            .bind(part.duration_sec)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn get_track_parts(&self, bvid: &str) -> Result<Vec<TrackPart>, SonoraError> {
        let rows = sqlx::query(
            "SELECT bvid, cid, page_num, part_title, duration_sec FROM track_parts WHERE bvid = ?1 ORDER BY page_num ASC",
        )
        .bind(bvid)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| TrackPart {
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                page_num: r.get("page_num"),
                part_title: r.get("part_title"),
                duration_sec: r.get("duration_sec"),
            })
            .collect())
    }

    pub async fn replace_folder_tracks(
        &self,
        media_id: i64,
        items: &[FolderTrackItem],
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        for item in items {
            let t = &item.track;
            let palette_json = t
                .palette
                .as_ref()
                .map(|p| serde_json::to_string(p).unwrap_or_default());
            sqlx::query(
                r#"
                INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(bvid) DO UPDATE SET
                    aid = excluded.aid,
                    title = excluded.title,
                    owner_mid = excluded.owner_mid,
                    owner_name = excluded.owner_name,
                    cover_url = excluded.cover_url,
                    cover_hash = COALESCE(excluded.cover_hash, tracks.cover_hash),
                    duration_sec = excluded.duration_sec,
                    page_count = excluded.page_count,
                    is_invalid = excluded.is_invalid,
                    palette_json = COALESCE(excluded.palette_json, tracks.palette_json),
                    updated_at = excluded.updated_at
                "#,
            )
            .bind(&t.bvid)
            .bind(t.aid)
            .bind(&t.title)
            .bind(t.owner_mid)
            .bind(&t.owner_name)
            .bind(&t.cover_url)
            .bind(&t.cover_hash)
            .bind(t.duration_sec)
            .bind(t.page_count)
            .bind(i32::from(t.is_invalid))
            .bind(palette_json)
            .bind(t.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        sqlx::query("DELETE FROM folder_tracks WHERE media_id = ?1")
            .bind(media_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for item in items {
            sqlx::query(
                "INSERT OR REPLACE INTO folder_tracks (media_id, bvid, position, fav_time) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(media_id)
            .bind(&item.track.bvid)
            .bind(item.position)
            .bind(item.fav_time)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn get_folder_tracks(
        &self,
        media_id: i64,
    ) -> Result<Vec<FolderTrackItem>, SonoraError> {
        let rows = sqlx::query(
            r#"
            SELECT t.bvid, t.aid, t.title, t.owner_mid, t.owner_name, t.cover_url, t.cover_hash,
                   t.duration_sec, t.page_count, t.is_invalid, t.palette_json, t.updated_at,
                   ft.position, ft.fav_time
            FROM folder_tracks ft
            JOIN tracks t ON t.bvid = ft.bvid
            WHERE ft.media_id = ?1
            ORDER BY ft.position ASC
            "#,
        )
        .bind(media_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let is_invalid: i32 = r.get("is_invalid");
                let palette_json: Option<String> = r.get("palette_json");
                let palette = palette_json.and_then(|s| serde_json::from_str(&s).ok());
                FolderTrackItem {
                    track: Track {
                        bvid: r.get("bvid"),
                        aid: r.get("aid"),
                        title: r.get("title"),
                        owner_mid: r.get("owner_mid"),
                        owner_name: r.get("owner_name"),
                        cover_url: r.get("cover_url"),
                        cover_hash: r.get("cover_hash"),
                        duration_sec: r.get("duration_sec"),
                        page_count: r.get("page_count"),
                        is_invalid: is_invalid != 0,
                        palette,
                        updated_at: r.get("updated_at"),
                    },
                    position: r.get("position"),
                    fav_time: r.get("fav_time"),
                }
            })
            .collect())
    }

    // ---- Local playlists ----

    pub async fn ensure_default_library(&self, now: i64) -> Result<LocalPlaylist, SonoraError> {
        sqlx::query(
            "INSERT OR IGNORE INTO local_playlists (id, title, description, cover_hash, created_at, updated_at) VALUES (?1, ?2, ?3, NULL, ?4, ?4)",
        )
        .bind(DEFAULT_LIBRARY_ID)
        .bind(DEFAULT_LIBRARY_TITLE)
        .bind("默认自建曲库，导入的曲目默认汇聚于此")
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        let row = sqlx::query(
            r#"
            SELECT p.id, p.title, p.description, p.cover_hash, p.created_at, p.updated_at,
                   COUNT(i.position) as item_count
            FROM local_playlists p
            LEFT JOIN local_playlist_items i ON i.playlist_id = p.id
            WHERE p.id = ?1
            GROUP BY p.id
            "#,
        )
        .bind(DEFAULT_LIBRARY_ID)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(LocalPlaylist {
            id: row.get("id"),
            title: row.get("title"),
            description: row.get("description"),
            cover_hash: row.get("cover_hash"),
            item_count: row.get("item_count"),
            is_default: true,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    pub async fn create_local_playlist(
        &self,
        id: &str,
        title: &str,
        description: &str,
        now: i64,
    ) -> Result<LocalPlaylist, SonoraError> {
        sqlx::query(
            "INSERT INTO local_playlists (id, title, description, cover_hash, created_at, updated_at) VALUES (?1, ?2, ?3, NULL, ?4, ?4)",
        )
        .bind(id)
        .bind(title)
        .bind(description)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(LocalPlaylist {
            id: id.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            cover_hash: None,
            item_count: 0,
            is_default: id == DEFAULT_LIBRARY_ID,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn list_local_playlists(&self) -> Result<Vec<LocalPlaylist>, SonoraError> {
        let rows = sqlx::query(
            r#"
            SELECT p.id, p.title, p.description, p.cover_hash, p.created_at, p.updated_at,
                   COUNT(i.position) as item_count
            FROM local_playlists p
            LEFT JOIN local_playlist_items i ON i.playlist_id = p.id
            GROUP BY p.id
            ORDER BY CASE WHEN p.id = 'default_library' THEN 0 ELSE 1 END, p.updated_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let id: String = r.get("id");
                let is_default = id == DEFAULT_LIBRARY_ID;
                LocalPlaylist {
                    id,
                    title: r.get("title"),
                    description: r.get("description"),
                    cover_hash: r.get("cover_hash"),
                    item_count: r.get("item_count"),
                    is_default,
                    created_at: r.get("created_at"),
                    updated_at: r.get("updated_at"),
                }
            })
            .collect())
    }

    /// Atomically allocates append positions inside a single write transaction so concurrent
    /// appends NEVER silently overwrite existing rows (`INSERT INTO`, never `INSERT OR REPLACE`).
    pub async fn append_local_playlist_items_tx(
        &self,
        playlist_id: &str,
        items: &[LocalPlaylistItem],
        dedup: bool,
        now: i64,
    ) -> Result<usize, SonoraError> {
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM local_playlists WHERE id = ?1")
            .bind(playlist_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?;
        if exists.is_none() {
            return Err(SonoraError::NotFound(format!(
                "playlist not found: {playlist_id}"
            )));
        }

        let max_pos: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(position) FROM local_playlist_items WHERE playlist_id = ?1",
        )
        .bind(playlist_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        let mut next_pos = max_pos.map(|p| p + 1).unwrap_or(0);

        let mut seen: std::collections::HashSet<(String, i64, Option<String>)> = if dedup {
            let rows = sqlx::query(
                "SELECT bvid, cid, segment_id FROM local_playlist_items WHERE playlist_id = ?1",
            )
            .bind(playlist_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
            rows.into_iter()
                .map(|r| {
                    (
                        r.get::<String, _>("bvid"),
                        r.get::<i64, _>("cid"),
                        r.get::<Option<String>, _>("segment_id"),
                    )
                })
                .collect()
        } else {
            std::collections::HashSet::new()
        };

        let mut inserted = 0usize;
        for item in items {
            if dedup && !seen.insert((item.bvid.clone(), item.cid, item.segment_id.clone())) {
                continue;
            }
            let item_id = if item.item_id.trim().is_empty() {
                generate_stable_item_id()
            } else {
                item.item_id.clone()
            };
            let tags_json = encode_tags_json(&item.tags);
            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&item_id)
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.segment_id)
            .bind(&item.custom_title)
            .bind(&item.custom_artist)
            .bind(&item.custom_album)
            .bind(&item.custom_cover_hash)
            .bind(&tags_json)
            .bind(next_pos)
            .bind(if item.added_at > 0 { item.added_at } else { now })
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            next_pos += 1;
            inserted += 1;
        }

        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(inserted)
    }

    /// Backwards-compatible wrapper that appends safely inside a write transaction.
    pub async fn add_local_playlist_items(
        &self,
        playlist_id: &str,
        items: &[LocalPlaylistItem],
    ) -> Result<(), SonoraError> {
        let now = items.first().map(|i| i.added_at).unwrap_or(0);
        let _ = self
            .append_local_playlist_items_tx(playlist_id, items, false, now)
            .await?;
        Ok(())
    }

    /// Performs the entire import workflow (ensure default library, upsert tracks, resolve/create
    /// target playlist, deduplicate & append to target playlist and optionally `default_library`)
    /// inside ONE atomic SQLite transaction. Any failure rolls back ALL changes.
    pub async fn import_playlist_items_atomic(
        &self,
        playlist_id: Option<&str>,
        new_playlist_id: Option<&str>,
        new_title: Option<&str>,
        items: &[ImportPlaylistItem],
        also_add_to_default: bool,
        now: i64,
    ) -> Result<LocalPlaylist, SonoraError> {
        if items.is_empty() {
            return Err(SonoraError::InvalidInput(
                "no tracks selected to import".into(),
            ));
        }

        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        // 1. Ensure default_library exists inside the same transaction.
        sqlx::query(
            "INSERT OR IGNORE INTO local_playlists (id, title, description, cover_hash, created_at, updated_at) VALUES (?1, ?2, ?3, NULL, ?4, ?4)",
        )
        .bind(DEFAULT_LIBRARY_ID)
        .bind(DEFAULT_LIBRARY_TITLE)
        .bind("默认自建曲库，导入的曲目默认汇聚于此")
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        // 2. Upsert track metadata inside the same transaction.
        for it in items {
            let track = &it.track;
            let palette_json = track
                .palette
                .as_ref()
                .map(|p| serde_json::to_string(p).unwrap_or_default());
            sqlx::query(
                r#"
                INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(bvid) DO UPDATE SET
                    aid = excluded.aid,
                    title = excluded.title,
                    owner_mid = excluded.owner_mid,
                    owner_name = excluded.owner_name,
                    cover_url = excluded.cover_url,
                    cover_hash = COALESCE(excluded.cover_hash, tracks.cover_hash),
                    duration_sec = excluded.duration_sec,
                    page_count = excluded.page_count,
                    is_invalid = excluded.is_invalid,
                    palette_json = COALESCE(excluded.palette_json, tracks.palette_json),
                    updated_at = excluded.updated_at
                "#,
            )
            .bind(&track.bvid)
            .bind(track.aid)
            .bind(&track.title)
            .bind(track.owner_mid)
            .bind(&track.owner_name)
            .bind(&track.cover_url)
            .bind(&track.cover_hash)
            .bind(track.duration_sec)
            .bind(track.page_count)
            .bind(i32::from(track.is_invalid))
            .bind(palette_json)
            .bind(track.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        // 3. Resolve or create target playlist inside the same transaction.
        let target_id: String = match playlist_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                let exists: Option<i64> =
                    sqlx::query_scalar("SELECT 1 FROM local_playlists WHERE id = ?1")
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(db_err)?;
                if exists.is_none() {
                    return Err(SonoraError::NotFound(format!(
                        "target playlist not found: {id}"
                    )));
                }
                id.to_string()
            }
            None => match new_title.map(str::trim).filter(|s| !s.is_empty()) {
                Some(title) => {
                    let id = new_playlist_id
                        .map(String::from)
                        .unwrap_or_else(|| format!("pl_{now}"));
                    sqlx::query(
                        "INSERT INTO local_playlists (id, title, description, cover_hash, created_at, updated_at) VALUES (?1, ?2, '', NULL, ?3, ?3)",
                    )
                    .bind(&id)
                    .bind(title)
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    id
                }
                None => DEFAULT_LIBRARY_ID.to_string(),
            },
        };

        // Helper closure-style block to dedup & append into a given playlist inside `tx`.
        let mut target_ids = vec![target_id.clone()];
        if target_id != DEFAULT_LIBRARY_ID && also_add_to_default {
            target_ids.push(DEFAULT_LIBRARY_ID.to_string());
        }

        for pid in &target_ids {
            let max_pos: Option<i64> = sqlx::query_scalar(
                "SELECT MAX(position) FROM local_playlist_items WHERE playlist_id = ?1",
            )
            .bind(pid)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            let mut next_pos = max_pos.map(|p| p + 1).unwrap_or(0);

            let existing_rows = sqlx::query(
                "SELECT bvid, cid, segment_id FROM local_playlist_items WHERE playlist_id = ?1",
            )
            .bind(pid)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
            let mut seen: std::collections::HashSet<(String, i64, Option<String>)> = existing_rows
                .into_iter()
                .map(|r| {
                    (
                        r.get::<String, _>("bvid"),
                        r.get::<i64, _>("cid"),
                        r.get::<Option<String>, _>("segment_id"),
                    )
                })
                .collect();

            for it in items {
                if seen.insert((it.track.bvid.clone(), it.cid, it.segment_id.clone())) {
                    let item_id = if pid == &target_id {
                        it.item_id
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(generate_stable_item_id)
                    } else {
                        generate_stable_item_id()
                    };
                    let custom_title = it
                        .custom_title
                        .clone()
                        .or_else(|| Some(it.track.title.clone()));
                    let tags_json = encode_tags_json(&it.tags);
                    sqlx::query(
                        "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    )
                    .bind(&item_id)
                    .bind(pid)
                    .bind(&it.track.bvid)
                    .bind(it.cid)
                    .bind(&it.segment_id)
                    .bind(custom_title)
                    .bind(&it.custom_artist)
                    .bind(&it.custom_album)
                    .bind(&it.custom_cover_hash)
                    .bind(&tags_json)
                    .bind(next_pos)
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    next_pos += 1;
                }
            }

            sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
                .bind(now)
                .bind(pid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        let row = sqlx::query(
            r#"
            SELECT p.id, p.title, p.description, p.cover_hash, p.created_at, p.updated_at,
                   COUNT(i.position) as item_count
            FROM local_playlists p
            LEFT JOIN local_playlist_items i ON i.playlist_id = p.id
            WHERE p.id = ?1
            GROUP BY p.id
            "#,
        )
        .bind(&target_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;

        let id: String = row.get("id");
        let is_default = id == DEFAULT_LIBRARY_ID;
        Ok(LocalPlaylist {
            id,
            title: row.get("title"),
            description: row.get("description"),
            cover_hash: row.get("cover_hash"),
            item_count: row.get("item_count"),
            is_default,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    pub async fn upsert_tracks_batch(&self, tracks: &[Track]) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        for track in tracks {
            let palette_json = track
                .palette
                .as_ref()
                .map(|p| serde_json::to_string(p).unwrap_or_default());
            sqlx::query(
                r#"
                INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(bvid) DO UPDATE SET
                    aid = excluded.aid,
                    title = excluded.title,
                    owner_mid = excluded.owner_mid,
                    owner_name = excluded.owner_name,
                    cover_url = excluded.cover_url,
                    cover_hash = COALESCE(excluded.cover_hash, tracks.cover_hash),
                    duration_sec = excluded.duration_sec,
                    page_count = excluded.page_count,
                    is_invalid = excluded.is_invalid,
                    palette_json = COALESCE(excluded.palette_json, tracks.palette_json),
                    updated_at = excluded.updated_at
                "#,
            )
            .bind(&track.bvid)
            .bind(track.aid)
            .bind(&track.title)
            .bind(track.owner_mid)
            .bind(&track.owner_name)
            .bind(&track.cover_url)
            .bind(&track.cover_hash)
            .bind(track.duration_sec)
            .bind(track.page_count)
            .bind(i32::from(track.is_invalid))
            .bind(palette_json)
            .bind(track.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn rename_local_playlist(
        &self,
        id: &str,
        title: &str,
        now: i64,
    ) -> Result<(), SonoraError> {
        sqlx::query("UPDATE local_playlists SET title = ?1, updated_at = ?2 WHERE id = ?3")
            .bind(title)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn remove_local_playlist_item(
        &self,
        playlist_id: &str,
        position: i64,
        now: i64,
    ) -> Result<(), SonoraError> {
        let _ = self
            .remove_local_playlist_items_batch(playlist_id, &[position], now)
            .await?;
        Ok(())
    }

    /// Removes a batch of positions in ONE single transaction and compacts remaining positions
    /// exactly ONCE, returning the removed rows with original positions & metadata for undo.
    pub async fn remove_local_playlist_items_batch(
        &self,
        playlist_id: &str,
        positions: &[i64],
        now: i64,
    ) -> Result<Vec<LocalPlaylistItem>, SonoraError> {
        if positions.is_empty() {
            return Ok(Vec::new());
        }
        let _guard = self.playlist_write_lock.lock().await;
        let remove_set: std::collections::HashSet<i64> = positions.iter().copied().collect();

        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT item_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        let mut removed = Vec::with_capacity(remove_set.len());
        let mut survivors = Vec::with_capacity(rows.len());

        for r in rows {
            let item = LocalPlaylistItem {
                item_id: r.get("item_id"),
                playlist_id: playlist_id.to_string(),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                position: r.get("position"),
                added_at: r.get("added_at"),
            };
            if remove_set.contains(&item.position) {
                removed.push(item);
            } else {
                survivors.push(item);
            }
        }

        if removed.is_empty() {
            tx.commit().await.map_err(db_err)?;
            return Ok(Vec::new());
        }

        // Single-pass rewrite & re-pack inside one transaction while preserving stable `item_id`s.
        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, item) in survivors.into_iter().enumerate() {
            let tags_json = encode_tags_json(&item.tags);
            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&item.item_id)
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.segment_id)
            .bind(&item.custom_title)
            .bind(&item.custom_artist)
            .bind(&item.custom_album)
            .bind(&item.custom_cover_hash)
            .bind(&tags_json)
            .bind(new_pos as i64)
            .bind(item.added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(removed)
    }

    /// Removes a batch of items by their stable `item_id`s in ONE transaction and compacts once,
    /// returning removed items with original positions and stable IDs for undo.
    pub async fn remove_local_playlist_items_by_ids(
        &self,
        playlist_id: &str,
        item_ids: &[String],
        now: i64,
    ) -> Result<Vec<LocalPlaylistItem>, SonoraError> {
        if item_ids.is_empty() {
            return Ok(Vec::new());
        }
        let _guard = self.playlist_write_lock.lock().await;
        let remove_set: std::collections::HashSet<&str> =
            item_ids.iter().map(|s| s.as_str()).collect();

        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT item_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        let mut removed = Vec::with_capacity(remove_set.len());
        let mut survivors = Vec::with_capacity(rows.len());

        for r in rows {
            let item = LocalPlaylistItem {
                item_id: r.get("item_id"),
                playlist_id: playlist_id.to_string(),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                position: r.get("position"),
                added_at: r.get("added_at"),
            };
            if remove_set.contains(item.item_id.as_str()) {
                removed.push(item);
            } else {
                survivors.push(item);
            }
        }

        if removed.is_empty() {
            tx.commit().await.map_err(db_err)?;
            return Ok(Vec::new());
        }

        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, item) in survivors.into_iter().enumerate() {
            let tags_json = encode_tags_json(&item.tags);
            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&item.item_id)
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.segment_id)
            .bind(&item.custom_title)
            .bind(&item.custom_artist)
            .bind(&item.custom_album)
            .bind(&item.custom_cover_hash)
            .bind(&tags_json)
            .bind(new_pos as i64)
            .bind(item.added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(removed)
    }

    pub async fn get_local_playlist_item_by_id(
        &self,
        item_id: &str,
    ) -> Result<Option<LocalPlaylistItem>, SonoraError> {
        let row = sqlx::query(
            "SELECT item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE item_id = ?1",
        )
        .bind(item_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(row.map(|r| LocalPlaylistItem {
            item_id: r.get("item_id"),
            playlist_id: r.get("playlist_id"),
            bvid: r.get("bvid"),
            cid: r.get("cid"),
            segment_id: r.get("segment_id"),
            custom_title: r.get("custom_title"),
            custom_artist: r.get("custom_artist"),
            custom_album: r.get("custom_album"),
            custom_cover_hash: r.get("custom_cover_hash"),
            tags: decode_tags_json(r.get("tags_json")),
            position: r.get("position"),
            added_at: r.get("added_at"),
        }))
    }

    /// Locates migrated or current local playlist items by legacy `(bvid, cid)` identity.
    pub async fn find_local_playlist_items_by_bvid_cid(
        &self,
        bvid: &str,
        cid: i64,
    ) -> Result<Vec<LocalPlaylistItem>, SonoraError> {
        let rows = sqlx::query(
            "SELECT item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE bvid = ?1 AND cid = ?2 ORDER BY playlist_id ASC, position ASC",
        )
        .bind(bvid)
        .bind(cid)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| LocalPlaylistItem {
                item_id: r.get("item_id"),
                playlist_id: r.get("playlist_id"),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                position: r.get("position"),
                added_at: r.get("added_at"),
            })
            .collect())
    }

    pub async fn update_local_playlist_item_metadata(
        &self,
        item_id: &str,
        custom_title: Option<&str>,
        custom_artist: Option<&str>,
        custom_album: Option<&str>,
        tags: &[String],
        now: i64,
    ) -> Result<(), SonoraError> {
        let tags_json = encode_tags_json(tags);
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let playlist_id: Option<String> =
            sqlx::query_scalar("SELECT playlist_id FROM local_playlist_items WHERE item_id = ?1")
                .bind(item_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
        let Some(pid) = playlist_id else {
            return Err(SonoraError::NotFound(format!(
                "playlist item not found: {item_id}"
            )));
        };
        sqlx::query(
            "UPDATE local_playlist_items SET custom_title = ?1, custom_artist = ?2, custom_album = ?3, tags_json = ?4 WHERE item_id = ?5",
        )
        .bind(custom_title)
        .bind(custom_artist)
        .bind(custom_album)
        .bind(&tags_json)
        .bind(item_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(&pid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Updates custom title, artist, album, cover hash, and tags for a library item (L07).
    pub async fn update_local_playlist_item_full_metadata(
        &self,
        item_id: &str,
        patch: &PlaylistItemMetadataPatch,
        now: i64,
    ) -> Result<LocalPlaylistItem, SonoraError> {
        let clean_opt = |opt: &Option<String>| -> Option<String> {
            opt.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        };
        let custom_title = clean_opt(&patch.custom_title);
        let custom_artist = clean_opt(&patch.custom_artist);
        let custom_album = clean_opt(&patch.custom_album);
        let custom_cover_hash = clean_opt(&patch.custom_cover_hash);
        let dedup_tags = dedup_tags_preserving_order(&patch.tags);
        let tags_json = encode_tags_json(&dedup_tags);

        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let playlist_id: Option<String> =
            sqlx::query_scalar("SELECT playlist_id FROM local_playlist_items WHERE item_id = ?1")
                .bind(item_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
        let Some(pid) = playlist_id else {
            return Err(SonoraError::NotFound(format!(
                "playlist item not found: {item_id}"
            )));
        };

        sqlx::query(
            "UPDATE local_playlist_items SET custom_title = ?1, custom_artist = ?2, custom_album = ?3, custom_cover_hash = ?4, tags_json = ?5 WHERE item_id = ?6",
        )
        .bind(&custom_title)
        .bind(&custom_artist)
        .bind(&custom_album)
        .bind(&custom_cover_hash)
        .bind(&tags_json)
        .bind(item_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(&pid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        let row = sqlx::query(
            "SELECT item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE item_id = ?1",
        )
        .bind(item_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;

        Ok(LocalPlaylistItem {
            item_id: row.get("item_id"),
            playlist_id: row.get("playlist_id"),
            bvid: row.get("bvid"),
            cid: row.get("cid"),
            segment_id: row.get("segment_id"),
            custom_title: row.get("custom_title"),
            custom_artist: row.get("custom_artist"),
            custom_album: row.get("custom_album"),
            custom_cover_hash: row.get("custom_cover_hash"),
            tags: decode_tags_json(row.get("tags_json")),
            position: row.get("position"),
            added_at: row.get("added_at"),
        })
    }

    /// Atomically adds and/or removes tags across multiple library items (L07).
    pub async fn batch_update_playlist_item_tags(
        &self,
        item_ids: &[String],
        add_tags: &[String],
        remove_tags: &[String],
        now: i64,
    ) -> Result<usize, SonoraError> {
        if item_ids.is_empty() || (add_tags.is_empty() && remove_tags.is_empty()) {
            return Ok(0);
        }
        let add_clean = dedup_tags_preserving_order(add_tags);
        let remove_lower: std::collections::HashSet<String> = remove_tags
            .iter()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let mut updated_count = 0usize;
        let mut touched_playlists = std::collections::HashSet::<String>::new();

        for item_id in item_ids {
            let row = sqlx::query(
                "SELECT playlist_id, tags_json FROM local_playlist_items WHERE item_id = ?1",
            )
            .bind(item_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?;
            let Some(r) = row else {
                continue;
            };
            let pid: String = r.get("playlist_id");
            let mut tags = decode_tags_json(r.get("tags_json"));
            tags.retain(|t| !remove_lower.contains(&t.trim().to_lowercase()));
            tags.extend(add_clean.iter().cloned());
            let merged = dedup_tags_preserving_order(&tags);
            let encoded = encode_tags_json(&merged);

            sqlx::query("UPDATE local_playlist_items SET tags_json = ?1 WHERE item_id = ?2")
                .bind(&encoded)
                .bind(item_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            touched_playlists.insert(pid);
            updated_count += 1;
        }

        for pid in touched_playlists {
            sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
                .bind(now)
                .bind(&pid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(updated_count)
    }

    /// Aggregates all distinct tags and usage counts in the library or a single playlist (L07).
    pub async fn list_all_library_tags(
        &self,
        playlist_id: Option<&str>,
    ) -> Result<Vec<TagSummary>, SonoraError> {
        let rows = if let Some(pid) = playlist_id.map(str::trim).filter(|s| !s.is_empty()) {
            sqlx::query("SELECT tags_json FROM local_playlist_items WHERE playlist_id = ?1")
                .bind(pid)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        } else {
            sqlx::query("SELECT tags_json FROM local_playlist_items")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?
        };

        let mut counts: std::collections::HashMap<String, (String, i64)> =
            std::collections::HashMap::new();
        for r in rows {
            for tag in decode_tags_json(r.get("tags_json")) {
                let trimmed = tag.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let key = trimmed.to_lowercase();
                let entry = counts
                    .entry(key)
                    .or_insert_with(|| (trimmed.to_string(), 0));
                entry.1 += 1;
            }
        }
        let mut out: Vec<TagSummary> = counts
            .into_values()
            .map(|(tag, count)| TagSummary { tag, count })
            .collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        Ok(out)
    }

    /// Detects true duplicates within playlists while strictly isolating different parts (`cid`),
    /// different virtual segments (`segment_id`), and different effective clips (L07).
    pub async fn detect_duplicate_playlist_items(
        &self,
        playlist_id: Option<&str>,
    ) -> Result<Vec<DuplicateGroup>, SonoraError> {
        let target_playlists: Vec<(String, String)> = if let Some(pid) =
            playlist_id.map(str::trim).filter(|s| !s.is_empty())
        {
            let row = sqlx::query("SELECT id, title FROM local_playlists WHERE id = ?1")
                .bind(pid)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;
            match row {
                Some(r) => vec![(r.get("id"), r.get("title"))],
                None => Vec::new(),
            }
        } else {
            let rows = sqlx::query(
                    "SELECT id, title FROM local_playlists ORDER BY CASE WHEN id = 'default_library' THEN 0 ELSE 1 END, updated_at DESC",
                )
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
            rows.into_iter()
                .map(|r| (r.get("id"), r.get("title")))
                .collect()
        };

        if target_playlists.is_empty() {
            return Ok(Vec::new());
        }

        // Load P1 cid lookup per bvid so (bvid, cid=0) and (bvid, first_cid) only group when clips match.
        let part_rows =
            sqlx::query("SELECT bvid, cid FROM track_parts WHERE page_num = 1 ORDER BY bvid, cid")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
        let mut first_part_cid: std::collections::HashMap<String, i64> =
            std::collections::HashMap::new();
        for r in part_rows {
            let bvid: String = r.get("bvid");
            let cid: i64 = r.get("cid");
            first_part_cid.entry(bvid).or_insert(cid);
        }

        // Load all clips to compute effective clip signatures without N+1 queries.
        let clip_rows = sqlx::query("SELECT bvid, cid, segments_json FROM track_clips")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        let mut clips_map: std::collections::HashMap<(String, i64), Vec<TrackClipSegment>> =
            std::collections::HashMap::new();
        for r in clip_rows {
            let bvid: String = r.get("bvid");
            let cid: i64 = r.get("cid");
            let json: String = r.get("segments_json");
            if let Ok(segs) = serde_json::from_str::<Vec<TrackClipSegment>>(&json) {
                let norm = normalize_clip_segments(segs);
                if !norm.is_empty() {
                    clips_map.insert((bvid, cid), norm);
                }
            }
        }

        let effective_clip_sig = |bvid: &str, cid: i64| -> String {
            let segs = clips_map.get(&(bvid.to_string(), cid)).or_else(|| {
                if cid > 0 {
                    clips_map.get(&(bvid.to_string(), 0))
                } else {
                    None
                }
            });
            match segs {
                Some(list) if !list.is_empty() => list
                    .iter()
                    .map(|s| format!("{}-{}", s.start_ms, s.end_ms))
                    .collect::<Vec<_>>()
                    .join(","),
                _ => "none".to_string(),
            }
        };

        let mut groups_out = Vec::new();
        for (pid, ptitle) in target_playlists {
            let items = self.get_local_playlist_items(&pid).await?;
            let mut buckets: std::collections::BTreeMap<
                (String, i64, Option<String>, String),
                Vec<LocalPlaylistTrackView>,
            > = std::collections::BTreeMap::new();

            for item in items {
                let sig = effective_clip_sig(&item.track.bvid, item.cid);
                let norm_cid = if item.cid == 0 {
                    first_part_cid.get(&item.track.bvid).copied().unwrap_or(0)
                } else {
                    item.cid
                };
                buckets
                    .entry((
                        item.track.bvid.clone(),
                        norm_cid,
                        item.segment_id.clone(),
                        sig,
                    ))
                    .or_default()
                    .push(item);
            }

            for ((bvid, norm_cid, segment_id, clip_sig), bucket_items) in buckets {
                if bucket_items.len() < 2 {
                    continue;
                }
                let recommended = bucket_items
                    .iter()
                    .max_by_key(|it| {
                        let score = i32::from(
                            it.custom_title
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty()),
                        ) + i32::from(
                            it.custom_artist
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty()),
                        ) + i32::from(
                            it.custom_album
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty()),
                        ) + i32::from(
                            it.custom_cover_hash
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty()),
                        ) + (it.tags.len().min(4) as i32)
                            + i32::from(it.cid > 0);
                        (score, -it.position)
                    })
                    .map(|it| it.item_id.clone())
                    .unwrap_or_else(|| bucket_items[0].item_id.clone());

                let group_key = format!(
                    "{pid}|{bvid}|{norm_cid}|{}|{clip_sig}",
                    segment_id.as_deref().unwrap_or("")
                );
                groups_out.push(DuplicateGroup {
                    group_key,
                    playlist_id: pid.clone(),
                    playlist_title: ptitle.clone(),
                    bvid,
                    cid: norm_cid,
                    segment_id,
                    clip_signature: clip_sig,
                    recommended_keep_item_id: recommended,
                    items: bucket_items,
                });
            }
        }

        Ok(groups_out)
    }

    /// Safely merges duplicate items inside a playlist in one atomic transaction.
    /// Explicitly REJECTS merging different videos, different parts (`cid`), different virtual
    /// segments (`segment_id`), or items with different effective clips (L07).
    pub async fn merge_duplicate_playlist_items(
        &self,
        playlist_id: &str,
        keep_item_id: &str,
        remove_item_ids: &[String],
        merge_metadata: bool,
        now: i64,
    ) -> Result<DuplicateMergeResult, SonoraError> {
        if remove_item_ids.is_empty() {
            return Err(SonoraError::InvalidInput(
                "未选择需要合并移除的重复项".into(),
            ));
        }
        let remove_set: std::collections::HashSet<&str> =
            remove_item_ids.iter().map(|s| s.as_str()).collect();
        if remove_set.contains(keep_item_id) {
            return Err(SonoraError::InvalidInput(
                "保留项不能同时在移除列表中".into(),
            ));
        }

        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let rows = sqlx::query(
            "SELECT item_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        let all_items: Vec<LocalPlaylistItem> = rows
            .into_iter()
            .map(|r| LocalPlaylistItem {
                item_id: r.get("item_id"),
                playlist_id: playlist_id.to_string(),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                position: r.get("position"),
                added_at: r.get("added_at"),
            })
            .collect();

        let Some(keep_orig) = all_items
            .iter()
            .find(|i| i.item_id == keep_item_id)
            .cloned()
        else {
            return Err(SonoraError::NotFound(format!(
                "keep item not found in playlist: {keep_item_id}"
            )));
        };

        let remove_items: Vec<LocalPlaylistItem> = all_items
            .iter()
            .filter(|i| remove_set.contains(i.item_id.as_str()))
            .cloned()
            .collect();
        if remove_items.len() != remove_set.len() {
            return Err(SonoraError::NotFound(
                "部分待合并条目在当前歌单中不存在".into(),
            ));
        }

        // Load P1 cid and effective clips for keep_orig.bvid inside the transaction.
        let first_cid: Option<i64> = sqlx::query_scalar(
            "SELECT cid FROM track_parts WHERE bvid = ?1 AND page_num = 1 ORDER BY cid LIMIT 1",
        )
        .bind(&keep_orig.bvid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        let clip_rows = sqlx::query("SELECT cid, segments_json FROM track_clips WHERE bvid = ?1")
            .bind(&keep_orig.bvid)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
        let mut clip_by_cid: std::collections::HashMap<i64, Vec<TrackClipSegment>> =
            std::collections::HashMap::new();
        for r in clip_rows {
            let c: i64 = r.get("cid");
            let json: String = r.get("segments_json");
            if let Ok(segs) = serde_json::from_str::<Vec<TrackClipSegment>>(&json) {
                let norm = normalize_clip_segments(segs);
                if !norm.is_empty() {
                    clip_by_cid.insert(c, norm);
                }
            }
        }
        let resolve_clips = |cid: i64| -> Vec<TrackClipSegment> {
            clip_by_cid
                .get(&cid)
                .or_else(|| if cid > 0 { clip_by_cid.get(&0) } else { None })
                .cloned()
                .unwrap_or_default()
        };

        let keep_clips = resolve_clips(keep_orig.cid);

        // Strict safety validation: NEVER merge different videos, different parts, different segments, or different clips!
        let mut upgraded_cid = keep_orig.cid;
        for rem in &remove_items {
            if rem.bvid != keep_orig.bvid {
                return Err(SonoraError::InvalidInput(
                    "不能合并不同视频（BV）的条目".into(),
                ));
            }
            if rem.segment_id != keep_orig.segment_id {
                return Err(SonoraError::InvalidInput(
                    "不同虚拟片段/剪辑条目禁止合并".into(),
                ));
            }
            if keep_orig.cid > 0 && rem.cid > 0 && keep_orig.cid != rem.cid {
                return Err(SonoraError::InvalidInput("不同分 P 条目禁止合并".into()));
            }
            if (keep_orig.cid == 0) != (rem.cid == 0) {
                let concrete_cid = keep_orig.cid.max(rem.cid);
                if let Some(p1_cid) = first_cid {
                    if concrete_cid != p1_cid {
                        return Err(SonoraError::InvalidInput(
                            "默认首 P 与非 P1 分 P 条目禁止合并".into(),
                        ));
                    }
                } else {
                    return Err(SonoraError::InvalidInput(
                        "缺少分 P 信息，无法确认 cid=0 与指定分 P 为同一分 P，已拒绝合并".into(),
                    ));
                }
                if upgraded_cid == 0 {
                    upgraded_cid = concrete_cid;
                }
            }
            let rem_clips = resolve_clips(rem.cid);
            if rem_clips != keep_clips {
                return Err(SonoraError::InvalidInput(
                    "不同剪辑片段的条目禁止合并".into(),
                ));
            }
        }

        let mut kept = keep_orig.clone();
        kept.cid = upgraded_cid;
        if merge_metadata {
            let mut merged_tags = kept.tags.clone();
            for rem in &remove_items {
                if kept
                    .custom_title
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    if let Some(ref t) = rem.custom_title {
                        if !t.trim().is_empty() {
                            kept.custom_title = Some(t.trim().to_string());
                        }
                    }
                }
                if kept
                    .custom_artist
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    if let Some(ref a) = rem.custom_artist {
                        if !a.trim().is_empty() {
                            kept.custom_artist = Some(a.trim().to_string());
                        }
                    }
                }
                if kept
                    .custom_album
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    if let Some(ref a) = rem.custom_album {
                        if !a.trim().is_empty() {
                            kept.custom_album = Some(a.trim().to_string());
                        }
                    }
                }
                if kept
                    .custom_cover_hash
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    if let Some(ref c) = rem.custom_cover_hash {
                        if !c.trim().is_empty() {
                            kept.custom_cover_hash = Some(c.trim().to_string());
                        }
                    }
                }
                merged_tags.extend(rem.tags.iter().cloned());
            }
            kept.tags = dedup_tags_preserving_order(&merged_tags);
        }

        let mut survivors: Vec<LocalPlaylistItem> = Vec::with_capacity(all_items.len());
        for item in all_items {
            if remove_set.contains(item.item_id.as_str()) {
                continue;
            }
            if item.item_id == kept.item_id {
                survivors.push(kept.clone());
            } else {
                survivors.push(item);
            }
        }

        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, mut item) in survivors.into_iter().enumerate() {
            item.position = new_pos as i64;
            if item.item_id == kept.item_id {
                kept.position = new_pos as i64;
            }
            let tags_json = encode_tags_json(&item.tags);
            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&item.item_id)
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.segment_id)
            .bind(&item.custom_title)
            .bind(&item.custom_artist)
            .bind(&item.custom_album)
            .bind(&item.custom_cover_hash)
            .bind(&tags_json)
            .bind(new_pos as i64)
            .bind(item.added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;

        Ok(DuplicateMergeResult {
            playlist_id: playlist_id.to_string(),
            kept_item: kept,
            previous_kept_item: keep_orig,
            removed_items: remove_items,
        })
    }

    // ---- Smart playlists (L07) ----

    pub async fn list_smart_playlists(&self) -> Result<Vec<SmartPlaylist>, SonoraError> {
        let rows = sqlx::query(
            "SELECT id, title, description, rules_json, sort_by, limit_count, created_at, updated_at FROM smart_playlists ORDER BY updated_at DESC, created_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let rules_json: String = r.get("rules_json");
            let rule_set: SmartPlaylistRuleSet =
                serde_json::from_str(&rules_json).unwrap_or_default();
            let sort_str: String = r.get("sort_by");
            let sort_by = parse_library_sort_by(&sort_str);
            let limit_count: Option<i64> = r.get("limit_count");
            let limit_u32 = limit_count.and_then(|v| (v > 0).then_some(v as u32));
            let matched = self
                .evaluate_smart_playlist(&rule_set, sort_by, limit_u32)
                .await?
                .len() as i64;
            out.push(SmartPlaylist {
                id: r.get("id"),
                title: r.get("title"),
                description: r.get("description"),
                rule_set,
                sort_by,
                limit_count: limit_u32,
                matched_count: matched,
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
            });
        }
        Ok(out)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Preserve the public playlist DAO contract"
    )]
    pub async fn create_smart_playlist(
        &self,
        id: &str,
        title: &str,
        description: &str,
        rule_set: &SmartPlaylistRuleSet,
        sort_by: LocalLibrarySortBy,
        limit_count: Option<u32>,
        now: i64,
    ) -> Result<SmartPlaylist, SonoraError> {
        let title_clean = title.trim();
        if title_clean.is_empty() {
            return Err(SonoraError::InvalidInput("智能歌单名称不能为空".into()));
        }
        let rules_json = serde_json::to_string(rule_set)
            .map_err(|e| SonoraError::Database(format!("smart playlist rules encode: {e}")))?;
        let sort_str = format_library_sort_by(sort_by);
        let limit_i64 = limit_count.filter(|&v| v > 0).map(|v| v as i64);

        sqlx::query(
            "INSERT INTO smart_playlists (id, title, description, rules_json, sort_by, limit_count, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        )
        .bind(id)
        .bind(title_clean)
        .bind(description.trim())
        .bind(&rules_json)
        .bind(sort_str)
        .bind(limit_i64)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        let matched = self
            .evaluate_smart_playlist(rule_set, sort_by, limit_count.filter(|&v| v > 0))
            .await?
            .len() as i64;

        Ok(SmartPlaylist {
            id: id.to_string(),
            title: title_clean.to_string(),
            description: description.trim().to_string(),
            rule_set: rule_set.clone(),
            sort_by,
            limit_count: limit_count.filter(|&v| v > 0),
            matched_count: matched,
            created_at: now,
            updated_at: now,
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Preserve the public playlist DAO contract"
    )]
    pub async fn update_smart_playlist(
        &self,
        id: &str,
        title: &str,
        description: &str,
        rule_set: &SmartPlaylistRuleSet,
        sort_by: LocalLibrarySortBy,
        limit_count: Option<u32>,
        now: i64,
    ) -> Result<SmartPlaylist, SonoraError> {
        let title_clean = title.trim();
        if title_clean.is_empty() {
            return Err(SonoraError::InvalidInput("智能歌单名称不能为空".into()));
        }
        let existing_created: Option<i64> =
            sqlx::query_scalar("SELECT created_at FROM smart_playlists WHERE id = ?1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;
        let Some(created_at) = existing_created else {
            return Err(SonoraError::NotFound(format!(
                "smart playlist not found: {id}"
            )));
        };
        let rules_json = serde_json::to_string(rule_set)
            .map_err(|e| SonoraError::Database(format!("smart playlist rules encode: {e}")))?;
        let sort_str = format_library_sort_by(sort_by);
        let limit_i64 = limit_count.filter(|&v| v > 0).map(|v| v as i64);

        sqlx::query(
            "UPDATE smart_playlists SET title = ?1, description = ?2, rules_json = ?3, sort_by = ?4, limit_count = ?5, updated_at = ?6 WHERE id = ?7",
        )
        .bind(title_clean)
        .bind(description.trim())
        .bind(&rules_json)
        .bind(sort_str)
        .bind(limit_i64)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        let matched = self
            .evaluate_smart_playlist(rule_set, sort_by, limit_count.filter(|&v| v > 0))
            .await?
            .len() as i64;

        Ok(SmartPlaylist {
            id: id.to_string(),
            title: title_clean.to_string(),
            description: description.trim().to_string(),
            rule_set: rule_set.clone(),
            sort_by,
            limit_count: limit_count.filter(|&v| v > 0),
            matched_count: matched,
            created_at,
            updated_at: now,
        })
    }

    pub async fn delete_smart_playlist(&self, id: &str) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM smart_playlists WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_smart_playlist_items(
        &self,
        id: &str,
    ) -> Result<Vec<LocalPlaylistTrackView>, SonoraError> {
        let row = sqlx::query(
            "SELECT rules_json, sort_by, limit_count FROM smart_playlists WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        let Some(r) = row else {
            return Err(SonoraError::NotFound(format!(
                "smart playlist not found: {id}"
            )));
        };
        let rules_json: String = r.get("rules_json");
        let rule_set: SmartPlaylistRuleSet = serde_json::from_str(&rules_json).unwrap_or_default();
        let sort_str: String = r.get("sort_by");
        let sort_by = parse_library_sort_by(&sort_str);
        let limit_count: Option<i64> = r.get("limit_count");
        let limit_u32 = limit_count.and_then(|v| (v > 0).then_some(v as u32));
        self.evaluate_smart_playlist(&rule_set, sort_by, limit_u32)
            .await
    }

    /// Evaluates a smart playlist rule set dynamically against the local library (L07).
    pub async fn evaluate_smart_playlist(
        &self,
        rule_set: &SmartPlaylistRuleSet,
        sort_by: LocalLibrarySortBy,
        limit_count: Option<u32>,
    ) -> Result<Vec<LocalPlaylistTrackView>, SonoraError> {
        let now = now_unix_secs();
        let rows = sqlx::query(
            r#"
            SELECT
                i.item_id, i.playlist_id, i.position, i.segment_id, i.custom_title,
                i.custom_artist, i.custom_album, i.custom_cover_hash, i.tags_json,
                i.added_at, i.bvid, i.cid,
                CASE WHEN i.cid > 0 THEN COALESCE(ps_exact.play_count, 0)
                     ELSE COALESCE(ps_vid.play_count, 0) END AS play_count,
                CASE WHEN EXISTS (
                    SELECT 1 FROM track_clips tc
                    WHERE tc.bvid = i.bvid AND (tc.cid = i.cid OR (i.cid > 0 AND tc.cid = 0))
                ) THEN 1 ELSE 0 END AS has_clip,
                CASE WHEN lf.bvid IS NOT NULL THEN 1 ELSE 0 END AS is_favorited,
                COALESCE(t.aid, 0) AS aid,
                COALESCE(t.title, i.custom_title, i.bvid) AS title,
                COALESCE(t.owner_mid, 0) AS owner_mid,
                COALESCE(t.owner_name, '') AS owner_name,
                COALESCE(t.cover_url, '') AS cover_url,
                t.cover_hash,
                COALESCE(t.duration_sec, 0) AS duration_sec,
                COALESCE(t.page_count, 1) AS page_count,
                COALESCE(t.is_invalid, 0) AS is_invalid,
                t.palette_json,
                COALESCE(t.updated_at, i.added_at) AS updated_at
            FROM local_playlist_items i
            LEFT JOIN tracks t ON t.bvid = i.bvid
            LEFT JOIN track_play_stats ps_exact ON ps_exact.bvid = i.bvid AND ps_exact.cid = i.cid
            LEFT JOIN track_play_stats ps_vid ON ps_vid.bvid = i.bvid AND ps_vid.cid = 0
            LEFT JOIN local_favorites lf ON lf.bvid = i.bvid
            ORDER BY CASE WHEN i.playlist_id = 'default_library' THEN 0 ELSE 1 END, i.added_at DESC, i.position ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        struct SmartCandidate {
            playlist_id: String,
            play_count: i64,
            has_clip: bool,
            is_favorited: bool,
            view: LocalPlaylistTrackView,
        }

        let mut matched: Vec<SmartCandidate> = Vec::new();
        let mut seen_identity: std::collections::HashSet<(String, i64, Option<String>)> =
            std::collections::HashSet::new();

        for r in rows {
            let playlist_id: String = r.get("playlist_id");
            let is_invalid: i32 = r.get("is_invalid");
            let palette_json: Option<String> = r.get("palette_json");
            let palette = palette_json.and_then(|s| serde_json::from_str(&s).ok());
            let view = LocalPlaylistTrackView {
                item_id: r.get("item_id"),
                position: r.get("position"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                added_at: r.get("added_at"),
                cid: r.get("cid"),
                track: Track {
                    bvid: r.get("bvid"),
                    aid: r.get("aid"),
                    title: r.get("title"),
                    owner_mid: r.get("owner_mid"),
                    owner_name: r.get("owner_name"),
                    cover_url: r.get("cover_url"),
                    cover_hash: r.get("cover_hash"),
                    duration_sec: r.get("duration_sec"),
                    page_count: r.get("page_count"),
                    is_invalid: is_invalid != 0,
                    palette,
                    updated_at: r.get("updated_at"),
                },
            };
            let cand = SmartCandidate {
                playlist_id,
                play_count: r.get("play_count"),
                has_clip: r.get::<i32, _>("has_clip") != 0,
                is_favorited: r.get::<i32, _>("is_favorited") != 0,
                view,
            };

            let passes = if rule_set.rules.is_empty() {
                true
            } else {
                let eval_rule = |rule: &SmartPlaylistRule| -> bool {
                    eval_smart_rule(
                        rule,
                        &cand.playlist_id,
                        &cand.view,
                        cand.play_count,
                        cand.has_clip,
                        cand.is_favorited,
                        now,
                    )
                };
                match rule_set.match_mode {
                    SmartPlaylistMatchMode::All => rule_set.rules.iter().all(eval_rule),
                    SmartPlaylistMatchMode::Any => rule_set.rules.iter().any(eval_rule),
                }
            };

            if passes {
                let key = (
                    cand.view.track.bvid.clone(),
                    cand.view.cid,
                    cand.view.segment_id.clone(),
                );
                if seen_identity.insert(key) {
                    matched.push(cand);
                }
            }
        }

        matched.sort_by(|a, b| match sort_by {
            LocalLibrarySortBy::AddedAtDesc => b
                .view
                .added_at
                .cmp(&a.view.added_at)
                .then_with(|| a.view.item_id.cmp(&b.view.item_id)),
            LocalLibrarySortBy::AddedAtAsc => a
                .view
                .added_at
                .cmp(&b.view.added_at)
                .then_with(|| a.view.item_id.cmp(&b.view.item_id)),
            LocalLibrarySortBy::PlayCountDesc => b
                .play_count
                .cmp(&a.play_count)
                .then_with(|| b.view.added_at.cmp(&a.view.added_at)),
            LocalLibrarySortBy::PlayCountAsc => a
                .play_count
                .cmp(&b.play_count)
                .then_with(|| b.view.added_at.cmp(&a.view.added_at)),
            LocalLibrarySortBy::OwnerNameAsc => a
                .view
                .track
                .owner_name
                .to_lowercase()
                .cmp(&b.view.track.owner_name.to_lowercase())
                .then_with(|| b.view.added_at.cmp(&a.view.added_at)),
            LocalLibrarySortBy::OwnerNameDesc => b
                .view
                .track
                .owner_name
                .to_lowercase()
                .cmp(&a.view.track.owner_name.to_lowercase())
                .then_with(|| b.view.added_at.cmp(&a.view.added_at)),
        });

        if let Some(lim) = limit_count.filter(|&v| v > 0) {
            matched.truncate(lim as usize);
        }

        Ok(matched
            .into_iter()
            .enumerate()
            .map(|(idx, mut c)| {
                c.view.position = idx as i64;
                c.view
            })
            .collect())
    }
    /// Restores previously removed items back to their original positions in a single transaction,
    /// preserving each item's stable `item_id` and custom metadata.
    pub async fn restore_local_playlist_items(
        &self,
        playlist_id: &str,
        removed: &[LocalPlaylistItem],
        now: i64,
    ) -> Result<(), SonoraError> {
        if removed.is_empty() {
            return Ok(());
        }
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT item_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        let mut merged: Vec<LocalPlaylistItem> = rows
            .into_iter()
            .map(|r| LocalPlaylistItem {
                item_id: r.get("item_id"),
                playlist_id: playlist_id.to_string(),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                position: r.get("position"),
                added_at: r.get("added_at"),
            })
            .collect();

        let mut to_insert = removed.to_vec();
        to_insert.sort_by_key(|i| i.position);
        for mut item in to_insert {
            if item.item_id.trim().is_empty() {
                item.item_id = generate_stable_item_id();
            }
            let idx = (item.position.max(0) as usize).min(merged.len());
            merged.insert(idx, item);
        }

        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, item) in merged.into_iter().enumerate() {
            let tags_json = encode_tags_json(&item.tags);
            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&item.item_id)
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.segment_id)
            .bind(&item.custom_title)
            .bind(&item.custom_artist)
            .bind(&item.custom_album)
            .bind(&item.custom_cover_hash)
            .bind(&tags_json)
            .bind(new_pos as i64)
            .bind(item.added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        sqlx::query("UPDATE local_playlists SET updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn delete_local_playlist(&self, id: &str) -> Result<(), SonoraError> {
        if id == DEFAULT_LIBRARY_ID {
            return Err(SonoraError::InvalidInput("默认自建曲库不可删除".into()));
        }
        sqlx::query("DELETE FROM local_playlists WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    // ---- Track clips (timecode trimming) ----

    /// Returns the exact clip for `(bvid, cid)` without fallback.
    pub async fn get_track_clip_exact(
        &self,
        bvid: &str,
        cid: i64,
    ) -> Result<Option<TrackClip>, SonoraError> {
        let exact_key = format!("{bvid}:{cid}");
        let row = sqlx::query(
            "SELECT track_key, bvid, cid, segments_json, updated_at FROM track_clips WHERE track_key = ?1",
        )
        .bind(&exact_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(row.and_then(|r| {
            let json: String = r.get("segments_json");
            let segs: Vec<TrackClipSegment> = serde_json::from_str(&json).ok()?;
            let normalized = normalize_clip_segments(segs);
            if normalized.is_empty() {
                return None;
            }
            Some(TrackClip {
                track_key: r.get("track_key"),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segments: normalized,
                updated_at: r.get("updated_at"),
            })
        }))
    }

    /// Resolves effective clip for playback: exact `(bvid, cid)` first; if `cid > 0` and missing,
    /// falls back ONLY to explicit default `(bvid, 0)`. `cid == 0` NEVER reads another part's clip.
    pub async fn get_track_clip(
        &self,
        bvid: &str,
        cid: i64,
    ) -> Result<Option<TrackClip>, SonoraError> {
        if let Some(exact) = self.get_track_clip_exact(bvid, cid).await? {
            return Ok(Some(exact));
        }
        if cid > 0 {
            return self.get_track_clip_exact(bvid, 0).await;
        }
        Ok(None)
    }

    pub async fn save_track_clip(
        &self,
        bvid: &str,
        cid: i64,
        segments: &[TrackClipSegment],
        now: i64,
    ) -> Result<TrackClip, SonoraError> {
        self.save_track_clip_clamped(bvid, cid, segments, None, now)
            .await
    }

    /// Clamps segments to optional `max_duration_ms`, normalizes (>=500ms, sorted, <=100ms merged).
    /// On invalid/empty result, returns an error and preserves any existing record untouched.
    pub async fn save_track_clip_clamped(
        &self,
        bvid: &str,
        cid: i64,
        segments: &[TrackClipSegment],
        max_duration_ms: Option<u64>,
        now: i64,
    ) -> Result<TrackClip, SonoraError> {
        let normalized = normalize_clip_segments_clamped(segments.to_vec(), max_duration_ms);
        if normalized.is_empty() {
            return Err(SonoraError::InvalidInput(
                "请至少保留一个有效的时间片段（不少于 0.5 秒），原剪辑未被修改".into(),
            ));
        }
        let track_key = format!("{bvid}:{cid}");
        let json = serde_json::to_string(&normalized)
            .map_err(|e| SonoraError::Database(format!("failed to encode clip segments: {e}")))?;

        sqlx::query(
            r#"
            INSERT INTO track_clips (track_key, bvid, cid, segments_json, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(track_key) DO UPDATE SET
                segments_json = excluded.segments_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&track_key)
        .bind(bvid)
        .bind(cid)
        .bind(&json)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(TrackClip {
            track_key,
            bvid: bvid.to_string(),
            cid,
            segments: normalized,
            updated_at: now,
        })
    }

    /// Deletes ONLY the exact `(bvid, cid)` record (never touches other parts or default).
    pub async fn delete_track_clip(&self, bvid: &str, cid: i64) -> Result<(), SonoraError> {
        let exact = format!("{bvid}:{cid}");
        sqlx::query("DELETE FROM track_clips WHERE track_key = ?1")
            .bind(exact)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    /// Deletes track clips according to an explicit scope (`Part`, `Default`, or `AllVideo`).
    pub async fn delete_track_clip_scoped(
        &self,
        bvid: &str,
        cid: i64,
        scope: ClipScope,
    ) -> Result<(), SonoraError> {
        match scope {
            ClipScope::Part => {
                if cid <= 0 {
                    return Err(SonoraError::InvalidInput(
                        "单分 P 清理需要有效的 cid".into(),
                    ));
                }
                self.delete_track_clip(bvid, cid).await
            }
            ClipScope::Default => self.delete_track_clip(bvid, 0).await,
            ClipScope::AllVideo => {
                sqlx::query("DELETE FROM track_clips WHERE bvid = ?1")
                    .bind(bvid)
                    .execute(&self.pool)
                    .await
                    .map_err(db_err)?;
                Ok(())
            }
        }
    }

    pub async fn list_clipped_bvids(&self) -> Result<Vec<String>, SonoraError> {
        let rows = sqlx::query("SELECT DISTINCT bvid FROM track_clips")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(rows.into_iter().map(|r| r.get("bvid")).collect())
    }

    pub async fn get_local_playlist_items(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<LocalPlaylistTrackView>, SonoraError> {
        let rows = sqlx::query(
            r#"
            SELECT i.item_id, i.position, i.segment_id, i.custom_title, i.custom_artist,
                   i.custom_album, i.custom_cover_hash, i.tags_json, i.added_at, i.bvid, i.cid,
                   COALESCE(t.aid, 0) AS aid,
                   COALESCE(t.title, i.custom_title, i.bvid) AS title,
                   COALESCE(t.owner_mid, 0) AS owner_mid,
                   COALESCE(t.owner_name, '') AS owner_name,
                   COALESCE(t.cover_url, '') AS cover_url,
                   t.cover_hash,
                   COALESCE(t.duration_sec, 0) AS duration_sec,
                   COALESCE(t.page_count, 1) AS page_count,
                   COALESCE(t.is_invalid, 0) AS is_invalid,
                   t.palette_json,
                   COALESCE(t.updated_at, i.added_at) AS updated_at
            FROM local_playlist_items i
            LEFT JOIN tracks t ON t.bvid = i.bvid
            WHERE i.playlist_id = ?1
            ORDER BY i.position ASC
            "#,
        )
        .bind(playlist_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let is_invalid: i32 = r.get("is_invalid");
                let palette_json: Option<String> = r.get("palette_json");
                let palette = palette_json.and_then(|s| serde_json::from_str(&s).ok());
                LocalPlaylistTrackView {
                    item_id: r.get("item_id"),
                    position: r.get("position"),
                    segment_id: r.get("segment_id"),
                    custom_title: r.get("custom_title"),
                    custom_artist: r.get("custom_artist"),
                    custom_album: r.get("custom_album"),
                    custom_cover_hash: r.get("custom_cover_hash"),
                    tags: decode_tags_json(r.get("tags_json")),
                    added_at: r.get("added_at"),
                    cid: r.get("cid"),
                    track: Track {
                        bvid: r.get("bvid"),
                        aid: r.get("aid"),
                        title: r.get("title"),
                        owner_mid: r.get("owner_mid"),
                        owner_name: r.get("owner_name"),
                        cover_url: r.get("cover_url"),
                        cover_hash: r.get("cover_hash"),
                        duration_sec: r.get("duration_sec"),
                        page_count: r.get("page_count"),
                        is_invalid: is_invalid != 0,
                        palette,
                        updated_at: r.get("updated_at"),
                    },
                }
            })
            .collect())
    }

    pub async fn reorder_local_playlist_items(
        &self,
        playlist_id: &str,
        ordered_positions: &[i64],
    ) -> Result<(), SonoraError> {
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT item_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        let mut items: Vec<LocalPlaylistItem> = rows
            .into_iter()
            .map(|r| LocalPlaylistItem {
                item_id: r.get("item_id"),
                playlist_id: playlist_id.to_string(),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                segment_id: r.get("segment_id"),
                custom_title: r.get("custom_title"),
                custom_artist: r.get("custom_artist"),
                custom_album: r.get("custom_album"),
                custom_cover_hash: r.get("custom_cover_hash"),
                tags: decode_tags_json(r.get("tags_json")),
                position: r.get("position"),
                added_at: r.get("added_at"),
            })
            .collect();

        let mut reordered = Vec::with_capacity(items.len());
        for &old_pos in ordered_positions {
            if let Some(idx) = items.iter().position(|item| item.position == old_pos) {
                reordered.push(items.remove(idx));
            }
        }
        reordered.extend(items);

        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, item) in reordered.into_iter().enumerate() {
            let tags_json = encode_tags_json(&item.tags);
            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, custom_cover_hash, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&item.item_id)
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.segment_id)
            .bind(&item.custom_title)
            .bind(&item.custom_artist)
            .bind(&item.custom_album)
            .bind(&item.custom_cover_hash)
            .bind(&tags_json)
            .bind(new_pos as i64)
            .bind(item.added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    // ---- Lyrics & history ----

    pub async fn upsert_lyrics(&self, entry: &LyricsEntry) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO lyrics_cache (track_key, source, format, content, offset_ms, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(track_key) DO UPDATE SET
                source = excluded.source,
                format = excluded.format,
                content = excluded.content,
                offset_ms = excluded.offset_ms,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&entry.track_key)
        .bind(&entry.source)
        .bind(&entry.format)
        .bind(&entry.content)
        .bind(entry.offset_ms)
        .bind(entry.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_lyrics(&self, track_key: &str) -> Result<Option<LyricsEntry>, SonoraError> {
        let row = sqlx::query(
            "SELECT track_key, source, format, content, offset_ms, updated_at FROM lyrics_cache WHERE track_key = ?1",
        )
        .bind(track_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        if let Some(r) = row {
            let entry = LyricsEntry {
                track_key: r.get("track_key"),
                source: r.get("source"),
                format: r.get("format"),
                content: r.get("content"),
                offset_ms: r.get("offset_ms"),
                updated_at: r.get("updated_at"),
            };
            if entry.source != "none" && !entry.content.is_empty() {
                return Ok(Some(entry));
            }
            // Fall back to preserved user draft if cache entry was empty/"none".
            if let Some(draft) = self.get_user_lyrics_draft(track_key).await? {
                return Ok(Some(draft));
            }
            return Ok(Some(entry));
        }

        self.get_user_lyrics_draft(track_key).await
    }

    pub async fn get_user_lyrics_draft(
        &self,
        track_key: &str,
    ) -> Result<Option<LyricsEntry>, SonoraError> {
        let row = sqlx::query(
            "SELECT track_key, format, content, offset_ms, updated_at FROM lyrics_user_drafts WHERE track_key = ?1",
        )
        .bind(track_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(row.map(|r| LyricsEntry {
            track_key: r.get("track_key"),
            source: "local".into(),
            format: r.get("format"),
            content: r.get("content"),
            offset_ms: r.get("offset_ms"),
            updated_at: r.get("updated_at"),
        }))
    }

    /// Saves a user-authored or imported lyric draft independently in `lyrics_user_drafts`,
    /// archives any previous active lyrics into `lyrics_revisions`, preserves existing offset
    /// unless overridden, and activates the draft in `lyrics_cache`.
    pub async fn save_user_lyrics(
        &self,
        track_key: &str,
        format: &str,
        content: &str,
        offset_override: Option<i64>,
        note: &str,
        now: i64,
    ) -> Result<LyricsEntry, SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let prev_active = sqlx::query(
            "SELECT source, format, content, offset_ms, updated_at FROM lyrics_cache WHERE track_key = ?1",
        )
        .bind(track_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        let prev_draft = sqlx::query(
            "SELECT format, content, offset_ms, updated_at FROM lyrics_user_drafts WHERE track_key = ?1",
        )
        .bind(track_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        let existing_offset = prev_active
            .as_ref()
            .map(|r| r.get::<i64, _>("offset_ms"))
            .or_else(|| prev_draft.as_ref().map(|r| r.get::<i64, _>("offset_ms")))
            .unwrap_or(0);
        let offset_ms = offset_override.unwrap_or(existing_offset);

        // Archive previous non-empty active entry if it differs from the new content/source/offset.
        if let Some(prev) = prev_active {
            let p_source: String = prev.get("source");
            let p_format: String = prev.get("format");
            let p_content: String = prev.get("content");
            let p_offset: i64 = prev.get("offset_ms");
            let p_updated: i64 = prev.get("updated_at");
            if p_source != "none"
                && !p_content.trim().is_empty()
                && (p_source != "local" || p_content != content || p_offset != offset_ms)
            {
                let latest_rev = sqlx::query(
                    "SELECT source, content, offset_ms FROM lyrics_revisions WHERE track_key = ?1 ORDER BY id DESC LIMIT 1",
                )
                .bind(track_key)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
                let already_archived = latest_rev.is_some_and(|r| {
                    r.get::<String, _>("source") == p_source
                        && r.get::<String, _>("content") == p_content
                        && r.get::<i64, _>("offset_ms") == p_offset
                });
                if !already_archived {
                    sqlx::query(
                        "INSERT INTO lyrics_revisions (track_key, source, format, content, offset_ms, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .bind(track_key)
                    .bind(&p_source)
                    .bind(&p_format)
                    .bind(&p_content)
                    .bind(p_offset)
                    .bind("修改前版本")
                    .bind(p_updated)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }
            }
        }

        sqlx::query(
            r#"
            INSERT INTO lyrics_user_drafts (track_key, format, content, offset_ms, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(track_key) DO UPDATE SET
                format = excluded.format,
                content = excluded.content,
                offset_ms = excluded.offset_ms,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(track_key)
        .bind(format)
        .bind(content)
        .bind(offset_ms)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query(
            r#"
            INSERT INTO lyrics_cache (track_key, source, format, content, offset_ms, updated_at)
            VALUES (?1, 'local', ?2, ?3, ?4, ?5)
            ON CONFLICT(track_key) DO UPDATE SET
                source = 'local',
                format = excluded.format,
                content = excluded.content,
                offset_ms = excluded.offset_ms,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(track_key)
        .bind(format)
        .bind(content)
        .bind(offset_ms)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if !content.trim().is_empty() {
            sqlx::query(
                "INSERT INTO lyrics_revisions (track_key, source, format, content, offset_ms, note, created_at) VALUES (?1, 'local', ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(track_key)
            .bind(format)
            .bind(content)
            .bind(offset_ms)
            .bind(note)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

            sqlx::query(
                "DELETE FROM lyrics_revisions WHERE track_key = ?1 AND id NOT IN (SELECT id FROM lyrics_revisions WHERE track_key = ?1 ORDER BY id DESC LIMIT 30)",
            )
            .bind(track_key)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;

        Ok(LyricsEntry {
            track_key: track_key.to_string(),
            source: "local".into(),
            format: format.to_string(),
            content: content.to_string(),
            offset_ms,
            updated_at: now,
        })
    }

    /// Safely caches an automatically fetched online lyric entry.
    /// NEVER overwrites a user-authored/imported `"local"` entry or existing non-empty lyrics with empty results.
    pub async fn upsert_online_lyrics_safe(
        &self,
        entry: &LyricsEntry,
    ) -> Result<LyricsEntry, SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let existing = sqlx::query(
            "SELECT track_key, source, format, content, offset_ms, updated_at FROM lyrics_cache WHERE track_key = ?1",
        )
        .bind(&entry.track_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        if let Some(r) = existing {
            let ex = LyricsEntry {
                track_key: r.get("track_key"),
                source: r.get("source"),
                format: r.get("format"),
                content: r.get("content"),
                offset_ms: r.get("offset_ms"),
                updated_at: r.get("updated_at"),
            };
            // Protect any local entry or any non-empty existing lyrics when incoming is empty/"none".
            if ex.source == "local"
                || (ex.source != "none"
                    && !ex.content.trim().is_empty()
                    && (entry.source == "none" || entry.content.trim().is_empty()))
            {
                tx.commit().await.map_err(db_err)?;
                return Ok(ex);
            }
        }

        // Also protect independent user drafts if cache was empty.
        let user_draft = sqlx::query(
            "SELECT track_key, format, content, offset_ms, updated_at FROM lyrics_user_drafts WHERE track_key = ?1",
        )
        .bind(&entry.track_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        if let Some(d) = user_draft {
            let content: String = d.get("content");
            if !content.trim().is_empty() {
                let restored = LyricsEntry {
                    track_key: d.get("track_key"),
                    source: "local".into(),
                    format: d.get("format"),
                    content,
                    offset_ms: d.get("offset_ms"),
                    updated_at: d.get("updated_at"),
                };
                tx.commit().await.map_err(db_err)?;
                return Ok(restored);
            }
        }

        sqlx::query(
            r#"
            INSERT INTO lyrics_cache (track_key, source, format, content, offset_ms, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(track_key) DO UPDATE SET
                source = excluded.source,
                format = excluded.format,
                content = excluded.content,
                offset_ms = excluded.offset_ms,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&entry.track_key)
        .bind(&entry.source)
        .bind(&entry.format)
        .bind(&entry.content)
        .bind(entry.offset_ms)
        .bind(entry.updated_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(entry.clone())
    }

    /// Explicitly adopts a user-chosen candidate (from search or refresh preview).
    /// Archives the previous active lyrics in `lyrics_revisions` and NEVER deletes `lyrics_user_drafts`.
    pub async fn apply_selected_lyrics(
        &self,
        entry: &LyricsEntry,
        note: &str,
    ) -> Result<LyricsEntry, SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        if let Some(prev) = sqlx::query(
            "SELECT source, format, content, offset_ms, updated_at FROM lyrics_cache WHERE track_key = ?1",
        )
        .bind(&entry.track_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?
        {
            let p_source: String = prev.get("source");
            let p_format: String = prev.get("format");
            let p_content: String = prev.get("content");
            let p_offset: i64 = prev.get("offset_ms");
            let p_updated: i64 = prev.get("updated_at");
            if p_source != "none"
                && !p_content.trim().is_empty()
                && (p_source != entry.source || p_content != entry.content || p_offset != entry.offset_ms)
            {
                // If previous was a legacy `local` entry not yet copied into `lyrics_user_drafts`, preserve it there too.
                if p_source == "local" {
                    sqlx::query(
                        r#"
                        INSERT OR IGNORE INTO lyrics_user_drafts (track_key, format, content, offset_ms, updated_at)
                        VALUES (?1, ?2, ?3, ?4, ?5)
                        "#,
                    )
                    .bind(&entry.track_key)
                    .bind(&p_format)
                    .bind(&p_content)
                    .bind(p_offset)
                    .bind(p_updated)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }

                let latest_rev = sqlx::query(
                    "SELECT source, content, offset_ms FROM lyrics_revisions WHERE track_key = ?1 ORDER BY id DESC LIMIT 1",
                )
                .bind(&entry.track_key)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
                let already_archived = latest_rev.is_some_and(|r| {
                    r.get::<String, _>("source") == p_source
                        && r.get::<String, _>("content") == p_content
                        && r.get::<i64, _>("offset_ms") == p_offset
                });
                if !already_archived {
                    sqlx::query(
                        "INSERT INTO lyrics_revisions (track_key, source, format, content, offset_ms, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .bind(&entry.track_key)
                    .bind(&p_source)
                    .bind(&p_format)
                    .bind(&p_content)
                    .bind(p_offset)
                    .bind("切换前版本")
                    .bind(p_updated)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }
            }
        }

        sqlx::query(
            r#"
            INSERT INTO lyrics_cache (track_key, source, format, content, offset_ms, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(track_key) DO UPDATE SET
                source = excluded.source,
                format = excluded.format,
                content = excluded.content,
                offset_ms = excluded.offset_ms,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&entry.track_key)
        .bind(&entry.source)
        .bind(&entry.format)
        .bind(&entry.content)
        .bind(entry.offset_ms)
        .bind(entry.updated_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if !entry.content.trim().is_empty() {
            sqlx::query(
                "INSERT INTO lyrics_revisions (track_key, source, format, content, offset_ms, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .bind(&entry.track_key)
            .bind(&entry.source)
            .bind(&entry.format)
            .bind(&entry.content)
            .bind(entry.offset_ms)
            .bind(note)
            .bind(entry.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

            sqlx::query(
                "DELETE FROM lyrics_revisions WHERE track_key = ?1 AND id NOT IN (SELECT id FROM lyrics_revisions WHERE track_key = ?1 ORDER BY id DESC LIMIT 30)",
            )
            .bind(&entry.track_key)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(entry.clone())
    }

    pub async fn list_lyrics_revisions(
        &self,
        track_key: &str,
    ) -> Result<Vec<LyricsRevision>, SonoraError> {
        let rows = sqlx::query(
            "SELECT id, track_key, source, format, content, offset_ms, note, created_at FROM lyrics_revisions WHERE track_key = ?1 ORDER BY id DESC LIMIT 30",
        )
        .bind(track_key)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| LyricsRevision {
                id: r.get("id"),
                track_key: r.get("track_key"),
                source: r.get("source"),
                format: r.get("format"),
                content: r.get("content"),
                offset_ms: r.get("offset_ms"),
                note: r.get("note"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    pub async fn restore_lyrics_revision(
        &self,
        track_key: &str,
        revision_id: i64,
        now: i64,
    ) -> Result<LyricsEntry, SonoraError> {
        let row = sqlx::query(
            "SELECT source, format, content, offset_ms FROM lyrics_revisions WHERE track_key = ?1 AND id = ?2",
        )
        .bind(track_key)
        .bind(revision_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| SonoraError::NotFound("未找到指定的歌词历史版本".into()))?;

        let source: String = row.get("source");
        let format: String = row.get("format");
        let content: String = row.get("content");
        let offset_ms: i64 = row.get("offset_ms");

        if source == "local" {
            self.save_user_lyrics(
                track_key,
                &format,
                &content,
                Some(offset_ms),
                "恢复历史版本",
                now,
            )
            .await
        } else {
            let entry = LyricsEntry {
                track_key: track_key.to_string(),
                source,
                format,
                content,
                offset_ms,
                updated_at: now,
            };
            self.apply_selected_lyrics(&entry, "恢复历史版本").await
        }
    }

    pub async fn add_play_history(
        &self,
        bvid: &str,
        cid: i64,
        title: &str,
        owner_name: &str,
        cover_hash: Option<&str>,
        played_at: i64,
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query(
            "INSERT INTO play_history (bvid, cid, title, owner_name, cover_hash, played_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(bvid)
        .bind(cid)
        .bind(title)
        .bind(owner_name)
        .bind(cover_hash)
        .bind(played_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        if cid > 0 {
            sqlx::query(
                r#"
                INSERT INTO track_play_stats (bvid, cid, play_count, last_played_at)
                VALUES (?1, ?2, 1, ?3)
                ON CONFLICT(bvid, cid) DO UPDATE SET
                    play_count = track_play_stats.play_count + 1,
                    last_played_at = MAX(track_play_stats.last_played_at, excluded.last_played_at)
                "#,
            )
            .bind(bvid)
            .bind(cid)
            .bind(played_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        sqlx::query(
            r#"
            INSERT INTO track_play_stats (bvid, cid, play_count, last_played_at)
            VALUES (?1, 0, 1, ?2)
            ON CONFLICT(bvid, cid) DO UPDATE SET
                play_count = track_play_stats.play_count + 1,
                last_played_at = MAX(track_play_stats.last_played_at, excluded.last_played_at)
            "#,
        )
        .bind(bvid)
        .bind(played_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn list_play_history(
        &self,
        limit: i64,
    ) -> Result<Vec<PlayHistoryEntry>, SonoraError> {
        let rows = sqlx::query(
            "SELECT id, bvid, cid, title, owner_name, cover_hash, played_at FROM play_history ORDER BY played_at DESC LIMIT ?1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| PlayHistoryEntry {
                id: r.get("id"),
                bvid: r.get("bvid"),
                cid: r.get("cid"),
                title: r.get("title"),
                owner_name: r.get("owner_name"),
                cover_hash: r.get("cover_hash"),
                played_at: r.get("played_at"),
            })
            .collect())
    }

    pub async fn set_lyrics_offset(
        &self,
        track_key: &str,
        offset_ms: i64,
        now: i64,
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let active_source: Option<String> =
            sqlx::query_scalar("SELECT source FROM lyrics_cache WHERE track_key = ?1")
                .bind(track_key)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;

        sqlx::query("UPDATE lyrics_cache SET offset_ms = ?1, updated_at = ?2 WHERE track_key = ?3")
            .bind(offset_ms)
            .bind(now)
            .bind(track_key)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        if active_source.as_deref() == Some("local") || active_source.is_none() {
            sqlx::query(
                "UPDATE lyrics_user_drafts SET offset_ms = ?1, updated_at = ?2 WHERE track_key = ?3",
            )
            .bind(offset_ms)
            .bind(now)
            .bind(track_key)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    // ---- Audio cache entries ----

    pub async fn upsert_audio_cache_entry(
        &self,
        entry: &AudioCacheEntry,
    ) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO audio_cache_entries (cache_key, file_path, total_bytes, cached_bytes, chunk_bitmap, last_access_at, resource_etag)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(cache_key) DO UPDATE SET
                file_path = excluded.file_path,
                total_bytes = excluded.total_bytes,
                cached_bytes = excluded.cached_bytes,
                chunk_bitmap = excluded.chunk_bitmap,
                last_access_at = excluded.last_access_at,
                resource_etag = excluded.resource_etag
            "#,
        )
        .bind(&entry.cache_key)
        .bind(&entry.file_path)
        .bind(entry.total_bytes)
        .bind(entry.cached_bytes)
        .bind(&entry.chunk_bitmap)
        .bind(entry.last_access_at)
        .bind(&entry.resource_etag)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_audio_cache_entry(
        &self,
        cache_key: &str,
    ) -> Result<Option<AudioCacheEntry>, SonoraError> {
        let row = sqlx::query(
            "SELECT cache_key, file_path, total_bytes, cached_bytes, chunk_bitmap, last_access_at, resource_etag FROM audio_cache_entries WHERE cache_key = ?1",
        )
        .bind(cache_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(row.map(|r| AudioCacheEntry {
            cache_key: r.get("cache_key"),
            file_path: r.get("file_path"),
            total_bytes: r.get("total_bytes"),
            cached_bytes: r.get("cached_bytes"),
            chunk_bitmap: r.get("chunk_bitmap"),
            last_access_at: r.get("last_access_at"),
            resource_etag: r.get("resource_etag"),
        }))
    }

    pub async fn delete_audio_cache_entry(&self, cache_key: &str) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM audio_cache_entries WHERE cache_key = ?1")
            .bind(cache_key)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn evict_audio_cache_lru(&self, max_bytes: u64) -> Result<u64, SonoraError> {
        self.evict_audio_cache_lru_protected(max_bytes, &[]).await
    }

    /// Evicts oldest audio cache entries using actual on-disk bytes while skipping `protected_keys`
    /// (currently playing / prewarming tracks) and cleaning orphan rows whose files no longer exist.
    pub async fn evict_audio_cache_lru_protected(
        &self,
        max_bytes: u64,
        protected_keys: &[String],
    ) -> Result<u64, SonoraError> {
        let rows = sqlx::query(
            "SELECT cache_key, file_path, cached_bytes, last_access_at FROM audio_cache_entries ORDER BY last_access_at ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        let protected: std::collections::HashSet<&str> =
            protected_keys.iter().map(|s| s.as_str()).collect();

        let mut entries: Vec<(String, String, u64)> = Vec::with_capacity(rows.len());
        let mut total: u64 = 0;

        for r in rows {
            let key: String = r.get("cache_key");
            let path: String = r.get("file_path");
            let db_bytes = (r.get::<i64, _>("cached_bytes").max(0)) as u64;
            let actual_bytes = match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => m.len().max(db_bytes.min(m.len())),
                _ => {
                    // Use DB-reported size if file doesn't exist (e.g. unit test / stale row)
                    // and prune stale disk rows only when path is absolute and missing.
                    db_bytes
                }
            };
            total = total.saturating_add(actual_bytes);
            entries.push((key, path, actual_bytes));
        }

        if total <= max_bytes {
            return Ok(0);
        }

        let mut evicted = 0u64;
        for (key, path, bytes) in entries {
            if total <= max_bytes {
                break;
            }
            if protected.contains(key.as_str()) {
                continue;
            }
            let p = Path::new(&path);
            if p.exists() && std::fs::remove_file(p).is_err() {
                // File is currently locked/in-use on Windows: leave DB row consistent and skip.
                continue;
            }
            sqlx::query("DELETE FROM audio_cache_entries WHERE cache_key = ?1")
                .bind(&key)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
            total = total.saturating_sub(bytes);
            evicted = evicted.saturating_add(1);
        }
        Ok(evicted)
    }

    /// Reconciles `audio_dir` on disk against `audio_cache_entries` (removing crash-orphan `.m4s`
    /// files not present in SQLite and DB rows whose files vanished), then enforces LRU `max_bytes`.
    pub async fn reconcile_audio_cache(
        &self,
        audio_dir: &Path,
        max_bytes: u64,
        protected_keys: &[String],
    ) -> Result<u64, SonoraError> {
        let rows = sqlx::query("SELECT cache_key, file_path FROM audio_cache_entries")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let mut known_paths = std::collections::HashSet::new();
        for r in &rows {
            let key: String = r.get("cache_key");
            let path: String = r.get("file_path");
            let p = Path::new(&path);
            if !p.exists() {
                let _ = sqlx::query("DELETE FROM audio_cache_entries WHERE cache_key = ?1")
                    .bind(&key)
                    .execute(&self.pool)
                    .await;
            } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                known_paths.insert(name.to_string());
            }
        }

        let protected_files: std::collections::HashSet<String> = protected_keys
            .iter()
            .map(|k| {
                let safe: String = k
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                format!("{safe}.m4s")
            })
            .collect();

        if let Ok(read_dir) = std::fs::read_dir(audio_dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if !known_paths.contains(name) && !protected_files.contains(name) {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                }
            }
        }

        self.evict_audio_cache_lru_protected(max_bytes, protected_keys)
            .await
    }

    pub async fn clear_audio_cache_except(&self, protected: &[String]) -> Result<(), SonoraError> {
        let mut q = QueryBuilder::<Sqlite>::new("DELETE FROM audio_cache_entries");
        if !protected.is_empty() {
            q.push(" WHERE cache_key NOT IN (");
            let mut args = q.separated(",");
            for key in protected {
                args.push_bind(key);
            }
            q.push(")");
        }
        q.build().execute(&self.pool).await.map_err(db_err)?;
        Ok(())
    }

    // ---- Track loudness cache (A04 EBU R128) ----

    pub async fn get_track_loudness(
        &self,
        track_key: &str,
    ) -> Result<Option<TrackLoudnessInfo>, SonoraError> {
        let row = sqlx::query(
            r#"
            SELECT track_key, album_key, integrated_lufs, true_peak_dbtp, true_peak_linear,
                   loudness_range_lu, block_histogram_json, updated_at
            FROM track_loudness
            WHERE track_key = ?1
            "#,
        )
        .bind(track_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(row.map(|r| TrackLoudnessInfo {
            track_key: r.get("track_key"),
            album_key: r.get("album_key"),
            integrated_lufs: r.get::<Option<f64>, _>("integrated_lufs").map(|v| v as f32),
            true_peak_dbtp: r.get::<f64, _>("true_peak_dbtp") as f32,
            true_peak_linear: r.get::<f64, _>("true_peak_linear") as f32,
            loudness_range_lu: r.get::<f64, _>("loudness_range_lu") as f32,
            block_histogram_json: r.get("block_histogram_json"),
            updated_at: r.get("updated_at"),
        }))
    }

    pub async fn upsert_track_loudness(&self, info: &TrackLoudnessInfo) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO track_loudness (
                track_key, album_key, integrated_lufs, true_peak_dbtp, true_peak_linear,
                loudness_range_lu, block_histogram_json, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(track_key) DO UPDATE SET
                album_key = excluded.album_key,
                integrated_lufs = excluded.integrated_lufs,
                true_peak_dbtp = excluded.true_peak_dbtp,
                true_peak_linear = excluded.true_peak_linear,
                loudness_range_lu = excluded.loudness_range_lu,
                block_histogram_json = excluded.block_histogram_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&info.track_key)
        .bind(&info.album_key)
        .bind(info.integrated_lufs.map(|v| v as f64))
        .bind(info.true_peak_dbtp as f64)
        .bind(info.true_peak_linear as f64)
        .bind(info.loudness_range_lu as f64)
        .bind(&info.block_histogram_json)
        .bind(info.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn list_album_loudness(
        &self,
        album_key: &str,
    ) -> Result<Vec<TrackLoudnessInfo>, SonoraError> {
        let rows = sqlx::query(
            r#"
            SELECT track_key, album_key, integrated_lufs, true_peak_dbtp, true_peak_linear,
                   loudness_range_lu, block_histogram_json, updated_at
            FROM track_loudness
            WHERE album_key = ?1
            ORDER BY track_key ASC
            "#,
        )
        .bind(album_key)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| TrackLoudnessInfo {
                track_key: r.get("track_key"),
                album_key: r.get("album_key"),
                integrated_lufs: r.get::<Option<f64>, _>("integrated_lufs").map(|v| v as f32),
                true_peak_dbtp: r.get::<f64, _>("true_peak_dbtp") as f32,
                true_peak_linear: r.get::<f64, _>("true_peak_linear") as f32,
                loudness_range_lu: r.get::<f64, _>("loudness_range_lu") as f32,
                block_histogram_json: r.get("block_histogram_json"),
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    pub async fn clear_track_loudness(&self) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM track_loudness")
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    // ---- App settings KV ----

    pub async fn get_settings(&self) -> Result<AppSettings, SonoraError> {
        let row = sqlx::query("SELECT value_json FROM app_settings WHERE key = 'app_settings'")
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        if let Some(r) = row {
            let json: String = r.get("value_json");
            if let Ok(settings) = serde_json::from_str::<AppSettings>(&json) {
                return Ok(settings);
            }
        }
        Ok(AppSettings::default())
    }

    pub async fn save_settings(&self, settings: &AppSettings, now: i64) -> Result<(), SonoraError> {
        let json = serde_json::to_string(settings)
            .map_err(|e| SonoraError::Database(format!("settings serialize error: {e}")))?;
        sqlx::query(
            r#"
            INSERT INTO app_settings (key, value_json, updated_at)
            VALUES ('app_settings', ?1, ?2)
            ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(json)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn get_update_preferences(&self) -> Result<UpdatePrefsLoad, SonoraError> {
        let row = sqlx::query("SELECT value_json FROM app_settings WHERE key = ?1")
            .bind(UPDATE_PREFERENCES_KEY)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        let Some(r) = row else {
            return Ok(UpdatePrefsLoad::Missing);
        };
        let json: String = r.get("value_json");
        match serde_json::from_str::<UpdatePreferences>(&json) {
            Ok(prefs) => Ok(UpdatePrefsLoad::Present(prefs)),
            Err(e) => Ok(UpdatePrefsLoad::Corrupted(e.to_string())),
        }
    }

    pub async fn save_update_preferences(
        &self,
        prefs: &UpdatePreferences,
        now: i64,
    ) -> Result<(), SonoraError> {
        let json = serde_json::to_string(prefs)
            .map_err(|e| SonoraError::Database(format!("update prefs serialize error: {e}")))?;
        sqlx::query(
            r#"
            INSERT INTO app_settings (key, value_json, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(UPDATE_PREFERENCES_KEY)
        .bind(json)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    // ---- Installed Themes & Plugin Sources ----

    pub async fn list_installed_themes(&self) -> Result<Vec<ThemeManifest>, SonoraError> {
        let rows = sqlx::query(
            "SELECT manifest_json, source_url FROM installed_themes ORDER BY updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let json: String = r.get("manifest_json");
            let source_url: Option<String> = r.get("source_url");
            if let Ok(mut manifest) = serde_json::from_str::<ThemeManifest>(&json) {
                manifest.is_builtin = false;
                if manifest.source_url.is_none() {
                    manifest.source_url = source_url;
                }
                out.push(manifest);
            }
        }
        Ok(out)
    }

    pub async fn get_installed_theme(
        &self,
        id: &str,
    ) -> Result<Option<ThemeManifest>, SonoraError> {
        let row =
            sqlx::query("SELECT manifest_json, source_url FROM installed_themes WHERE id = ?1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;
        if let Some(r) = row {
            let json: String = r.get("manifest_json");
            let source_url: Option<String> = r.get("source_url");
            if let Ok(mut manifest) = serde_json::from_str::<ThemeManifest>(&json) {
                manifest.is_builtin = false;
                if manifest.source_url.is_none() {
                    manifest.source_url = source_url;
                }
                return Ok(Some(manifest));
            }
        }
        Ok(None)
    }

    pub async fn upsert_installed_theme(
        &self,
        manifest: &ThemeManifest,
        now: i64,
    ) -> Result<(), SonoraError> {
        let mut stored = manifest.clone();
        stored.is_builtin = false;
        let json = serde_json::to_string(&stored)
            .map_err(|e| SonoraError::Database(format!("theme serialize error: {e}")))?;
        sqlx::query(
            r#"
            INSERT INTO installed_themes (id, manifest_json, source_url, installed_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?4)
            ON CONFLICT(id) DO UPDATE SET
                manifest_json = excluded.manifest_json,
                source_url = COALESCE(excluded.source_url, installed_themes.source_url),
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&stored.id)
        .bind(json)
        .bind(&stored.source_url)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn delete_installed_theme(&self, id: &str) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM installed_themes WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn ensure_default_theme_source(&self, now: i64) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO theme_sources (id, name, url, enabled, is_official, updated_at)
            VALUES (?1, ?2, ?3, 1, 1, ?4)
            "#,
        )
        .bind(OFFICIAL_THEME_SOURCE_ID)
        .bind(OFFICIAL_THEME_SOURCE_NAME)
        .bind(OFFICIAL_THEME_REGISTRY_URL)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn list_theme_sources(&self) -> Result<Vec<ThemePluginSource>, SonoraError> {
        let rows = sqlx::query(
            "SELECT id, name, url, enabled, is_official, updated_at FROM theme_sources ORDER BY is_official DESC, updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(|r| ThemePluginSource {
                id: r.get("id"),
                name: r.get("name"),
                url: r.get("url"),
                enabled: r.get::<i64, _>("enabled") != 0,
                is_official: r.get::<i64, _>("is_official") != 0,
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    pub async fn upsert_theme_source(&self, source: &ThemePluginSource) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO theme_sources (id, name, url, enabled, is_official, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                url = excluded.url,
                enabled = excluded.enabled,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&source.id)
        .bind(&source.name)
        .bind(&source.url)
        .bind(if source.enabled { 1i64 } else { 0i64 })
        .bind(if source.is_official { 1i64 } else { 0i64 })
        .bind(source.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn set_theme_source_enabled(
        &self,
        id: &str,
        enabled: bool,
        now: i64,
    ) -> Result<(), SonoraError> {
        sqlx::query("UPDATE theme_sources SET enabled = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id)
            .bind(if enabled { 1i64 } else { 0i64 })
            .bind(now)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn delete_theme_source(&self, id: &str) -> Result<(), SonoraError> {
        let row = sqlx::query("SELECT is_official FROM theme_sources WHERE id = ?1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        if let Some(r) = row {
            if r.get::<i64, _>("is_official") != 0 {
                return Err(SonoraError::InvalidInput(
                    "官方社区主题源不可删除，可选择停用".into(),
                ));
            }
        }
        sqlx::query("DELETE FROM theme_sources WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    // ---- Real local library search, combined filters & sorting (L03) ----

    pub async fn search_local_library(
        &self,
        req: &LocalLibrarySearchQuery,
    ) -> Result<LocalLibrarySearchResult, SonoraError> {
        let started = Instant::now();
        let page = req.page.max(1);
        let page_size = if req.page_size == 0 {
            24
        } else {
            req.page_size.clamp(1, 200)
        };
        let offset = (page - 1) * page_size;

        let parsed = parse_local_search_filters(req);

        // Shared FROM + WHERE builder helper so count and page queries stay 100% identical.
        let append_where = |qb: &mut QueryBuilder<'_, Sqlite>| {
            qb.push(" WHERE 1=1");

            if let Some(ref pid) = parsed.playlist_id {
                qb.push(" AND i.playlist_id = ");
                qb.push_bind(pid.clone());
            }

            for owner in &parsed.owners {
                let pat = make_like_pattern(owner);
                qb.push(" AND LOWER(COALESCE(t.owner_name, '')) LIKE ");
                qb.push_bind(pat);
                qb.push(" ESCAPE '\\'");
            }

            for artist in &parsed.artists {
                let pat = make_like_pattern(artist);
                qb.push(" AND (LOWER(COALESCE(i.custom_artist, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR (COALESCE(i.custom_artist, '') = '' AND LOWER(COALESCE(t.owner_name, '')) LIKE ");
                qb.push_bind(pat);
                qb.push(" ESCAPE '\\'))");
            }

            for album in &parsed.albums {
                let pat = make_like_pattern(album);
                qb.push(" AND LOWER(COALESCE(i.custom_album, '')) LIKE ");
                qb.push_bind(pat);
                qb.push(" ESCAPE '\\'");
            }

            for tag in &parsed.tags {
                let pat = make_like_pattern(tag);
                qb.push(" AND i.tags_json != '[]' AND EXISTS (SELECT 1 FROM json_each(i.tags_json) je WHERE LOWER(CAST(je.value AS TEXT)) LIKE ");
                qb.push_bind(pat);
                qb.push(" ESCAPE '\\')");
            }

            for part in &parsed.parts {
                let lower = part.to_lowercase();
                let pat = make_like_pattern(&lower);
                let p_num_exact = parse_part_page_token(&lower);
                qb.push(" AND ((i.cid > 0 AND (LOWER(COALESCE(tp.part_title, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\'");
                if let Some(pnum) = p_num_exact {
                    qb.push(" OR tp.page_num = ");
                    qb.push_bind(pnum);
                }
                qb.push(")) OR (i.cid = 0 AND EXISTS (SELECT 1 FROM track_parts tp2 WHERE tp2.bvid = i.bvid AND (LOWER(tp2.part_title) LIKE ");
                qb.push_bind(pat);
                qb.push(" ESCAPE '\\'");
                if let Some(pnum) = p_num_exact {
                    qb.push(" OR tp2.page_num = ");
                    qb.push_bind(pnum);
                }
                qb.push("))))");
            }

            for term in &parsed.free_terms {
                let lower = term.to_lowercase();
                let pat = make_like_pattern(&lower);
                let p_num_exact = parse_part_page_token(&lower);
                qb.push(" AND (LOWER(COALESCE(i.custom_title, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR LOWER(COALESCE(t.title, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR LOWER(COALESCE(i.custom_artist, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR LOWER(COALESCE(t.owner_name, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR LOWER(COALESCE(i.custom_album, '')) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR LOWER(i.bvid) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\' OR (i.tags_json != '[]' AND LOWER(i.tags_json) LIKE ");
                qb.push_bind(pat.clone());
                qb.push(
                    " ESCAPE '\\') OR (i.cid > 0 AND (LOWER(COALESCE(tp.part_title, '')) LIKE ",
                );
                qb.push_bind(pat.clone());
                qb.push(" ESCAPE '\\'");
                if let Some(pnum) = p_num_exact {
                    qb.push(" OR tp.page_num = ");
                    qb.push_bind(pnum);
                }
                qb.push(")) OR (i.cid = 0 AND EXISTS (SELECT 1 FROM track_parts tp3 WHERE tp3.bvid = i.bvid AND (LOWER(tp3.part_title) LIKE ");
                qb.push_bind(pat);
                qb.push(" ESCAPE '\\'");
                if let Some(pnum) = p_num_exact {
                    qb.push(" OR tp3.page_num = ");
                    qb.push_bind(pnum);
                }
                qb.push("))))");
            }
        };

        let base_from = r#"
            FROM local_playlist_items i
            INNER JOIN local_playlists p ON p.id = i.playlist_id
            LEFT JOIN tracks t ON t.bvid = i.bvid
            LEFT JOIN track_parts tp ON tp.bvid = i.bvid AND tp.cid = i.cid AND i.cid > 0
            LEFT JOIN track_play_stats ps_exact ON ps_exact.bvid = i.bvid AND ps_exact.cid = i.cid AND i.cid > 0
            LEFT JOIN track_play_stats ps_vid ON ps_vid.bvid = i.bvid AND ps_vid.cid = 0
        "#;

        let mut count_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new("SELECT COUNT(*) ");
        count_qb.push(base_from);
        append_where(&mut count_qb);
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        let mut data_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            r#"
            SELECT
                i.item_id, i.playlist_id, p.title AS playlist_title, i.position, i.cid,
                i.segment_id, i.custom_title, i.custom_artist, i.custom_album, i.custom_cover_hash, i.tags_json,
                i.added_at, i.bvid,
                tp.part_title, tp.page_num,
                CASE WHEN i.cid > 0 THEN COALESCE(ps_exact.play_count, 0)
                     ELSE COALESCE(ps_vid.play_count, 0) END AS play_count,
                COALESCE(t.aid, 0) AS aid,
                COALESCE(t.title, i.custom_title, i.bvid) AS title,
                COALESCE(t.owner_mid, 0) AS owner_mid,
                COALESCE(t.owner_name, '') AS owner_name,
                COALESCE(t.cover_url, '') AS cover_url,
                t.cover_hash,
                COALESCE(t.duration_sec, 0) AS duration_sec,
                COALESCE(t.page_count, 1) AS page_count,
                COALESCE(t.is_invalid, 0) AS is_invalid,
                t.palette_json,
                COALESCE(t.updated_at, i.added_at) AS updated_at
            "#,
        );
        data_qb.push(base_from);
        append_where(&mut data_qb);

        let order_clause = match req.sort_by {
            LocalLibrarySortBy::AddedAtDesc => " ORDER BY i.added_at DESC, i.item_id ASC",
            LocalLibrarySortBy::AddedAtAsc => " ORDER BY i.added_at ASC, i.item_id ASC",
            LocalLibrarySortBy::PlayCountDesc => {
                " ORDER BY play_count DESC, i.added_at DESC, i.item_id ASC"
            }
            LocalLibrarySortBy::PlayCountAsc => {
                " ORDER BY play_count ASC, i.added_at DESC, i.item_id ASC"
            }
            LocalLibrarySortBy::OwnerNameAsc => {
                " ORDER BY LOWER(COALESCE(t.owner_name, '')) ASC, i.added_at DESC, i.item_id ASC"
            }
            LocalLibrarySortBy::OwnerNameDesc => {
                " ORDER BY LOWER(COALESCE(t.owner_name, '')) DESC, i.added_at DESC, i.item_id ASC"
            }
        };
        data_qb.push(order_clause);
        data_qb.push(" LIMIT ");
        data_qb.push_bind(page_size as i64);
        data_qb.push(" OFFSET ");
        data_qb.push_bind(offset as i64);

        let rows = data_qb
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let items: Vec<LocalLibrarySearchHit> = rows
            .into_iter()
            .map(|r| {
                let is_invalid: i32 = r.get("is_invalid");
                let palette_json: Option<String> = r.get("palette_json");
                let palette = palette_json.and_then(|s| serde_json::from_str(&s).ok());
                LocalLibrarySearchHit {
                    item_id: r.get("item_id"),
                    playlist_id: r.get("playlist_id"),
                    playlist_title: r.get("playlist_title"),
                    position: r.get("position"),
                    cid: r.get("cid"),
                    segment_id: r.get("segment_id"),
                    custom_title: r.get("custom_title"),
                    custom_artist: r.get("custom_artist"),
                    custom_album: r.get("custom_album"),
                    custom_cover_hash: r.get("custom_cover_hash"),
                    tags: decode_tags_json(r.get("tags_json")),
                    part_title: r.get("part_title"),
                    part_num: r.get("page_num"),
                    added_at: r.get("added_at"),
                    play_count: r.get("play_count"),
                    track: Track {
                        bvid: r.get("bvid"),
                        aid: r.get("aid"),
                        title: r.get("title"),
                        owner_mid: r.get("owner_mid"),
                        owner_name: r.get("owner_name"),
                        cover_url: r.get("cover_url"),
                        cover_hash: r.get("cover_hash"),
                        duration_sec: r.get("duration_sec"),
                        page_count: r.get("page_count"),
                        is_invalid: is_invalid != 0,
                        palette,
                        updated_at: r.get("updated_at"),
                    },
                }
            })
            .collect();

        let total_u64 = total.max(0) as u64;
        let has_more = (offset as u64 + items.len() as u64) < total_u64;
        let elapsed_ms = started.elapsed().as_millis() as u64;

        Ok(LocalLibrarySearchResult {
            items,
            total: total_u64,
            page,
            page_size,
            has_more,
            elapsed_ms,
        })
    }
}

#[derive(Debug, Default)]
struct ParsedLocalSearchFilters {
    playlist_id: Option<String>,
    artists: Vec<String>,
    owners: Vec<String>,
    parts: Vec<String>,
    tags: Vec<String>,
    albums: Vec<String>,
    free_terms: Vec<String>,
}

fn make_like_pattern(raw: &str) -> String {
    let escaped = raw
        .to_lowercase()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

fn parse_part_page_token(lower: &str) -> Option<i64> {
    let stripped = lower
        .strip_prefix('p')
        .or_else(|| lower.strip_prefix("part"))
        .unwrap_or(lower)
        .trim();
    if stripped.is_empty() || !stripped.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    stripped.parse::<i64>().ok().filter(|&n| n > 0)
}

fn tokenize_search_input(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn parse_local_search_filters(req: &LocalLibrarySearchQuery) -> ParsedLocalSearchFilters {
    let mut out = ParsedLocalSearchFilters {
        playlist_id: req
            .playlist_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        ..Default::default()
    };

    if let Some(v) = req
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.artists.push(v.to_string());
    }
    if let Some(v) = req
        .owner_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.owners.push(v.to_string());
    }
    if let Some(v) = req.part.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.parts.push(v.to_string());
    }
    if let Some(v) = req.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        for piece in v.split([',', '，']) {
            let p = piece.trim();
            if !p.is_empty() {
                out.tags.push(p.to_string());
            }
        }
    }
    if let Some(v) = req
        .album
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.albums.push(v.to_string());
    }

    for token in tokenize_search_input(&req.query) {
        if let Some((key, val)) = token.split_once(':').or_else(|| token.split_once('：')) {
            let val = val.trim();
            if !val.is_empty() {
                match key.trim().to_lowercase().as_str() {
                    "up" | "owner" | "up主" | "author" => {
                        out.owners.push(val.to_string());
                        continue;
                    }
                    "artist" | "singer" | "歌手" => {
                        out.artists.push(val.to_string());
                        continue;
                    }
                    "tag" | "标签" => {
                        out.tags.push(val.to_string());
                        continue;
                    }
                    "album" | "专辑" => {
                        out.albums.push(val.to_string());
                        continue;
                    }
                    "part" | "p" | "分p" => {
                        out.parts.push(val.to_string());
                        continue;
                    }
                    _ => {}
                }
            }
        }
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            out.free_terms.push(trimmed.to_string());
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migration_has_all_tables_and_no_secret_columns() {
        let db = Database::open_in_memory().await.unwrap();
        let cols = sqlx::query("PRAGMA table_info(accounts)")
            .fetch_all(db.pool())
            .await
            .unwrap();
        let names: Vec<String> = cols.iter().map(|r| r.get("name")).collect();
        assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("sessdata")));
        assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("bili_jct")));
        assert!(!names
            .iter()
            .any(|n| n.eq_ignore_ascii_case("refresh_token")));

        let tables = sqlx::query("SELECT name FROM sqlite_master WHERE type = 'table'")
            .fetch_all(db.pool())
            .await
            .unwrap();
        let table_names: Vec<String> = tables.iter().map(|r| r.get("name")).collect();
        for expected in [
            "accounts",
            "fav_folders",
            "tracks",
            "track_parts",
            "folder_tracks",
            "local_playlists",
            "local_playlist_items",
            "lyrics_cache",
            "play_history",
            "audio_cache_entries",
            "app_settings",
        ] {
            assert!(
                table_names.iter().any(|t| t == expected),
                "missing table {expected}"
            );
        }
    }

    #[tokio::test]
    async fn dao_roundtrip_and_foreign_key_cascade() {
        let db = Database::open_in_memory().await.unwrap();
        let acc = AccountInfo {
            mid: 42,
            uname: "TestUser".into(),
            face_url: "https://i0.hdslb.com/bfs/face/test.jpg".into(),
            face_hash: None,
            vip: VipInfo {
                status: 1,
                vip_type: 2,
                label: "年度大会员".into(),
            },
            updated_at: 1000,
        };
        db.upsert_account(&acc).await.unwrap();
        assert_eq!(db.get_latest_account().await.unwrap(), Some(acc));

        let folder = FavFolder {
            media_id: 999,
            owner_mid: 42,
            account_mid: 42,
            kind: FolderKind::Created,
            title: "Lossless Favorites".into(),
            intro: "Hi-Res".into(),
            cover_url: None,
            cover_hash: None,
            media_count: 1,
            is_private: true,
            is_default: true,
            sort_order: 0,
            synced_at: 1000,
        };
        db.replace_fav_folders(42, &[folder]).await.unwrap();
        assert_eq!(db.list_fav_folders().await.unwrap().len(), 1);

        let track = Track {
            bvid: "BV1TEST12345".into(),
            aid: 12345,
            title: "Test Hi-Res".into(),
            owner_mid: 77,
            owner_name: "Artist".into(),
            cover_url: "https://i0.hdslb.com/cover.jpg".into(),
            cover_hash: Some("deadbeef".into()),
            duration_sec: 240,
            page_count: 2,
            is_invalid: false,
            palette: None,
            updated_at: 1000,
        };
        db.replace_folder_tracks(
            999,
            &[FolderTrackItem {
                track: track.clone(),
                position: 0,
                fav_time: 1000,
            }],
        )
        .await
        .unwrap();
        db.replace_track_parts(
            &track.bvid,
            &[
                TrackPart {
                    bvid: track.bvid.clone(),
                    cid: 101,
                    page_num: 1,
                    part_title: "Part 1".into(),
                    duration_sec: 120,
                },
                TrackPart {
                    bvid: track.bvid.clone(),
                    cid: 102,
                    page_num: 2,
                    part_title: "Part 2".into(),
                    duration_sec: 120,
                },
            ],
        )
        .await
        .unwrap();

        assert_eq!(db.get_folder_tracks(999).await.unwrap().len(), 1);
        assert_eq!(db.get_track_parts(&track.bvid).await.unwrap().len(), 2);

        // Cascade delete folder -> folder_tracks
        db.delete_fav_folder(999).await.unwrap();
        assert!(db.get_folder_tracks(999).await.unwrap().is_empty());

        // Settings roundtrip
        let s = AppSettings {
            crossfade_secs: 4.5,
            ..AppSettings::default()
        };
        db.save_settings(&s, 1000).await.unwrap();
        let loaded = db.get_settings().await.unwrap();
        assert!((loaded.crossfade_secs - 4.5).abs() < f32::EPSILON);

        // Local playlist CRUD + reorder
        let pl = db
            .create_local_playlist("pl-1", "Mix", "Mixed parts", 1000)
            .await
            .unwrap();
        db.add_local_playlist_items(
            &pl.id,
            &[
                LocalPlaylistItem {
                    item_id: String::new(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1A".into(),
                    cid: 11,
                    segment_id: None,
                    custom_title: Some("Track A".into()),
                    custom_artist: None,
                    custom_album: None,
                    custom_cover_hash: None,
                    tags: Vec::new(),
                    position: 0,
                    added_at: 1000,
                },
                LocalPlaylistItem {
                    item_id: String::new(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1B".into(),
                    cid: 22,
                    segment_id: None,
                    custom_title: Some("Track B".into()),
                    custom_artist: None,
                    custom_album: None,
                    custom_cover_hash: None,
                    tags: Vec::new(),
                    position: 1,
                    added_at: 1001,
                },
            ],
        )
        .await
        .unwrap();
        let before = db.get_local_playlist_items(&pl.id).await.unwrap();
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].track.bvid, "BV1A");
        db.reorder_local_playlist_items(&pl.id, &[1, 0])
            .await
            .unwrap();
        let after = db.get_local_playlist_items(&pl.id).await.unwrap();
        assert_eq!(after[0].track.bvid, "BV1B");
        assert_eq!(after[1].track.bvid, "BV1A");

        // Batch upsert + rename + remove item with position compaction
        db.upsert_tracks_batch(std::slice::from_ref(&track))
            .await
            .unwrap();
        db.rename_local_playlist(&pl.id, "Renamed Mix", 1010)
            .await
            .unwrap();
        db.remove_local_playlist_item(&pl.id, 0, 1011)
            .await
            .unwrap();
        let after_rm = db.get_local_playlist_items(&pl.id).await.unwrap();
        assert_eq!(after_rm.len(), 1);
        assert_eq!(after_rm[0].position, 0);
        assert_eq!(after_rm[0].track.bvid, "BV1A");

        // Lyrics offset update
        db.upsert_lyrics(&LyricsEntry {
            track_key: "BV1A:11".into(),
            source: "lrclib".into(),
            format: "lrc".into(),
            content: "[00:01.00]Hello".into(),
            offset_ms: 0,
            updated_at: 1000,
        })
        .await
        .unwrap();
        db.set_lyrics_offset("BV1A:11", -300, 1005).await.unwrap();
        let lyr = db.get_lyrics("BV1A:11").await.unwrap().unwrap();
        assert_eq!(lyr.offset_ms, -300);

        // Audio cache entry persistence + LRU eviction
        db.upsert_audio_cache_entry(&AudioCacheEntry {
            cache_key: "k1".into(),
            file_path: "nonexistent1.m4s".into(),
            total_bytes: 1000,
            cached_bytes: 600,
            chunk_bitmap: vec![1],
            last_access_at: 10,
            resource_etag: Some("\"v1\"".into()),
        })
        .await
        .unwrap();
        db.upsert_audio_cache_entry(&AudioCacheEntry {
            cache_key: "k2".into(),
            file_path: "nonexistent2.m4s".into(),
            total_bytes: 1000,
            cached_bytes: 600,
            chunk_bitmap: vec![1],
            last_access_at: 20,
            resource_etag: Some("\"v2\"".into()),
        })
        .await
        .unwrap();
        assert!(db.get_audio_cache_entry("k1").await.unwrap().is_some());
        let evicted = db.evict_audio_cache_lru(800).await.unwrap();
        assert_eq!(evicted, 1);
        assert!(db.get_audio_cache_entry("k1").await.unwrap().is_none());
        assert!(db.get_audio_cache_entry("k2").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn default_library_and_track_clips_dao() {
        let db = Database::open_in_memory().await.unwrap();
        let def = db.ensure_default_library(100).await.unwrap();
        assert_eq!(def.id, DEFAULT_LIBRARY_ID);
        assert!(def.is_default);

        // Creating another playlist with a newer timestamp should still keep default_library first.
        db.create_local_playlist("pl-custom", "夜晚听歌", "", 9999)
            .await
            .unwrap();
        let list = db.list_local_playlists().await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, DEFAULT_LIBRARY_ID);
        assert!(list[0].is_default);
        assert_eq!(list[1].id, "pl-custom");
        assert!(!list[1].is_default);

        // Default library cannot be deleted.
        assert!(db.delete_local_playlist(DEFAULT_LIBRARY_ID).await.is_err());

        // Track clips save/get/fallback/list/delete.
        let saved = db
            .save_track_clip(
                "BV1CLIP001",
                0,
                &[
                    TrackClipSegment {
                        start_ms: 45_000,
                        end_ms: 120_000,
                    },
                    TrackClipSegment {
                        start_ms: 12_000,
                        end_ms: 30_000,
                    },
                ],
                200,
            )
            .await
            .unwrap();
        assert_eq!(saved.segments.len(), 2);
        assert_eq!(saved.segments[0].start_ms, 12_000);

        // Exact cid=999 falls back to saved cid=0.
        let fetched = db.get_track_clip("BV1CLIP001", 999).await.unwrap().unwrap();
        assert_eq!(fetched.segments, saved.segments);

        // Save specific cid=999 overrides fallback.
        db.save_track_clip(
            "BV1CLIP001",
            999,
            &[TrackClipSegment {
                start_ms: 5_000,
                end_ms: 50_000,
            }],
            250,
        )
        .await
        .unwrap();
        let fetched_exact = db.get_track_clip("BV1CLIP001", 999).await.unwrap().unwrap();
        assert_eq!(fetched_exact.segments.len(), 1);
        assert_eq!(fetched_exact.segments[0].start_ms, 5_000);

        let bvids = db.list_clipped_bvids().await.unwrap();
        assert_eq!(bvids, vec!["BV1CLIP001".to_string()]);

        // Deleting default (cid=0) must NOT delete exact part cid=999.
        db.delete_track_clip_scoped("BV1CLIP001", 0, ClipScope::Default)
            .await
            .unwrap();
        assert!(db.get_track_clip("BV1CLIP001", 0).await.unwrap().is_none());
        assert!(db
            .get_track_clip("BV1CLIP001", 999)
            .await
            .unwrap()
            .is_some());

        // Explicit AllVideo deletes every scope for that BV.
        db.delete_track_clip_scoped("BV1CLIP001", 0, ClipScope::AllVideo)
            .await
            .unwrap();
        assert!(db.list_clipped_bvids().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn p03_multi_p_clips_isolation_scopes_and_invalid_save() {
        let db = Database::open_in_memory().await.unwrap();
        let bvid = "BV1MULTIP03";

        // Create P1 (cid=101), P2 (cid=102), and explicit Default (cid=0).
        db.save_track_clip_clamped(
            bvid,
            101,
            &[TrackClipSegment {
                start_ms: 10_000,
                end_ms: 50_000,
            }],
            Some(120_000),
            100,
        )
        .await
        .unwrap();
        db.save_track_clip_clamped(
            bvid,
            102,
            &[TrackClipSegment {
                start_ms: 20_000,
                end_ms: 180_000,
            }],
            Some(90_000), // clamped to 90_000
            110,
        )
        .await
        .unwrap();
        db.save_track_clip_clamped(
            bvid,
            0,
            &[TrackClipSegment {
                start_ms: 5_000,
                end_ms: 40_000,
            }],
            Some(120_000),
            120,
        )
        .await
        .unwrap();

        // P2 was clamped to duration 90_000.
        let p2 = db.get_track_clip(bvid, 102).await.unwrap().unwrap();
        assert_eq!(
            p2.segments,
            vec![TrackClipSegment {
                start_ms: 20_000,
                end_ms: 90_000
            }]
        );

        // Invalid save (segment < 500ms) returns Err AND preserves existing P1 data!
        let invalid_res = db
            .save_track_clip_clamped(
                bvid,
                101,
                &[TrackClipSegment {
                    start_ms: 1_000,
                    end_ms: 1_200,
                }],
                Some(120_000),
                130,
            )
            .await;
        assert!(invalid_res.is_err());
        let p1_after_invalid = db.get_track_clip(bvid, 101).await.unwrap().unwrap();
        assert_eq!(
            p1_after_invalid.segments,
            vec![TrackClipSegment {
                start_ms: 10_000,
                end_ms: 50_000
            }]
        );

        // Clearing P1 does NOT affect P2 or Default; P1 now falls back to Default for playback,
        // while exact lookup for P1 is None.
        db.delete_track_clip_scoped(bvid, 101, ClipScope::Part)
            .await
            .unwrap();
        assert!(db.get_track_clip_exact(bvid, 101).await.unwrap().is_none());
        let p1_fallback = db.get_track_clip(bvid, 101).await.unwrap().unwrap();
        assert_eq!(p1_fallback.cid, 0);
        assert_eq!(
            db.get_track_clip(bvid, 102).await.unwrap().unwrap().cid,
            102
        );

        // Clearing Default does NOT affect P2, and querying cid=0 MUST NOT read P2!
        db.delete_track_clip_scoped(bvid, 0, ClipScope::Default)
            .await
            .unwrap();
        assert!(db.get_track_clip(bvid, 0).await.unwrap().is_none());
        assert!(db.get_track_clip(bvid, 101).await.unwrap().is_none());
        assert_eq!(
            db.get_track_clip(bvid, 102).await.unwrap().unwrap().cid,
            102
        );

        // AllVideo clears remaining P2.
        db.delete_track_clip_scoped(bvid, 0, ClipScope::AllVideo)
            .await
            .unwrap();
        assert!(db.get_track_clip(bvid, 102).await.unwrap().is_none());
        assert!(db.list_clipped_bvids().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn themes_and_plugin_sources_dao() {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_theme_source(100).await.unwrap();
        db.ensure_default_theme_source(200).await.unwrap();

        let sources = db.list_theme_sources().await.unwrap();
        assert_eq!(sources.len(), 1);
        assert!(sources[0].is_official);
        assert!(sources[0].enabled);

        // Cannot delete official source, can toggle it
        assert!(db
            .delete_theme_source(OFFICIAL_THEME_SOURCE_ID)
            .await
            .is_err());
        db.set_theme_source_enabled(OFFICIAL_THEME_SOURCE_ID, false, 210)
            .await
            .unwrap();
        assert!(!db.list_theme_sources().await.unwrap()[0].enabled);

        // Add & remove custom source
        db.upsert_theme_source(&ThemePluginSource {
            id: "community-a".into(),
            name: "Community A".into(),
            url: "https://example.com/registry.json".into(),
            enabled: true,
            is_official: false,
            updated_at: 220,
        })
        .await
        .unwrap();
        assert_eq!(db.list_theme_sources().await.unwrap().len(), 2);
        db.delete_theme_source("community-a").await.unwrap();
        assert_eq!(db.list_theme_sources().await.unwrap().len(), 1);

        // Installed theme CRUD
        let mut custom = sonora_shared::builtin_default_theme();
        custom.id = "my-studio-theme".into();
        custom.name = "Studio Test".into();
        custom.is_builtin = true; // DAO forces false on storage
        custom.source_url = Some("https://example.com/studio.sonora-theme.json".into());
        db.upsert_installed_theme(&custom, 300).await.unwrap();

        let got = db
            .get_installed_theme("my-studio-theme")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.name, "Studio Test");
        assert!(!got.is_builtin);
        assert_eq!(db.list_installed_themes().await.unwrap().len(), 1);

        db.delete_installed_theme("my-studio-theme").await.unwrap();
        assert!(db
            .get_installed_theme("my-studio-theme")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn update_preferences_independent_of_app_settings_and_handles_corruption() {
        let db = Database::open_in_memory().await.unwrap();

        // Missing on fresh/legacy DB
        assert_eq!(
            db.get_update_preferences().await.unwrap(),
            UpdatePrefsLoad::Missing
        );

        // Save explicit disabled state
        let prefs = UpdatePreferences {
            enabled: false,
            last_success_at: Some(1_700_000_000),
            last_attempt_at: Some(1_700_000_000),
            last_notified_version: Some("0.2.0".into()),
            backoff_until: None,
        };
        db.save_update_preferences(&prefs, 1_700_000_001)
            .await
            .unwrap();

        // Modifying general app settings (e.g. EQ, theme) must NOT overwrite update_preferences
        let mut settings = AppSettings::default();
        settings.eq.enabled = true;
        settings.active_theme_id = "nordic-frost".into();
        db.save_settings(&settings, 1_700_000_010).await.unwrap();

        assert_eq!(
            db.get_update_preferences().await.unwrap(),
            UpdatePrefsLoad::Present(prefs)
        );
        let reloaded_settings = db.get_settings().await.unwrap();
        assert!(reloaded_settings.eq.enabled);
        assert_eq!(reloaded_settings.active_theme_id, "nordic-frost");

        // Corrupted JSON is surfaced explicitly instead of silently defaulting to enabled
        sqlx::query("UPDATE app_settings SET value_json = '{not-json' WHERE key = ?1")
            .bind(UPDATE_PREFERENCES_KEY)
            .execute(db.pool())
            .await
            .unwrap();
        match db.get_update_preferences().await.unwrap() {
            UpdatePrefsLoad::Corrupted(_) => {}
            other => panic!("expected Corrupted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn quality_pref_roundtrips_all_variants_and_migrates_legacy_value() {
        use sonora_shared::AudioQualityPref;

        let db = Database::open_in_memory().await.unwrap();
        for pref in [
            AudioQualityPref::AutoMax,
            AudioQualityPref::LosslessOnlyFallbackHQ,
            AudioQualityPref::HighAac,
            AudioQualityPref::DataSaver,
        ] {
            let s = AppSettings {
                quality_pref: pref,
                ..AppSettings::default()
            };
            db.save_settings(&s, 1000).await.unwrap();
            let loaded = db.get_settings().await.unwrap();
            assert_eq!(loaded.quality_pref, pref);
        }

        // Legacy 0.1.0 JSON stored "lossless_only_fallback_h_q" in app_settings.
        let legacy_json = serde_json::to_string(&AppSettings::default())
            .unwrap()
            .replace("\"auto_max\"", "\"lossless_only_fallback_h_q\"");
        sqlx::query(
            "INSERT OR REPLACE INTO app_settings (key, value_json, updated_at) VALUES ('app_settings', ?1, 2000)",
        )
        .bind(&legacy_json)
        .execute(db.pool())
        .await
        .unwrap();

        let loaded = db.get_settings().await.unwrap();
        assert_eq!(
            loaded.quality_pref,
            AudioQualityPref::LosslessOnlyFallbackHQ
        );

        // Re-saving persists the canonical wire value.
        db.save_settings(&loaded, 2001).await.unwrap();
        let raw: String =
            sqlx::query_scalar("SELECT value_json FROM app_settings WHERE key = 'app_settings'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert!(raw.contains("\"lossless_only_fallback_hq\""));
        assert!(!raw.contains("\"lossless_only_fallback_h_q\""));
    }

    #[tokio::test]
    async fn p02_lyrics_user_draft_offset_revisions_survive_empty_refresh() {
        let db = Database::open_in_memory().await.unwrap();
        let key = "BV1LYRICS01:1001";

        // 1. User writes custom lyrics and sets +500ms offset.
        let saved = db
            .save_user_lyrics(
                key,
                "lrc",
                "[00:05.00]手写第一句\n[00:10.00]手写第二句",
                None,
                "手动编辑",
                1000,
            )
            .await
            .unwrap();
        assert_eq!(saved.source, "local");
        assert_eq!(saved.offset_ms, 0);

        db.set_lyrics_offset(key, 500, 1005).await.unwrap();
        let after_offset = db.get_lyrics(key).await.unwrap().unwrap();
        assert_eq!(after_offset.offset_ms, 500);

        // 2. Simulated offline / empty auto-refresh MUST NOT overwrite local draft or offset.
        let after_empty = db
            .upsert_online_lyrics_safe(&LyricsEntry {
                track_key: key.into(),
                source: "none".into(),
                format: "plain".into(),
                content: String::new(),
                offset_ms: 0,
                updated_at: 1010,
            })
            .await
            .unwrap();
        assert_eq!(after_empty.source, "local");
        assert_eq!(after_empty.offset_ms, 500);
        assert!(after_empty.content.contains("手写第一句"));

        // Even an incoming online candidate from automatic fetch cannot clobber local draft.
        let after_auto_online = db
            .upsert_online_lyrics_safe(&LyricsEntry {
                track_key: key.into(),
                source: "lrclib".into(),
                format: "lrc".into(),
                content: "[00:05.00]自动抓取结果".into(),
                offset_ms: 0,
                updated_at: 1015,
            })
            .await
            .unwrap();
        assert_eq!(after_auto_online.source, "local");
        assert_eq!(after_auto_online.offset_ms, 500);

        // 3. Re-editing user lyrics preserves +500ms offset unless explicitly overridden.
        let edited = db
            .save_user_lyrics(
                key,
                "lrc",
                "[00:05.00]手写第一句（修订）\n[00:10.00]手写第二句",
                None,
                "手动编辑",
                1020,
            )
            .await
            .unwrap();
        assert_eq!(edited.offset_ms, 500);

        // 4. User explicitly adopts an online candidate from preview -> archives previous local version,
        // keeps lyrics_user_drafts intact, and allows restoring revision history.
        let adopted = db
            .apply_selected_lyrics(
                &LyricsEntry {
                    track_key: key.into(),
                    source: "bili_cc".into(),
                    format: "lrc".into(),
                    content: "[00:05.00]B站CC字幕".into(),
                    offset_ms: 0,
                    updated_at: 1030,
                },
                "采用在线候选",
            )
            .await
            .unwrap();
        assert_eq!(adopted.source, "bili_cc");

        // Independent user draft is still intact!
        let draft = db.get_user_lyrics_draft(key).await.unwrap().unwrap();
        assert!(draft.content.contains("修订"));
        assert_eq!(draft.offset_ms, 500);

        // Revision history contains the previous local version with +500ms offset.
        let revs = db.list_lyrics_revisions(key).await.unwrap();
        assert!(revs.len() >= 2);
        let local_rev = revs
            .iter()
            .find(|r| r.source == "local" && r.content.contains("修订"))
            .expect("expected local revision in history");
        assert_eq!(local_rev.offset_ms, 500);

        // Restoring the revision brings back both content and +500ms offset.
        let restored = db
            .restore_lyrics_revision(key, local_rev.id, 1040)
            .await
            .unwrap();
        assert_eq!(restored.source, "local");
        assert_eq!(restored.offset_ms, 500);
        assert!(restored.content.contains("修订"));

        // 5. Legacy `local` entry stored only in `lyrics_cache` (pre-P02 DB) is preserved on empty refresh.
        let legacy_key = "BV1LEGACY:2002";
        db.upsert_lyrics(&LyricsEntry {
            track_key: legacy_key.into(),
            source: "local".into(),
            format: "lrc".into(),
            content: "[00:01.00]旧版手写歌词".into(),
            offset_ms: 500,
            updated_at: 500,
        })
        .await
        .unwrap();
        let kept = db
            .upsert_online_lyrics_safe(&LyricsEntry {
                track_key: legacy_key.into(),
                source: "none".into(),
                format: "plain".into(),
                content: String::new(),
                offset_ms: 0,
                updated_at: 1050,
            })
            .await
            .unwrap();
        assert_eq!(kept.source, "local");
        assert_eq!(kept.offset_ms, 500);
        assert_eq!(kept.content, "[00:01.00]旧版手写歌词");
    }

    #[tokio::test]
    async fn p07_concurrent_appends_atomic_import_rollback_and_5000_batch_remove() {
        let db = Database::open_in_memory().await.unwrap();
        let pl = db
            .create_local_playlist("pl-p07", "Concurrent", "", 100)
            .await
            .unwrap();

        // 1. Two concurrent appends with identical client positions MUST NOT overwrite each other!
        let batch_a = vec![
            LocalPlaylistItem {
                item_id: String::new(),
                playlist_id: pl.id.clone(),
                bvid: "BV1CONC_A1".into(),
                cid: 1,
                segment_id: None,
                custom_title: Some("A1".into()),
                custom_artist: None,
                custom_album: None,
                custom_cover_hash: None,
                tags: Vec::new(),
                position: 0,
                added_at: 101,
            },
            LocalPlaylistItem {
                item_id: String::new(),
                playlist_id: pl.id.clone(),
                bvid: "BV1CONC_A2".into(),
                cid: 2,
                segment_id: None,
                custom_title: Some("A2".into()),
                custom_artist: None,
                custom_album: None,
                custom_cover_hash: None,
                tags: Vec::new(),
                position: 1,
                added_at: 101,
            },
        ];
        let batch_b = vec![
            LocalPlaylistItem {
                item_id: String::new(),
                playlist_id: pl.id.clone(),
                bvid: "BV1CONC_B1".into(),
                cid: 3,
                segment_id: None,
                custom_title: Some("B1".into()),
                custom_artist: None,
                custom_album: None,
                custom_cover_hash: None,
                tags: Vec::new(),
                position: 0,
                added_at: 102,
            },
            LocalPlaylistItem {
                item_id: String::new(),
                playlist_id: pl.id.clone(),
                bvid: "BV1CONC_B2".into(),
                cid: 4,
                segment_id: None,
                custom_title: Some("B2".into()),
                custom_artist: None,
                custom_album: None,
                custom_cover_hash: None,
                tags: Vec::new(),
                position: 1,
                added_at: 102,
            },
        ];

        let (r1, r2) = tokio::join!(
            db.append_local_playlist_items_tx(&pl.id, &batch_a, false, 101),
            db.append_local_playlist_items_tx(&pl.id, &batch_b, false, 102),
        );
        assert_eq!(r1.unwrap(), 2);
        assert_eq!(r2.unwrap(), 2);

        let all = db.get_local_playlist_items(&pl.id).await.unwrap();
        assert_eq!(all.len(), 4);
        let positions: Vec<i64> = all.iter().map(|i| i.position).collect();
        assert_eq!(positions, vec![0, 1, 2, 3]);

        // 2. Atomic import failure mid-transaction (missing target playlist) rolls back tracks & default library!
        let mk_import = |bvid: &str, cid: i64| ImportPlaylistItem {
            item_id: None,
            track: Track {
                bvid: bvid.into(),
                aid: cid,
                title: format!("Title {bvid}"),
                owner_mid: 1,
                owner_name: "UP".into(),
                cover_url: String::new(),
                cover_hash: None,
                duration_sec: 180,
                page_count: 1,
                is_invalid: false,
                palette: None,
                updated_at: 200,
            },
            cid,
            segment_id: None,
            custom_title: None,
            custom_artist: None,
            custom_album: None,
            custom_cover_hash: None,
            tags: Vec::new(),
        };

        let failed = db
            .import_playlist_items_atomic(
                Some("nonexistent_playlist"),
                None,
                None,
                &[mk_import("BV1ROLLBACK", 99)],
                true,
                200,
            )
            .await;
        assert!(failed.is_err());
        // Track was rolled back from `tracks` table!
        let count_rolled_back: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tracks WHERE bvid = 'BV1ROLLBACK'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(count_rolled_back, 0);

        // 3. Successful atomic import updates both target playlist AND default_library with dedup.
        let imported_pl = db
            .import_playlist_items_atomic(
                Some(&pl.id),
                None,
                None,
                &[
                    mk_import("BV1IMP1", 10),
                    mk_import("BV1IMP1", 10),
                    mk_import("BV1IMP2", 20),
                ],
                true,
                210,
            )
            .await
            .unwrap();
        assert_eq!(imported_pl.item_count, 6); // 4 existing + 2 deduplicated
        let def_items = db
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap();
        assert_eq!(def_items.len(), 2);

        // 4. 5,000-track playlist: batch remove 500 scattered items in ONE single repack + undo restore!
        let big_pl = db
            .create_local_playlist("pl-5000", "Big5000", "", 300)
            .await
            .unwrap();
        let big_items: Vec<LocalPlaylistItem> = (0..5000i64)
            .map(|i| LocalPlaylistItem {
                item_id: String::new(),
                playlist_id: big_pl.id.clone(),
                bvid: format!("BV1BIG{i:05}"),
                cid: i + 1,
                segment_id: None,
                custom_title: Some(format!("Song #{i}")),
                custom_artist: None,
                custom_album: None,
                custom_cover_hash: None,
                tags: Vec::new(),
                position: i,
                added_at: 300,
            })
            .collect();
        db.append_local_playlist_items_tx(&big_pl.id, &big_items, false, 300)
            .await
            .unwrap();

        let to_remove: Vec<i64> = (0..500).map(|k| k * 10).collect();
        let removed = db
            .remove_local_playlist_items_batch(&big_pl.id, &to_remove, 310)
            .await
            .unwrap();
        assert_eq!(removed.len(), 500);
        assert_eq!(removed[0].position, 0);
        assert_eq!(removed[1].position, 10);
        assert_eq!(removed[499].position, 4990);

        let survivors = db.get_local_playlist_items(&big_pl.id).await.unwrap();
        assert_eq!(survivors.len(), 4500);
        assert_eq!(survivors[0].position, 0);
        assert_eq!(survivors[0].track.bvid, "BV1BIG00001");
        assert_eq!(survivors[4499].position, 4499);
        assert_eq!(survivors[4499].track.bvid, "BV1BIG04999");

        // Undo restores all 500 items back to their original positions.
        db.restore_local_playlist_items(&big_pl.id, &removed, 320)
            .await
            .unwrap();
        let restored = db.get_local_playlist_items(&big_pl.id).await.unwrap();
        assert_eq!(restored.len(), 5000);
        assert_eq!(restored[0].track.bvid, "BV1BIG00000");
        assert_eq!(restored[10].track.bvid, "BV1BIG00010");
        assert_eq!(restored[4990].track.bvid, "BV1BIG04990");
    }

    #[tokio::test]
    async fn a02_settings_skip_on_error_roundtrip_and_legacy_default() {
        let db = Database::open_in_memory().await.unwrap();

        // Simulate legacy 0.1.0 settings JSON without `skip_on_error` field -> defaults cleanly to false.
        let legacy_json = r#"{
            "quality_pref": "auto_max",
            "audio_cache_limit_bytes": 2147483648,
            "cover_cache_limit_bytes": 524288000,
            "close_to_tray": true,
            "crossfade_secs": 0.0,
            "loudness_norm": false,
            "volume": 0.85,
            "eq": {"enabled": false, "preamp_db": 0.0, "bands": []}
        }"#;
        sqlx::query(
            "INSERT INTO app_settings (key, value_json, updated_at) VALUES ('app_settings', ?1, 1)",
        )
        .bind(legacy_json)
        .execute(db.pool())
        .await
        .unwrap();
        let loaded_legacy = db.get_settings().await.unwrap();
        assert!(!loaded_legacy.skip_on_error);

        // Save skip_on_error = true and verify round-trip persistence.
        let mut updated = loaded_legacy;
        updated.skip_on_error = true;
        db.save_settings(&updated, 2).await.unwrap();
        let reread = db.get_settings().await.unwrap();
        assert!(reread.skip_on_error);
    }

    #[tokio::test]
    async fn a03_a04_loudness_cache_and_device_settings_roundtrip() {
        let db = Database::open_in_memory().await.unwrap();
        let mut settings = db.get_settings().await.unwrap();
        assert_eq!(settings.loudness_target_lufs, -14.0);
        assert_eq!(settings.loudness_mode, sonora_shared::LoudnessMode::Track);
        assert_eq!(settings.output_device_name, None);

        settings.loudness_norm = true;
        settings.loudness_target_lufs = -16.0;
        settings.loudness_mode = sonora_shared::LoudnessMode::Album;
        settings.output_device_name = Some("Studio Headphones (WASAPI)".into());
        db.save_settings(&settings, 10).await.unwrap();

        let reread = db.get_settings().await.unwrap();
        assert!(reread.loudness_norm);
        assert_eq!(reread.loudness_target_lufs, -16.0);
        assert_eq!(reread.loudness_mode, sonora_shared::LoudnessMode::Album);
        assert_eq!(
            reread.output_device_name.as_deref(),
            Some("Studio Headphones (WASAPI)")
        );

        let info1 = TrackLoudnessInfo {
            track_key: "BV1ALBUM:101".into(),
            album_key: "BV1ALBUM".into(),
            integrated_lufs: Some(-18.5),
            true_peak_dbtp: -1.2,
            true_peak_linear: 0.871,
            loudness_range_lu: 7.4,
            block_histogram_json: "[[515,40]]".into(),
            updated_at: 100,
        };
        let info2 = TrackLoudnessInfo {
            track_key: "BV1ALBUM:102".into(),
            album_key: "BV1ALBUM".into(),
            integrated_lufs: Some(-24.0),
            true_peak_dbtp: -5.0,
            true_peak_linear: 0.562,
            loudness_range_lu: 5.1,
            block_histogram_json: "[[460,40]]".into(),
            updated_at: 101,
        };
        db.upsert_track_loudness(&info1).await.unwrap();
        db.upsert_track_loudness(&info2).await.unwrap();

        let got = db
            .get_track_loudness("BV1ALBUM:101")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.integrated_lufs, Some(-18.5));
        assert_eq!(got.album_key, "BV1ALBUM");

        let album = db.list_album_loudness("BV1ALBUM").await.unwrap();
        assert_eq!(album.len(), 2);
        assert_eq!(album[0].track_key, "BV1ALBUM:101");
        assert_eq!(album[1].track_key, "BV1ALBUM:102");
    }

    #[cfg(windows)]
    #[test]
    fn r04_restore_retries_transient_locks_and_rolls_back_on_persistent_locks() {
        use std::fs;
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(generate_stable_item_id());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("sonora.db");
        let wal = dir.join("sonora.db-wal");
        let backup = dir.join("snapshot");
        fs::write(&path, b"original").unwrap();
        fs::write(&wal, b"pending").unwrap();
        fs::write(&backup, b"restored").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(replace_offline_database(&path, &backup).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read(&wal).unwrap(), b"pending");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(125));
            drop(lock);
        });
        replace_offline_database(&path, &backup).unwrap();
        release.join().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"restored");
        assert!(!wal.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn r04_disabled_update_and_v5_restore() {
        let dir = std::env::temp_dir().join(format!(
            "sonora_v5_{}_{}",
            std::process::id(),
            now_unix_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sonora.db");
        let db = Database::open(&path).await.unwrap();
        let prefs = UpdatePreferences {
            enabled: false,
            ..Default::default()
        };
        db.save_update_preferences(&prefs, 1234).await.unwrap();
        db.ensure_default_library(1234).await.unwrap();
        for sql in [
            "DROP TABLE offline_links",
            "DROP TABLE local_media",
            "DROP TABLE listening",
            "DROP TABLE replacement_undo",
            "DELETE FROM schema_migrations WHERE version>5",
            "PRAGMA user_version=5",
        ] {
            sqlx::query(sql).execute(&db.pool).await.unwrap();
        }
        db.close().await;
        let upgrade = Database::open(&path).await.unwrap();
        assert_eq!(
            upgrade.schema_version().await.unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            upgrade.get_update_preferences().await.unwrap(),
            UpdatePrefsLoad::Present(prefs.clone())
        );
        upgrade.close().await;
        let backup = std::fs::read_dir(dir.join("backups"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().contains("v5_to_v"))
            .unwrap();
        Database::restore_from_backup(&path, &backup).await.unwrap();
        let restored = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::new().filename(&path).read_only(true))
            .await
            .unwrap();
        let ver: i64 = sqlx::query_scalar("SELECT MAX(version) FROM schema_migrations")
            .fetch_one(&restored)
            .await
            .unwrap();
        assert_eq!(ver, 5);
        restored.close().await;
        let reopen = Database::open(&path).await.unwrap();
        assert_eq!(
            reopen.get_update_preferences().await.unwrap(),
            UpdatePrefsLoad::Present(prefs)
        );
        assert_eq!(reopen.list_local_playlists().await.unwrap().len(), 1);
        reopen.close().await;
        // sqlx's worker can briefly retain the WAL handle after pool shutdown on Windows.
        for attempt in 0..20 {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e)
                    if cfg!(windows)
                        && attempt < 19
                        && matches!(e.raw_os_error(), Some(5 | 32 | 145)) =>
                {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(e) => panic!("test cleanup failed: {e}"),
            }
        }
    }

    #[tokio::test]
    async fn l01_legacy_wal_upgrade_backup_repeat_startup_mid_failure_recovery_and_fk_check() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "sonora_l01_test_{}_{}",
            std::process::id(),
            now_unix_millis()
        ));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let db_path = tmp_dir.join("sonora.db");

        // 1. Create a realistic pre-L01 legacy WAL database (user_version = 0, no item_id, no resource_etag).
        {
            let opts = SqliteConnectOptions::new()
                .filename(&db_path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
                .foreign_keys(true);
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();

            let legacy_ddl = [
                "CREATE TABLE accounts (mid INTEGER PRIMARY KEY, uname TEXT NOT NULL, face_url TEXT NOT NULL, face_hash TEXT, vip_status INTEGER NOT NULL DEFAULT 0, vip_type INTEGER NOT NULL DEFAULT 0, vip_label TEXT NOT NULL DEFAULT '', updated_at INTEGER NOT NULL)",
                "CREATE TABLE tracks (bvid TEXT PRIMARY KEY, aid INTEGER NOT NULL, title TEXT NOT NULL, owner_mid INTEGER NOT NULL, owner_name TEXT NOT NULL, cover_url TEXT NOT NULL, cover_hash TEXT, duration_sec INTEGER NOT NULL, page_count INTEGER NOT NULL DEFAULT 1, is_invalid INTEGER NOT NULL DEFAULT 0, palette_json TEXT, updated_at INTEGER NOT NULL)",
                "CREATE TABLE track_parts (bvid TEXT NOT NULL REFERENCES tracks(bvid) ON DELETE CASCADE, cid INTEGER NOT NULL, page_num INTEGER NOT NULL, part_title TEXT NOT NULL, duration_sec INTEGER NOT NULL, PRIMARY KEY (bvid, cid))",
                "CREATE TABLE local_playlists (id TEXT PRIMARY KEY, title TEXT NOT NULL, description TEXT NOT NULL DEFAULT '', cover_hash TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)",
                "CREATE TABLE local_playlist_items (playlist_id TEXT NOT NULL REFERENCES local_playlists(id) ON DELETE CASCADE, bvid TEXT NOT NULL, cid INTEGER NOT NULL, custom_title TEXT, position INTEGER NOT NULL, added_at INTEGER NOT NULL, PRIMARY KEY (playlist_id, position))",
                "CREATE TABLE play_history (id INTEGER PRIMARY KEY AUTOINCREMENT, bvid TEXT NOT NULL, cid INTEGER NOT NULL, title TEXT NOT NULL, owner_name TEXT NOT NULL, cover_hash TEXT, played_at INTEGER NOT NULL)",
                "CREATE TABLE audio_cache_entries (cache_key TEXT PRIMARY KEY, file_path TEXT NOT NULL, total_bytes INTEGER NOT NULL, cached_bytes INTEGER NOT NULL, chunk_bitmap BLOB NOT NULL, last_access_at INTEGER NOT NULL)",
            ];
            for sql in legacy_ddl {
                sqlx::query(sql).execute(&pool).await.unwrap();
            }

            sqlx::query("INSERT INTO tracks VALUES ('BV1LEG00001', 1001, 'Legacy Song', 77, 'LegacyUP', '', NULL, 240, 2, 0, NULL, 100)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO track_parts VALUES ('BV1LEG00001', 111, 1, 'Part 1', 120), ('BV1LEG00001', 222, 2, 'Part 2', 120)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO local_playlists VALUES ('default_library', '自建曲库', '', NULL, 100, 100)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO local_playlist_items VALUES ('default_library', 'BV1LEG00001', 111, 'P1 Custom', 0, 101), ('default_library', 'BV1LEG00001', 222, 'P2 Custom', 1, 102)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO play_history (bvid, cid, title, owner_name, cover_hash, played_at) VALUES ('BV1LEG00001', 111, 'Legacy Song', 'LegacyUP', NULL, 200), ('BV1LEG00001', 111, 'Legacy Song', 'LegacyUP', NULL, 205), ('BV1LEG00001', 222, 'Legacy Song', 'LegacyUP', NULL, 210)")
                .execute(&pool)
                .await
                .unwrap();

            // Disable automatic checkpoint so WAL contains active frames before upgrade backup.
            sqlx::query("PRAGMA wal_autocheckpoint = 0")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO local_playlist_items VALUES ('default_library', 'BV1LEG00001', 0, 'WAL Only Entry', 2, 103)")
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }

        // 2. Simulate a mid-migration failure during V2 (after creating temp table and copying rows).
        let fail_res = Database::open_internal(&db_path, Some(2)).await;
        assert!(fail_res.is_err(), "expected injected V2 failure");

        // Pre-upgrade WAL-consistent backup MUST exist and pass integrity_check with all 3 rows (including WAL entry)!
        let backup_dir = Database::backup_dir_for(&db_path);
        let backups: Vec<PathBuf> = std::fs::read_dir(&backup_dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".bak.sqlite"))
            .collect();
        assert_eq!(backups.len(), 1, "expected exactly 1 pre-upgrade backup");
        Database::verify_sqlite_file_integrity(&backups[0])
            .await
            .expect("pre-upgrade backup integrity check must pass");

        // Verify backup captured the WAL-only row too!
        {
            let bak_pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(
                    SqliteConnectOptions::new()
                        .filename(&backups[0])
                        .read_only(true),
                )
                .await
                .unwrap();
            let bak_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_playlist_items")
                .fetch_one(&bak_pool)
                .await
                .unwrap();
            let bak_ver: i64 = sqlx::query_scalar("PRAGMA user_version")
                .fetch_one(&bak_pool)
                .await
                .unwrap();
            assert_eq!(bak_count, 3);
            assert_eq!(bak_ver, 0);
            bak_pool.close().await;
        }

        // Verify live DB rolled back V2 cleanly (still at V1, no leftover `local_playlist_items_v2`, original 3 rows intact).
        {
            let check_pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(
                    SqliteConnectOptions::new()
                        .filename(&db_path)
                        .read_only(true),
                )
                .await
                .unwrap();
            let ver: i64 = sqlx::query_scalar("PRAGMA user_version")
                .fetch_one(&check_pool)
                .await
                .unwrap();
            assert_eq!(ver, 1);
            let leftover: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'local_playlist_items_v2'",
            )
            .fetch_one(&check_pool)
            .await
            .unwrap();
            assert_eq!(leftover, 0);
            let live_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_playlist_items")
                .fetch_one(&check_pool)
                .await
                .unwrap();
            assert_eq!(live_count, 3);
            check_pool.close().await;
        }

        // 3. Test restoring from the pre-upgrade backup brings the DB back to V0 cleanly.
        Database::restore_from_backup(&db_path, &backups[0])
            .await
            .unwrap();
        {
            let restored_pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(
                    SqliteConnectOptions::new()
                        .filename(&db_path)
                        .read_only(true),
                )
                .await
                .unwrap();
            let ver: i64 = sqlx::query_scalar("PRAGMA user_version")
                .fetch_one(&restored_pool)
                .await
                .unwrap();
            assert_eq!(ver, 0);
            restored_pool.close().await;
        }

        // 4. Perform clean full upgrade V0 -> V3 and verify schema, stable IDs, bvid:cid lookup, play stats backfill, and FK check.
        let db = Database::open(&db_path).await.unwrap();
        assert_eq!(db.schema_version().await.unwrap(), CURRENT_SCHEMA_VERSION);
        let migs = db.list_schema_migrations().await.unwrap();
        assert_eq!(migs.len(), CURRENT_SCHEMA_VERSION as usize);
        assert_eq!(migs[0].version, 1);
        assert_eq!(migs[1].version, 2);
        assert_eq!(migs[2].version, 3);
        assert_eq!(migs[3].version, 4);
        db.check_foreign_keys().await.unwrap();

        let items = db
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap();
        assert_eq!(items.len(), 3);
        let original_ids: Vec<String> = items.iter().map(|i| i.item_id.clone()).collect();
        for id in &original_ids {
            assert!(id.starts_with("pli_"), "expected stable pli_ ID, got {id}");
        }
        assert_ne!(original_ids[0], original_ids[1]);
        assert_ne!(original_ids[1], original_ids[2]);

        // Legacy `bvid:cid` lookup still locates migrated records.
        let found_p2 = db
            .find_local_playlist_items_by_bvid_cid("BV1LEG00001", 222)
            .await
            .unwrap();
        assert_eq!(found_p2.len(), 1);
        assert_eq!(found_p2[0].item_id, original_ids[1]);

        // Multiple virtual segments on the SAME `(bvid, cid)` coexist with distinct stable IDs.
        let added_virtual = db
            .append_local_playlist_items_tx(
                DEFAULT_LIBRARY_ID,
                &[
                    LocalPlaylistItem {
                        item_id: String::new(),
                        playlist_id: DEFAULT_LIBRARY_ID.into(),
                        bvid: "BV1LEG00001".into(),
                        cid: 111,
                        segment_id: Some("seg_chorus_1".into()),
                        custom_title: Some("Chorus Cut 1".into()),
                        custom_artist: None,
                        custom_album: None,
                        custom_cover_hash: None,
                        tags: vec!["Live".into()],
                        position: 0,
                        added_at: 300,
                    },
                    LocalPlaylistItem {
                        item_id: String::new(),
                        playlist_id: DEFAULT_LIBRARY_ID.into(),
                        bvid: "BV1LEG00001".into(),
                        cid: 111,
                        segment_id: Some("seg_chorus_2".into()),
                        custom_title: Some("Chorus Cut 2".into()),
                        custom_artist: None,
                        custom_album: None,
                        custom_cover_hash: None,
                        tags: vec!["Live".into()],
                        position: 1,
                        added_at: 301,
                    },
                ],
                true,
                301,
            )
            .await
            .unwrap();
        assert_eq!(added_virtual, 2);

        // Reorder and batch remove by stable ID preserve surviving stable IDs!
        let before_reorder = db
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap();
        assert_eq!(before_reorder.len(), 5);
        db.reorder_local_playlist_items(DEFAULT_LIBRARY_ID, &[2, 0, 1, 3, 4])
            .await
            .unwrap();
        let after_reorder = db
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap();
        assert_eq!(after_reorder[0].item_id, original_ids[2]);
        assert_eq!(after_reorder[1].item_id, original_ids[0]);
        assert_eq!(after_reorder[2].item_id, original_ids[1]);

        let removed = db
            .remove_local_playlist_items_by_ids(DEFAULT_LIBRARY_ID, &[original_ids[1].clone()], 400)
            .await
            .unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].item_id, original_ids[1]);
        db.restore_local_playlist_items(DEFAULT_LIBRARY_ID, &removed, 405)
            .await
            .unwrap();
        let restored_item = db
            .get_local_playlist_item_by_id(&original_ids[1])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored_item.bvid, "BV1LEG00001");
        assert_eq!(restored_item.cid, 222);

        // Play stats backfilled from legacy play_history: cid=111 -> 2, cid=222 -> 1, cid=0 -> 3.
        let stats_search = db
            .search_local_library(&LocalLibrarySearchQuery {
                playlist_id: Some(DEFAULT_LIBRARY_ID.into()),
                sort_by: LocalLibrarySortBy::PlayCountDesc,
                page: 1,
                page_size: 10,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(stats_search.items[0].cid, 0);
        assert_eq!(stats_search.items[0].play_count, 3);

        let backup_count_before_restart = std::fs::read_dir(&backup_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().to_string_lossy().ends_with(".bak.sqlite"))
            .count();
        db.close().await;

        // 5. Repeated startup is idempotent: no new backup created, version stays CURRENT_SCHEMA_VERSION, stable IDs unchanged.
        let db2 = Database::open(&db_path).await.unwrap();
        assert_eq!(db2.schema_version().await.unwrap(), CURRENT_SCHEMA_VERSION);
        let backup_count_after_restart = std::fs::read_dir(&backup_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().to_string_lossy().ends_with(".bak.sqlite"))
            .count();
        assert_eq!(backup_count_before_restart, backup_count_after_restart);
        let items_after_restart = db2
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap();
        assert!(items_after_restart
            .iter()
            .any(|i| i.item_id == original_ids[0]));
        assert!(items_after_restart
            .iter()
            .any(|i| i.item_id == original_ids[1]));

        // 6. Verify `check_foreign_keys` detects broken FK integrity.
        let mut raw_conn = db2.pool().acquire().await.unwrap();
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut *raw_conn)
            .await
            .unwrap();
        sqlx::query("INSERT INTO track_parts (bvid, cid, page_num, part_title, duration_sec) VALUES ('BV_ORPHAN_FK', 999, 1, 'Orphan', 10)")
            .execute(&mut *raw_conn)
            .await
            .unwrap();
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&mut *raw_conn)
            .await
            .unwrap();
        drop(raw_conn);
        assert!(
            db2.check_foreign_keys().await.is_err(),
            "foreign_key_check must fail when orphan child row exists"
        );
        db2.close().await;

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn l03_local_library_search_filters_sorting_and_10k_benchmark() {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(1000).await.unwrap();
        db.create_local_playlist("pl-acg", "ACG 精选", "", 1000)
            .await
            .unwrap();

        // Insert rich targeted test tracks + parts + metadata + play counts.
        let tracks = vec![
            Track {
                bvid: "BV1L03ALPHA".into(),
                aid: 1,
                title: "夜曲 Nocturne Official MV".into(),
                owner_mid: 10,
                owner_name: "AlphaMusic".into(),
                cover_url: String::new(),
                cover_hash: None,
                duration_sec: 225,
                page_count: 2,
                is_invalid: false,
                palette: None,
                updated_at: 1000,
            },
            Track {
                bvid: "BV1L03BETA0".into(),
                aid: 2,
                title: "晴天 钢琴翻弹".into(),
                owner_mid: 20,
                owner_name: "ZetaPiano".into(),
                cover_url: String::new(),
                cover_hash: None,
                duration_sec: 260,
                page_count: 1,
                is_invalid: false,
                palette: None,
                updated_at: 1000,
            },
            Track {
                bvid: "BV1L03GAMMA".into(),
                aid: 3,
                title: "Aimer Live Concert".into(),
                owner_mid: 30,
                owner_name: "MidChannel".into(),
                cover_url: String::new(),
                cover_hash: None,
                duration_sec: 310,
                page_count: 2,
                is_invalid: false,
                palette: None,
                updated_at: 1000,
            },
        ];
        db.upsert_tracks_batch(&tracks).await.unwrap();
        db.replace_track_parts(
            "BV1L03ALPHA",
            &[
                TrackPart {
                    bvid: "BV1L03ALPHA".into(),
                    cid: 101,
                    page_num: 1,
                    part_title: "原版 Studio".into(),
                    duration_sec: 225,
                },
                TrackPart {
                    bvid: "BV1L03ALPHA".into(),
                    cid: 102,
                    page_num: 2,
                    part_title: "纯钢琴伴奏".into(),
                    duration_sec: 220,
                },
            ],
        )
        .await
        .unwrap();
        db.replace_track_parts(
            "BV1L03GAMMA",
            &[
                TrackPart {
                    bvid: "BV1L03GAMMA".into(),
                    cid: 301,
                    page_num: 1,
                    part_title: "Ref:rain".into(),
                    duration_sec: 250,
                },
                TrackPart {
                    bvid: "BV1L03GAMMA".into(),
                    cid: 302,
                    page_num: 2,
                    part_title: "Brave Shine".into(),
                    duration_sec: 240,
                },
            ],
        )
        .await
        .unwrap();

        db.append_local_playlist_items_tx(
            DEFAULT_LIBRARY_ID,
            &[
                LocalPlaylistItem {
                    item_id: String::new(),
                    playlist_id: DEFAULT_LIBRARY_ID.into(),
                    bvid: "BV1L03ALPHA".into(),
                    cid: 102,
                    segment_id: None,
                    custom_title: Some("夜曲 (伴奏版)".into()),
                    custom_artist: Some("周杰伦".into()),
                    custom_album: Some("十一月的萧邦".into()),
                    custom_cover_hash: None,
                    tags: vec!["华语".into(), "钢琴".into(), "晚安".into()],
                    position: 0,
                    added_at: 2000,
                },
                LocalPlaylistItem {
                    item_id: String::new(),
                    playlist_id: DEFAULT_LIBRARY_ID.into(),
                    bvid: "BV1L03BETA0".into(),
                    cid: 0,
                    segment_id: None,
                    custom_title: None,
                    custom_artist: Some("周杰伦".into()),
                    custom_album: Some("叶惠美".into()),
                    custom_cover_hash: None,
                    tags: vec!["华语".into(), "纯音乐".into()],
                    position: 1,
                    added_at: 3000,
                },
            ],
            false,
            3000,
        )
        .await
        .unwrap();

        db.append_local_playlist_items_tx(
            "pl-acg",
            &[LocalPlaylistItem {
                item_id: String::new(),
                playlist_id: "pl-acg".into(),
                bvid: "BV1L03GAMMA".into(),
                cid: 302,
                segment_id: None,
                custom_title: Some("Brave Shine Live".into()),
                custom_artist: Some("Aimer".into()),
                custom_album: Some("DAWN".into()),
                custom_cover_hash: None,
                tags: vec!["ACG".into(), "Live".into()],
                position: 0,
                added_at: 1000,
            }],
            false,
            1000,
        )
        .await
        .unwrap();

        // Record play counts: BV1L03GAMMA:302 = 5, BV1L03ALPHA:102 = 2, BV1L03BETA0:0 = 1.
        for i in 0..5 {
            db.add_play_history(
                "BV1L03GAMMA",
                302,
                "Brave Shine",
                "MidChannel",
                None,
                4000 + i,
            )
            .await
            .unwrap();
        }
        for i in 0..2 {
            db.add_play_history("BV1L03ALPHA", 102, "夜曲", "AlphaMusic", None, 4100 + i)
                .await
                .unwrap();
        }
        db.add_play_history("BV1L03BETA0", 201, "晴天", "ZetaPiano", None, 4200)
            .await
            .unwrap();

        // 1. Search by artist + album + tag + part combined!
        let combined = db
            .search_local_library(&LocalLibrarySearchQuery {
                query: "up:AlphaMusic tag:钢琴".into(),
                artist: Some("周杰伦".into()),
                album: Some("萧邦".into()),
                part: Some("P2".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(combined.total, 1);
        assert_eq!(combined.items[0].track.bvid, "BV1L03ALPHA");
        assert_eq!(combined.items[0].cid, 102);
        assert_eq!(combined.items[0].part_title.as_deref(), Some("纯钢琴伴奏"));
        assert_eq!(combined.items[0].play_count, 2);

        // 2. Search by part title & inline syntax (`album:DAWN part:Brave`)
        let by_part = db
            .search_local_library(&LocalLibrarySearchQuery {
                query: "album:DAWN part:Brave".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(by_part.total, 1);
        assert_eq!(by_part.items[0].playlist_id, "pl-acg");
        assert_eq!(by_part.items[0].play_count, 5);

        // 3. Sorting verification: AddedAtDesc, PlayCountDesc, OwnerNameAsc
        let by_added = db
            .search_local_library(&LocalLibrarySearchQuery {
                sort_by: LocalLibrarySortBy::AddedAtDesc,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            by_added
                .items
                .iter()
                .map(|h| h.track.bvid.as_str())
                .collect::<Vec<_>>(),
            vec!["BV1L03BETA0", "BV1L03ALPHA", "BV1L03GAMMA"]
        );

        let by_plays = db
            .search_local_library(&LocalLibrarySearchQuery {
                sort_by: LocalLibrarySortBy::PlayCountDesc,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            by_plays
                .items
                .iter()
                .map(|h| h.track.bvid.as_str())
                .collect::<Vec<_>>(),
            vec!["BV1L03GAMMA", "BV1L03ALPHA", "BV1L03BETA0"]
        );

        let by_owner = db
            .search_local_library(&LocalLibrarySearchQuery {
                sort_by: LocalLibrarySortBy::OwnerNameAsc,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            by_owner
                .items
                .iter()
                .map(|h| h.track.owner_name.as_str())
                .collect::<Vec<_>>(),
            vec!["AlphaMusic", "MidChannel", "ZetaPiano"]
        );

        // 4. 10,000-track local library benchmark!
        let bench_pl = db
            .create_local_playlist("pl-bench-10k", "万首基准曲库", "", 5000)
            .await
            .unwrap();
        let mut tx = db.pool().begin().await.unwrap();
        let import_start = std::time::Instant::now();
        let genres = [
            "ACG", "Rock", "Jazz", "Piano", "OST", "Live", "Vocaloid", "Synth",
        ];
        let albums = ["Album-A", "Album-B", "Album-C", "Album-D", "Midnight-OST"];
        for i in 0..10_000i64 {
            let bvid = format!("BV1BNCH{i:05}");
            let owner = format!("Creator_{:03}", i % 200);
            let title = if i % 500 == 0 {
                format!("星海交响曲 Symphony #{i}")
            } else {
                format!("Library Track #{i} Melody")
            };
            sqlx::query(
                "INSERT INTO tracks (bvid, aid, title, owner_mid, owner_name, cover_url, cover_hash, duration_sec, page_count, is_invalid, palette_json, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, '', NULL, 210, 2, 0, NULL, ?6)",
            )
            .bind(&bvid)
            .bind(10_000 + i)
            .bind(&title)
            .bind(i % 200)
            .bind(&owner)
            .bind(5000 + i)
            .execute(&mut *tx)
            .await
            .unwrap();

            let cid = 100_000 + i;
            if i % 5 == 0 {
                sqlx::query("INSERT INTO track_parts (bvid, cid, page_num, part_title, duration_sec) VALUES (?1, ?2, 2, ?3, 210)")
                    .bind(&bvid)
                    .bind(cid)
                    .bind(if i % 500 == 0 { "钢琴独奏版" } else { "Studio Part" })
                    .execute(&mut *tx)
                    .await
                    .unwrap();
            }

            let tag1 = genres[(i as usize) % genres.len()];
            let tag2 = genres[((i as usize) / 7) % genres.len()];
            let tags_json = format!(r#"["{tag1}","{tag2}"]"#);
            let album = albums[(i as usize) % albums.len()];
            let artist = format!("Artist_{:02}", i % 50);

            sqlx::query(
                "INSERT INTO local_playlist_items (item_id, playlist_id, bvid, cid, segment_id, custom_title, custom_artist, custom_album, tags_json, position, added_at) VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(format!("pli_bench_{i:05}"))
            .bind(&bench_pl.id)
            .bind(&bvid)
            .bind(cid)
            .bind(&artist)
            .bind(album)
            .bind(&tags_json)
            .bind(i)
            .bind(10_000 + i)
            .execute(&mut *tx)
            .await
            .unwrap();

            if i % 3 == 0 {
                sqlx::query("INSERT INTO track_play_stats (bvid, cid, play_count, last_played_at) VALUES (?1, ?2, ?3, ?4)")
                    .bind(&bvid)
                    .bind(cid)
                    .bind((i % 100) + 1)
                    .bind(20_000 + i)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
            }
        }
        tx.commit().await.unwrap();

        eprintln!("10k fixture transaction: {:?}", import_start.elapsed());
        let bench_queries: [(&str, LocalLibrarySearchQuery); 4] = [
            (
                "keyword_title_10k",
                LocalLibrarySearchQuery {
                    playlist_id: Some(bench_pl.id.clone()),
                    query: "星海交响曲".into(),
                    sort_by: LocalLibrarySortBy::PlayCountDesc,
                    page: 1,
                    page_size: 20,
                    ..Default::default()
                },
            ),
            (
                "combined_filters_10k",
                LocalLibrarySearchQuery {
                    playlist_id: Some(bench_pl.id.clone()),
                    query: "星海".into(),
                    tag: Some("ACG".into()),
                    album: Some("Album-A".into()),
                    part: Some("钢琴独奏版".into()),
                    sort_by: LocalLibrarySortBy::AddedAtDesc,
                    page: 1,
                    page_size: 20,
                    ..Default::default()
                },
            ),
            (
                "sort_play_count_10k",
                LocalLibrarySearchQuery {
                    playlist_id: Some(bench_pl.id.clone()),
                    sort_by: LocalLibrarySortBy::PlayCountDesc,
                    page: 1,
                    page_size: 24,
                    ..Default::default()
                },
            ),
            (
                "sort_owner_name_10k",
                LocalLibrarySearchQuery {
                    playlist_id: Some(bench_pl.id.clone()),
                    sort_by: LocalLibrarySortBy::OwnerNameAsc,
                    page: 1,
                    page_size: 24,
                    ..Default::default()
                },
            ),
        ];

        for (label, q) in &bench_queries {
            let mut samples_us = Vec::with_capacity(20);
            let mut last_total = 0u64;
            for _ in 0..20 {
                let t0 = Instant::now();
                let res = db.search_local_library(q).await.unwrap();
                samples_us.push(t0.elapsed().as_micros());
                last_total = res.total;
                assert!(!res.items.is_empty(), "{label} should return hits");
            }
            samples_us.sort_unstable();
            let median_ms = samples_us[(samples_us.len() - 1) / 2] as f64 / 1000.0;
            let p95_ms = samples_us[(samples_us.len() * 95).div_ceil(100) - 1] as f64 / 1000.0;
            println!(
                "[L03 10k bench] {label}: hits={last_total}, median={median_ms:.2}ms, p95={p95_ms:.2}ms"
            );
            assert!(
                median_ms < 500.0,
                "{label} exceeded generous debug latency ceiling: {median_ms:.2}ms"
            );
        }
    }

    #[tokio::test]
    async fn l04_local_favorites_account_isolation_and_incremental_sync_conflicts() {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(100).await.unwrap();
        let pl = db
            .create_local_playlist("pl_sync_test", "Sync Playlist", "", 100)
            .await
            .unwrap();

        // 1. Local favorites persist independently of login/accounts.
        assert!(!db.is_local_favorited("BV1LOCFAV001").await.unwrap());
        db.set_local_favorite("BV1LOCFAV001", 101, 555, true, 100)
            .await
            .unwrap();
        assert!(db.is_local_favorited("BV1LOCFAV001").await.unwrap());
        assert_eq!(
            db.list_local_favorite_bvids().await.unwrap(),
            vec!["BV1LOCFAV001".to_string()]
        );

        // 2. Account isolation: Account A (mid=101) has a created default folder AND a collected
        //    folder created by another user (owner_mid=777). Switching to Account B (mid=202)
        //    MUST wipe ALL of Account A's remote folders & checkpoints (including owner_mid=777)
        //    while preserving local playlists and local favorites.
        let folders_a = vec![
            FavFolder {
                media_id: 1001,
                owner_mid: 101,
                account_mid: 101,
                kind: FolderKind::Created,
                title: "A 默认收藏夹".into(),
                intro: String::new(),
                cover_url: None,
                cover_hash: None,
                media_count: 2,
                is_private: false,
                is_default: true,
                sort_order: 0,
                synced_at: 100,
            },
            FavFolder {
                media_id: 1002,
                owner_mid: 777, // collected folder created by someone else!
                account_mid: 101,
                kind: FolderKind::Collected,
                title: "他人歌单".into(),
                intro: String::new(),
                cover_url: None,
                cover_hash: None,
                media_count: 5,
                is_private: false,
                is_default: false,
                sort_order: 1,
                synced_at: 100,
            },
        ];
        db.replace_fav_folders(101, &folders_a).await.unwrap();
        assert_eq!(db.list_fav_folders_for_account(101).await.unwrap().len(), 2);
        assert_eq!(
            db.get_default_fav_folder(101)
                .await
                .unwrap()
                .unwrap()
                .media_id,
            1001
        );

        let folders_b = vec![FavFolder {
            media_id: 2001,
            owner_mid: 202,
            account_mid: 202,
            kind: FolderKind::Created,
            title: "B 默认收藏夹".into(),
            intro: String::new(),
            cover_url: None,
            cover_hash: None,
            media_count: 1,
            is_private: false,
            is_default: true,
            sort_order: 0,
            synced_at: 200,
        }];
        db.replace_fav_folders(202, &folders_b).await.unwrap();
        db.clear_remote_state_for_other_accounts(202).await.unwrap();

        assert!(db
            .list_fav_folders_for_account(101)
            .await
            .unwrap()
            .is_empty());
        let all_remaining = db.list_fav_folders().await.unwrap();
        assert_eq!(all_remaining.len(), 1);
        assert_eq!(all_remaining[0].media_id, 2001);
        // Local favorite untouched!
        assert!(db.is_local_favorited("BV1LOCFAV001").await.unwrap());

        // 3. Incremental sync conflict preview & incomplete-pagination deletion protection.
        let make_track = |bvid: &str, title: &str, is_invalid: bool| Track {
            bvid: bvid.into(),
            aid: 100,
            title: title.into(),
            owner_mid: 1,
            owner_name: "UP".into(),
            cover_url: String::new(),
            cover_hash: None,
            duration_sec: 180,
            page_count: 1,
            is_invalid,
            palette: None,
            updated_at: 200,
        };

        db.upsert_track(&make_track("BV1KEEP00001", "Old Remote Title", false))
            .await
            .unwrap();
        db.upsert_track(&make_track(
            "BV1DROP00002",
            "Will Be Removed Remotely",
            false,
        ))
        .await
        .unwrap();
        db.append_local_playlist_items_tx(
            &pl.id,
            &[
                LocalPlaylistItem {
                    item_id: "pli_keep_stable".into(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1KEEP00001".into(),
                    cid: 11,
                    segment_id: None,
                    custom_title: Some("My Custom Title".into()),
                    custom_artist: Some("My Custom Artist".into()),
                    custom_album: Some("My Album".into()),
                    custom_cover_hash: None,
                    tags: vec!["OST".into()],
                    position: 0,
                    added_at: 200,
                },
                LocalPlaylistItem {
                    item_id: "pli_drop_stable".into(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1DROP00002".into(),
                    cid: 22,
                    segment_id: None,
                    custom_title: None,
                    custom_artist: None,
                    custom_album: None,
                    custom_cover_hash: None,
                    tags: Vec::new(),
                    position: 1,
                    added_at: 201,
                },
            ],
            true,
            201,
        )
        .await
        .unwrap();

        // Save an INCOMPLETE checkpoint (failed on page 2).
        let staged_page1 = vec![FolderTrackItem {
            track: make_track("BV1KEEP00001", "Updated Remote Title", false),
            position: 0,
            fav_time: 250,
        }];
        let cp_incomplete = FavSyncCheckpoint {
            account_mid: 202,
            media_id: 2001,
            kind: FolderKind::Created,
            target_playlist_id: Some(pl.id.clone()),
            last_completed_page: 1,
            has_more: true,
            staged_count: 1,
            status: FavSyncCheckpointStatus::Failed,
            last_error: Some("network timeout on page 2".into()),
            updated_at: 260,
        };
        db.save_fav_sync_checkpoint(&cp_incomplete, &staged_page1)
            .await
            .unwrap();

        let prev_inc = db
            .compute_fav_sync_preview(202, 2001, "B 默认收藏夹", FolderKind::Created, Some(&pl.id))
            .await
            .unwrap();
        assert!(!prev_inc.complete);
        assert!(
            prev_inc.remote_removed.is_empty(),
            "incomplete pagination MUST NOT propose deletions"
        );
        assert_eq!(prev_inc.metadata_conflicts.len(), 1);

        // Even if caller passes `remove_missing_from_playlist: true`, incomplete sync MUST NOT delete!
        let apply_inc = db
            .apply_fav_sync_preview(
                202,
                &FavSyncApplyOptions {
                    media_id: 2001,
                    target_playlist_id: Some(pl.id.clone()),
                    add_new: true,
                    remove_missing_from_playlist: true,
                    preserve_local_custom_fields: true,
                    skip_invalid_new: false,
                },
                265,
            )
            .await
            .unwrap();
        assert!(apply_inc.deletion_skipped_incomplete);
        assert_eq!(apply_inc.removed_count, 0);
        assert_eq!(db.get_local_playlist_items(&pl.id).await.unwrap().len(), 2);

        // Now complete pagination with page 2 adding `BV1NEW000003` while `BV1DROP00002` is genuinely absent.
        let staged_complete = vec![
            FolderTrackItem {
                track: make_track("BV1KEEP00001", "Updated Remote Title", false),
                position: 0,
                fav_time: 250,
            },
            FolderTrackItem {
                track: make_track("BV1NEW000003", "Brand New Track", false),
                position: 1,
                fav_time: 255,
            },
        ];
        let cp_complete = FavSyncCheckpoint {
            account_mid: 202,
            media_id: 2001,
            kind: FolderKind::Created,
            target_playlist_id: Some(pl.id.clone()),
            last_completed_page: 2,
            has_more: false,
            staged_count: 2,
            status: FavSyncCheckpointStatus::Completed,
            last_error: None,
            updated_at: 270,
        };
        db.save_fav_sync_checkpoint(&cp_complete, &staged_complete)
            .await
            .unwrap();

        let prev_done = db
            .compute_fav_sync_preview(202, 2001, "B 默认收藏夹", FolderKind::Created, Some(&pl.id))
            .await
            .unwrap();
        assert!(prev_done.complete);
        assert_eq!(prev_done.to_add.len(), 1);
        assert_eq!(prev_done.remote_removed.len(), 1);
        assert_eq!(prev_done.remote_removed[0].bvid, "BV1DROP00002");

        let applied = db
            .apply_fav_sync_preview(
                202,
                &FavSyncApplyOptions {
                    media_id: 2001,
                    target_playlist_id: Some(pl.id.clone()),
                    add_new: true,
                    remove_missing_from_playlist: true,
                    preserve_local_custom_fields: true,
                    skip_invalid_new: false,
                },
                280,
            )
            .await
            .unwrap();
        assert!(!applied.deletion_skipped_incomplete);
        assert_eq!(applied.added_count, 1);
        assert_eq!(applied.removed_count, 1);
        assert_eq!(applied.preserved_custom_count, 1);

        let final_items = db.get_local_playlist_items(&pl.id).await.unwrap();
        assert_eq!(final_items.len(), 2);
        assert_eq!(final_items[0].item_id, "pli_keep_stable");
        assert_eq!(
            final_items[0].custom_title.as_deref(),
            Some("My Custom Title")
        );
        assert_eq!(
            final_items[0].custom_artist.as_deref(),
            Some("My Custom Artist")
        );
        assert_eq!(final_items[0].custom_album.as_deref(), Some("My Album"));
        assert_eq!(final_items[0].tags, vec!["OST".to_string()]);
        assert_eq!(final_items[1].track.bvid, "BV1NEW000003");
        // Checkpoint cleared after completed commit.
        assert!(db
            .get_fav_sync_checkpoint(202, 2001)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn l04_replace_invalid_track_preserves_clips_lyrics_and_custom_metadata() {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(100).await.unwrap();
        let pl = db
            .create_local_playlist("pl_replace", "Replace Test", "", 100)
            .await
            .unwrap();

        let old_track = Track {
            bvid: "BV1DEAD00001".into(),
            aid: 1111,
            title: "已失效视频".into(),
            owner_mid: 1,
            owner_name: "OldUP".into(),
            cover_url: String::new(),
            cover_hash: None,
            duration_sec: 240,
            page_count: 1,
            is_invalid: true,
            palette: None,
            updated_at: 100,
        };
        db.upsert_track(&old_track).await.unwrap();
        db.append_local_playlist_items_tx(
            DEFAULT_LIBRARY_ID,
            &[LocalPlaylistItem {
                item_id: "pli_def_old".into(),
                playlist_id: DEFAULT_LIBRARY_ID.into(),
                bvid: "BV1DEAD00001".into(),
                cid: 111,
                segment_id: None,
                custom_title: Some("珍藏现场版".into()),
                custom_artist: Some("歌手甲".into()),
                custom_album: Some("巡演 2025".into()),
                custom_cover_hash: None,
                tags: vec!["Live".into(), "经典".into()],
                position: 0,
                added_at: 100,
            }],
            true,
            100,
        )
        .await
        .unwrap();
        db.append_local_playlist_items_tx(
            &pl.id,
            &[LocalPlaylistItem {
                item_id: "pli_pl_old".into(),
                playlist_id: pl.id.clone(),
                bvid: "BV1DEAD00001".into(),
                cid: 111,
                segment_id: None,
                custom_title: Some("珍藏现场版".into()),
                custom_artist: Some("歌手甲".into()),
                custom_album: None,
                custom_cover_hash: None,
                tags: vec!["Live".into()],
                position: 0,
                added_at: 101,
            }],
            true,
            101,
        )
        .await
        .unwrap();
        db.set_local_favorite("BV1DEAD00001", 111, 1111, true, 102)
            .await
            .unwrap();

        // Attach clip [10s..180s] and user lyrics draft + offset + revision history.
        db.save_track_clip(
            "BV1DEAD00001",
            111,
            &[TrackClipSegment {
                start_ms: 10_000,
                end_ms: 180_000,
            }],
            105,
        )
        .await
        .unwrap();
        db.save_user_lyrics(
            "BV1DEAD00001:111",
            "lrc",
            "[00:01.00]第一版手写歌词",
            Some(500),
            "初稿",
            106,
        )
        .await
        .unwrap();
        db.save_user_lyrics(
            "BV1DEAD00001:111",
            "lrc",
            "[00:01.00]第二版精校歌词",
            Some(500),
            "精校",
            107,
        )
        .await
        .unwrap();

        // Replace with shorter 120s alternative video `BV1ALIVE0002` (cid=222).
        let new_track = Track {
            bvid: "BV1ALIVE0002".into(),
            aid: 2222,
            title: "高清补档现场版".into(),
            owner_mid: 2,
            owner_name: "NewUP".into(),
            cover_url: "https://i0.hdslb.com/new.jpg".into(),
            cover_hash: Some("hash_new".into()),
            duration_sec: 120,
            page_count: 1,
            is_invalid: false,
            palette: None,
            updated_at: 200,
        };
        let new_parts = vec![TrackPart {
            bvid: "BV1ALIVE0002".into(),
            cid: 222,
            page_num: 1,
            part_title: "正片".into(),
            duration_sec: 120,
        }];

        let res = db
            .replace_track_preserving_mappings(
                "BV1DEAD00001",
                111,
                &new_track,
                &new_parts,
                222,
                true,
                true,
                200,
            )
            .await
            .unwrap();

        assert_eq!(res.updated_items_count, 2);
        assert_eq!(res.migrated_clips_count, 1);
        assert!(res.clip_clamped, "180s clip end must be clamped to 120s");
        assert_eq!(res.migrated_lyrics_entries, 1);
        assert_eq!(res.migrated_lyrics_drafts, 1);
        assert_eq!(res.migrated_lyrics_revisions, 2);

        // Verify both playlist rows kept stable IDs & custom fields while pointing to new BV/cid.
        let def_items = db
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap();
        assert_eq!(def_items[0].item_id, "pli_def_old");
        assert_eq!(def_items[0].track.bvid, "BV1ALIVE0002");
        assert_eq!(def_items[0].cid, 222);
        assert_eq!(def_items[0].custom_title.as_deref(), Some("珍藏现场版"));
        assert_eq!(def_items[0].custom_artist.as_deref(), Some("歌手甲"));
        assert_eq!(def_items[0].custom_album.as_deref(), Some("巡演 2025"));
        assert_eq!(
            def_items[0].tags,
            vec!["Live".to_string(), "经典".to_string()]
        );
        assert!(!def_items[0].track.is_invalid);

        // Verify local favorite migrated.
        assert!(db.is_local_favorited("BV1ALIVE0002").await.unwrap());

        // Verify migrated clip was clamped to [10s..120s].
        let migrated_clip = db
            .get_track_clip_exact("BV1ALIVE0002", 222)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            migrated_clip.segments,
            vec![TrackClipSegment {
                start_ms: 10_000,
                end_ms: 120_000,
            }]
        );

        // Verify migrated lyrics cache, user draft, offset, and revisions.
        let migrated_lyr = db.get_lyrics("BV1ALIVE0002:222").await.unwrap().unwrap();
        assert_eq!(migrated_lyr.content, "[00:01.00]第二版精校歌词");
        assert_eq!(migrated_lyr.offset_ms, 500);
        let migrated_draft = db
            .get_user_lyrics_draft("BV1ALIVE0002:222")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(migrated_draft.content, "[00:01.00]第二版精校歌词");
        assert_eq!(migrated_draft.offset_ms, 500);
        let migrated_revs = db.list_lyrics_revisions("BV1ALIVE0002:222").await.unwrap();
        assert_eq!(migrated_revs.len(), 2);
        assert_eq!(db.undo_replacement().await.unwrap(), 2);
        assert_eq!(
            db.get_local_playlist_items(DEFAULT_LIBRARY_ID)
                .await
                .unwrap()[0]
                .track
                .bvid,
            old_track.bvid
        );
        assert!(db
            .get_track_clip_exact("BV1ALIVE0002", 222)
            .await
            .unwrap()
            .is_none());
        assert!(db
            .get_user_lyrics_draft("BV1ALIVE0002:222")
            .await
            .unwrap()
            .is_none());
        assert!(db.undo_replacement().await.is_err());
    }

    #[tokio::test]
    async fn l07_metadata_tags_smart_playlist_merge_and_restore() {
        let db = Database::open_in_memory().await.unwrap();
        let pid = "l07";
        db.create_local_playlist(pid, "Mix", "", 1).await.unwrap();
        let item = |id: &str, cid: i64, segment_id: Option<String>| LocalPlaylistItem {
            item_id: id.into(),
            playlist_id: pid.into(),
            bvid: "BV1TEST12345".into(),
            cid,
            segment_id,
            custom_title: None,
            custom_artist: None,
            custom_album: None,
            custom_cover_hash: None,
            tags: vec![],
            position: 0,
            added_at: 1,
        };
        let rows = [
            item("keep", 11, None),
            item("copy", 11, None),
            item("part", 22, None),
            item("segment", 11, Some("solo".into())),
            item("default", 0, None),
        ];
        db.append_local_playlist_items_tx(pid, &rows, false, 2)
            .await
            .unwrap();
        let patch = PlaylistItemMetadataPatch {
            custom_title: Some("  Track  ".into()),
            custom_artist: Some("Artist".into()),
            custom_album: Some("Album".into()),
            custom_cover_hash: Some("c_abc".into()),
            tags: vec!["Mix".into(), "mix".into()],
        };
        let edited = db
            .update_local_playlist_item_full_metadata("copy", &patch, 3)
            .await
            .unwrap();
        assert_eq!(edited.tags, ["Mix"]);
        assert_eq!(edited.custom_title.as_deref(), Some("Track"));
        db.batch_update_playlist_item_tags(
            &["copy".into(), "part".into()],
            &["Night".into()],
            &["mix".into()],
            4,
        )
        .await
        .unwrap();
        let rules = SmartPlaylistRuleSet {
            match_mode: SmartPlaylistMatchMode::All,
            rules: vec![SmartPlaylistRule {
                field: SmartRuleField::Tag,
                op: SmartRuleOp::Equals,
                value: "night".into(),
            }],
        };
        let list = db
            .create_smart_playlist(
                "night",
                "Night",
                "",
                &rules,
                LocalLibrarySortBy::AddedAtDesc,
                None,
                5,
            )
            .await
            .unwrap();
        assert_eq!(list.matched_count, 2);
        let groups = db.detect_duplicate_playlist_items(Some(pid)).await.unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);
        for other in ["part", "segment", "default"] {
            assert!(db
                .merge_duplicate_playlist_items(
                    pid,
                    "keep",
                    &["copy".into(), other.into()],
                    true,
                    6,
                )
                .await
                .is_err());
        }
        assert_eq!(db.get_local_playlist_items(pid).await.unwrap().len(), 5);
        let merged = db
            .merge_duplicate_playlist_items(pid, "keep", &["copy".into()], true, 7)
            .await
            .unwrap();
        assert_eq!(merged.kept_item.custom_artist, patch.custom_artist);
        assert_eq!(merged.kept_item.custom_album, patch.custom_album);
        assert_eq!(merged.kept_item.custom_cover_hash, patch.custom_cover_hash);
        assert_eq!(merged.kept_item.tags, ["Night"]);
        let removed = db
            .remove_local_playlist_items_by_ids(pid, &["keep".into(), "part".into()], 8)
            .await
            .unwrap();
        assert!(db
            .get_smart_playlist_items("night")
            .await
            .unwrap()
            .is_empty());
        db.restore_local_playlist_items(pid, &removed, 9)
            .await
            .unwrap();
        let restored = db.get_local_playlist_items(pid).await.unwrap();
        assert_eq!(restored[0].item_id, "keep");
        assert_eq!(restored[0].custom_cover_hash, patch.custom_cover_hash);
        assert_eq!(restored[1].item_id, "part");
        assert_eq!(db.list_smart_playlists().await.unwrap()[0].matched_count, 2);

        let bvid = "BV1TEST12345";
        db.upsert_track(&Track {
            bvid: bvid.into(),
            aid: 1,
            title: "Source".into(),
            owner_mid: 2,
            owner_name: "Original".into(),
            cover_url: String::new(),
            cover_hash: None,
            duration_sec: 120,
            page_count: 2,
            is_invalid: false,
            palette: None,
            updated_at: 10,
        })
        .await
        .unwrap();
        let part = |page_num, cid| TrackPart {
            bvid: bvid.into(),
            cid,
            page_num,
            part_title: "Part".into(),
            duration_sec: 60,
        };
        // A partial parts cache containing only P2 cannot establish the default part.
        db.replace_track_parts(bvid, &[part(2, 22)]).await.unwrap();
        assert!(db
            .detect_duplicate_playlist_items(Some(pid))
            .await
            .unwrap()
            .is_empty());
        assert!(db
            .merge_duplicate_playlist_items(pid, "part", &["default".into()], true, 11)
            .await
            .is_err());
        db.replace_track_parts(bvid, &[part(1, 11), part(2, 22)])
            .await
            .unwrap();
        assert_eq!(
            db.detect_duplicate_playlist_items(Some(pid))
                .await
                .unwrap()
                .len(),
            1
        );
        db.save_track_clip(
            bvid,
            11,
            &[TrackClipSegment {
                start_ms: 1000,
                end_ms: 8000,
            }],
            12,
        )
        .await
        .unwrap();
        assert!(db
            .detect_duplicate_playlist_items(Some(pid))
            .await
            .unwrap()
            .is_empty());
        assert!(db
            .merge_duplicate_playlist_items(pid, "keep", &["default".into()], true, 13)
            .await
            .is_err());
        assert_eq!(db.get_local_playlist_items(pid).await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn l06_playback_session_persists_across_reopen() {
        let dir = std::env::temp_dir().join(format!(
            "sonora_l06_session_db_{}_{}",
            std::process::id(),
            now_unix_millis()
        ));
        let db_path = dir.join("sonora.db");

        let session = PersistedPlaybackSession {
            items: vec![
                sonora_shared::PlayableTrack {
                    bvid: "BV1SESS0001".into(),
                    aid: 1,
                    cid: 101,
                    title: "第一首".into(),
                    part_title: Some("P1".into()),
                    owner_name: "UP1".into(),
                    cover_url: String::new(),
                    cover_hash: None,
                    duration_sec: 200,
                    clip_segments: vec![TrackClipSegment {
                        start_ms: 10_000,
                        end_ms: 90_000,
                    }],
                },
                sonora_shared::PlayableTrack {
                    bvid: "BV1SESS0002".into(),
                    aid: 2,
                    cid: 202,
                    title: "第二首".into(),
                    part_title: None,
                    owner_name: "UP2".into(),
                    cover_url: String::new(),
                    cover_hash: None,
                    duration_sec: 180,
                    clip_segments: Vec::new(),
                },
            ],
            play_order: vec![1, 0],
            cursor: Some(1),
            current_index: Some(0),
            mode: sonora_shared::PlayMode::Shuffle,
            position_ms: 42_500,
            duration_ms: 200_000,
            updated_at: 1000,
        };

        {
            let db = Database::open(&db_path).await.unwrap();
            db.save_playback_session(&session, 2000).await.unwrap();
            db.checkpoint_position("BV1SESS0002", 202, 80_000, 2001)
                .await
                .unwrap();
            assert_eq!(
                db.get_playback_session()
                    .await
                    .unwrap()
                    .unwrap()
                    .position_ms,
                42_500
            );
            db.checkpoint_position("BV1SESS0001", session.items[0].cid, 45_000, 2002)
                .await
                .unwrap();
            db.close().await;
        }

        {
            let db = Database::open(&db_path).await.unwrap();
            let loaded = db.get_playback_session().await.unwrap().unwrap();
            assert_eq!(loaded.items.len(), 2);
            assert_eq!(loaded.items[0].bvid, "BV1SESS0001");
            assert_eq!(
                loaded.items[0].clip_segments,
                session.items[0].clip_segments
            );
            assert_eq!(loaded.play_order, vec![1, 0]);
            assert_eq!(loaded.cursor, Some(1));
            assert_eq!(loaded.current_index, Some(0));
            assert_eq!(loaded.mode, sonora_shared::PlayMode::Shuffle);
            assert_eq!(loaded.position_ms, 45_000);
            db.save_playback_session(&session, 2003).await.unwrap();
            assert_eq!(
                db.get_playback_session()
                    .await
                    .unwrap()
                    .unwrap()
                    .position_ms,
                42_500
            );
            assert_eq!(loaded.duration_ms, 200_000);
            db.close().await;
        }

        let _ = std::fs::remove_dir_all(dir);
    }
}
