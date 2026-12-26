use std::path::Path;
use std::str::FromStr;

use sonora_shared::{
    normalize_clip_segments, AccountInfo, AppSettings, AudioCacheEntry, ColorPalette, FavFolder,
    FolderKind, FolderTrackItem, LocalPlaylist, LocalPlaylistItem, LocalPlaylistTrackView,
    LyricsEntry, PlayHistoryEntry, SonoraError, ThemeManifest, ThemePluginSource, Track,
    TrackClip, TrackClipSegment, TrackPart, VipInfo,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};

pub const DEFAULT_LIBRARY_ID: &str = "default_library";
pub const DEFAULT_LIBRARY_TITLE: &str = "自建曲库";
pub const OFFICIAL_THEME_SOURCE_ID: &str = "official-sonora-themes";
pub const OFFICIAL_THEME_SOURCE_NAME: &str = "Sonora 官方社区主题库";
pub const OFFICIAL_THEME_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/registry.json";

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
    last_access_at INTEGER NOT NULL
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
"#;

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

fn db_err(e: sqlx::Error) -> SonoraError {
    SonoraError::Database(e.to_string())
}

impl Database {
    pub async fn open(path: &Path) -> Result<Self, SonoraError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SonoraError::Database(format!("failed to create db dir: {e}")))?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .map_err(db_err)?;

        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    pub async fn open_in_memory() -> Result<Self, SonoraError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .map_err(db_err)?
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(db_err)?;
        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn migrate(&self) -> Result<(), SonoraError> {
        for stmt in SCHEMA_SQL.split(';') {
            let trimmed = stmt.trim();
            if !trimmed.is_empty() {
                sqlx::query(trimmed).execute(&self.pool).await.map_err(db_err)?;
            }
        }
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

    // ---- Favorite folders ----

    pub async fn replace_fav_folders(
        &self,
        owner_mid: i64,
        folders: &[FavFolder],
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        for folder in folders {
            sqlx::query(
                r#"
                INSERT INTO fav_folders (media_id, owner_mid, kind, title, intro, cover_url, cover_hash, media_count, is_private, sort_order, synced_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                ON CONFLICT(media_id) DO UPDATE SET
                    owner_mid = excluded.owner_mid,
                    kind = excluded.kind,
                    title = excluded.title,
                    intro = excluded.intro,
                    cover_url = excluded.cover_url,
                    cover_hash = COALESCE(excluded.cover_hash, fav_folders.cover_hash),
                    media_count = excluded.media_count,
                    is_private = excluded.is_private,
                    sort_order = excluded.sort_order,
                    synced_at = excluded.synced_at
                "#,
            )
            .bind(folder.media_id)
            .bind(folder.owner_mid)
            .bind(folder.kind.as_str())
            .bind(&folder.title)
            .bind(&folder.intro)
            .bind(&folder.cover_url)
            .bind(&folder.cover_hash)
            .bind(folder.media_count)
            .bind(i32::from(folder.is_private))
            .bind(folder.sort_order)
            .bind(folder.synced_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        // Remove folders no longer present for this owner.
        if !folders.is_empty() {
            let keep: Vec<String> = folders.iter().map(|f| f.media_id.to_string()).collect();
            let placeholders = keep.join(",");
            let sql = format!(
                "DELETE FROM fav_folders WHERE owner_mid = ?1 AND media_id NOT IN ({placeholders})"
            );
            sqlx::query(&sql)
                .bind(owner_mid)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn list_fav_folders(&self) -> Result<Vec<FavFolder>, SonoraError> {
        let rows = sqlx::query(
            "SELECT media_id, owner_mid, kind, title, intro, cover_url, cover_hash, media_count, is_private, sort_order, synced_at FROM fav_folders ORDER BY kind ASC, sort_order ASC, media_id ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let kind_str: String = r.get("kind");
                let is_priv: i32 = r.get("is_private");
                FavFolder {
                    media_id: r.get("media_id"),
                    owner_mid: r.get("owner_mid"),
                    kind: FolderKind::from_db_str(&kind_str),
                    title: r.get("title"),
                    intro: r.get("intro"),
                    cover_url: r.get("cover_url"),
                    cover_hash: r.get("cover_hash"),
                    media_count: r.get("media_count"),
                    is_private: is_priv != 0,
                    sort_order: r.get("sort_order"),
                    synced_at: r.get("synced_at"),
                }
            })
            .collect())
    }

    pub async fn delete_fav_folder(&self, media_id: i64) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM fav_folders WHERE media_id = ?1")
            .bind(media_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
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

    pub async fn add_local_playlist_items(
        &self,
        playlist_id: &str,
        items: &[LocalPlaylistItem],
    ) -> Result<(), SonoraError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        for item in items {
            sqlx::query(
                "INSERT OR REPLACE INTO local_playlist_items (playlist_id, bvid, cid, custom_title, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(playlist_id)
            .bind(&item.bvid)
            .bind(item.cid)
            .bind(&item.custom_title)
            .bind(item.position)
            .bind(item.added_at)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(())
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
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1 AND position = ?2")
            .bind(playlist_id)
            .bind(position)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        let rows = sqlx::query(
            "SELECT bvid, cid, custom_title, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, r) in rows.into_iter().enumerate() {
            let bvid: String = r.get("bvid");
            let cid: i64 = r.get("cid");
            let custom_title: Option<String> = r.get("custom_title");
            let added_at: i64 = r.get("added_at");
            sqlx::query(
                "INSERT INTO local_playlist_items (playlist_id, bvid, cid, custom_title, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(playlist_id)
            .bind(bvid)
            .bind(cid)
            .bind(custom_title)
            .bind(new_pos as i64)
            .bind(added_at)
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

    pub async fn get_track_clip(
        &self,
        bvid: &str,
        cid: i64,
    ) -> Result<Option<TrackClip>, SonoraError> {
        let exact_key = format!("{bvid}:{cid}");
        let mut row = sqlx::query(
            "SELECT track_key, bvid, cid, segments_json, updated_at FROM track_clips WHERE track_key = ?1",
        )
        .bind(&exact_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        if row.is_none() && cid > 0 {
            let fallback_key = format!("{bvid}:0");
            row = sqlx::query(
                "SELECT track_key, bvid, cid, segments_json, updated_at FROM track_clips WHERE track_key = ?1",
            )
            .bind(&fallback_key)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        }

        if row.is_none() && cid == 0 {
            row = sqlx::query(
                "SELECT track_key, bvid, cid, segments_json, updated_at FROM track_clips WHERE bvid = ?1 ORDER BY updated_at DESC LIMIT 1",
            )
            .bind(bvid)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        }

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

    pub async fn save_track_clip(
        &self,
        bvid: &str,
        cid: i64,
        segments: &[TrackClipSegment],
        now: i64,
    ) -> Result<TrackClip, SonoraError> {
        let normalized = normalize_clip_segments(segments.to_vec());
        if normalized.is_empty() {
            let _ = self.delete_track_clip(bvid, cid).await;
            return Err(SonoraError::InvalidInput(
                "请至少保留一个有效的时间片段（不少于 0.5 秒）".into(),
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

    pub async fn delete_track_clip(&self, bvid: &str, cid: i64) -> Result<(), SonoraError> {
        if cid > 0 {
            let exact = format!("{bvid}:{cid}");
            let fallback = format!("{bvid}:0");
            sqlx::query("DELETE FROM track_clips WHERE track_key = ?1 OR track_key = ?2")
                .bind(exact)
                .bind(fallback)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        } else {
            sqlx::query("DELETE FROM track_clips WHERE bvid = ?1")
                .bind(bvid)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        }
        Ok(())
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
            SELECT i.position, i.custom_title, i.added_at, i.bvid, i.cid,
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
                    position: r.get("position"),
                    custom_title: r.get("custom_title"),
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
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT bvid, cid, custom_title, position, added_at FROM local_playlist_items WHERE playlist_id = ?1 ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;

        let mut items: Vec<(i64, String, i64, Option<String>, i64)> = rows
            .into_iter()
            .map(|r| {
                (
                    r.get("position"),
                    r.get("bvid"),
                    r.get("cid"),
                    r.get("custom_title"),
                    r.get("added_at"),
                )
            })
            .collect();

        let mut reordered = Vec::with_capacity(items.len());
        for &old_pos in ordered_positions {
            if let Some(idx) = items.iter().position(|(p, _, _, _, _)| *p == old_pos) {
                reordered.push(items.remove(idx));
            }
        }
        reordered.extend(items);

        sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;

        for (new_pos, (_, bvid, cid, custom_title, added_at)) in reordered.into_iter().enumerate() {
            sqlx::query(
                "INSERT INTO local_playlist_items (playlist_id, bvid, cid, custom_title, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(playlist_id)
            .bind(bvid)
            .bind(cid)
            .bind(custom_title)
            .bind(new_pos as i64)
            .bind(added_at)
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

        Ok(row.map(|r| LyricsEntry {
            track_key: r.get("track_key"),
            source: r.get("source"),
            format: r.get("format"),
            content: r.get("content"),
            offset_ms: r.get("offset_ms"),
            updated_at: r.get("updated_at"),
        }))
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
        sqlx::query(
            "INSERT INTO play_history (bvid, cid, title, owner_name, cover_hash, played_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(bvid)
        .bind(cid)
        .bind(title)
        .bind(owner_name)
        .bind(cover_hash)
        .bind(played_at)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn list_play_history(&self, limit: i64) -> Result<Vec<PlayHistoryEntry>, SonoraError> {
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
        sqlx::query("UPDATE lyrics_cache SET offset_ms = ?1, updated_at = ?2 WHERE track_key = ?3")
            .bind(offset_ms)
            .bind(now)
            .bind(track_key)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    // ---- Audio cache entries ----

    pub async fn upsert_audio_cache_entry(
        &self,
        entry: &AudioCacheEntry,
    ) -> Result<(), SonoraError> {
        sqlx::query(
            r#"
            INSERT INTO audio_cache_entries (cache_key, file_path, total_bytes, cached_bytes, chunk_bitmap, last_access_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(cache_key) DO UPDATE SET
                file_path = excluded.file_path,
                total_bytes = excluded.total_bytes,
                cached_bytes = excluded.cached_bytes,
                chunk_bitmap = excluded.chunk_bitmap,
                last_access_at = excluded.last_access_at
            "#,
        )
        .bind(&entry.cache_key)
        .bind(&entry.file_path)
        .bind(entry.total_bytes)
        .bind(entry.cached_bytes)
        .bind(&entry.chunk_bitmap)
        .bind(entry.last_access_at)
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
            "SELECT cache_key, file_path, total_bytes, cached_bytes, chunk_bitmap, last_access_at FROM audio_cache_entries WHERE cache_key = ?1",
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
        }))
    }

    pub async fn evict_audio_cache_lru(&self, max_bytes: u64) -> Result<u64, SonoraError> {
        let rows = sqlx::query(
            "SELECT cache_key, file_path, cached_bytes, last_access_at FROM audio_cache_entries ORDER BY last_access_at ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        let mut total: u64 = rows
            .iter()
            .map(|r| (r.get::<i64, _>("cached_bytes").max(0)) as u64)
            .sum();
        if total <= max_bytes {
            return Ok(0);
        }

        let mut evicted = 0u64;
        for r in rows {
            if total <= max_bytes {
                break;
            }
            let key: String = r.get("cache_key");
            let path: String = r.get("file_path");
            let bytes = (r.get::<i64, _>("cached_bytes").max(0)) as u64;
            let _ = std::fs::remove_file(&path);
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

    pub async fn clear_audio_cache_entries(&self) -> Result<(), SonoraError> {
        sqlx::query("DELETE FROM audio_cache_entries")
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

    pub async fn save_settings(
        &self,
        settings: &AppSettings,
        now: i64,
    ) -> Result<(), SonoraError> {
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

    pub async fn get_installed_theme(&self, id: &str) -> Result<Option<ThemeManifest>, SonoraError> {
        let row = sqlx::query(
            "SELECT manifest_json, source_url FROM installed_themes WHERE id = ?1",
        )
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
                return Err(SonoraError::InvalidInput("官方社区主题源不可删除，可选择停用".into()));
            }
        }
        sqlx::query("DELETE FROM theme_sources WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }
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
        assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("refresh_token")));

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
            kind: FolderKind::Created,
            title: "Lossless Favorites".into(),
            intro: "Hi-Res".into(),
            cover_url: None,
            cover_hash: None,
            media_count: 1,
            is_private: true,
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
        let mut s = AppSettings::default();
        s.crossfade_secs = 4.5;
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
                    playlist_id: pl.id.clone(),
                    bvid: "BV1A".into(),
                    cid: 11,
                    custom_title: Some("Track A".into()),
                    position: 0,
                    added_at: 1000,
                },
                LocalPlaylistItem {
                    playlist_id: pl.id.clone(),
                    bvid: "BV1B".into(),
                    cid: 22,
                    custom_title: Some("Track B".into()),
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
        db.upsert_tracks_batch(&[track.clone()]).await.unwrap();
        db.rename_local_playlist(&pl.id, "Renamed Mix", 1010)
            .await
            .unwrap();
        db.remove_local_playlist_item(&pl.id, 0, 1011).await.unwrap();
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
                    TrackClipSegment { start_ms: 45_000, end_ms: 120_000 },
                    TrackClipSegment { start_ms: 12_000, end_ms: 30_000 },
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
            &[TrackClipSegment { start_ms: 5_000, end_ms: 50_000 }],
            250,
        )
        .await
        .unwrap();
        let fetched_exact = db.get_track_clip("BV1CLIP001", 999).await.unwrap().unwrap();
        assert_eq!(fetched_exact.segments.len(), 1);
        assert_eq!(fetched_exact.segments[0].start_ms, 5_000);

        let bvids = db.list_clipped_bvids().await.unwrap();
        assert_eq!(bvids, vec!["BV1CLIP001".to_string()]);

        db.delete_track_clip("BV1CLIP001", 0).await.unwrap();
        assert!(db.get_track_clip("BV1CLIP001", 0).await.unwrap().is_none());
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
        assert!(db.delete_theme_source(OFFICIAL_THEME_SOURCE_ID).await.is_err());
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

        let got = db.get_installed_theme("my-studio-theme").await.unwrap().unwrap();
        assert_eq!(got.name, "Studio Test");
        assert!(!got.is_builtin);
        assert_eq!(db.list_installed_themes().await.unwrap().len(), 1);

        db.delete_installed_theme("my-studio-theme").await.unwrap();
        assert!(db.get_installed_theme("my-studio-theme").await.unwrap().is_none());
    }
}
