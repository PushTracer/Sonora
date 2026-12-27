//! Portable user data only. Never serialize a database, a session or a cached stream.
use super::{db_err, now_unix_secs, Database};
use crate::{CacheManager, CoverSize};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sonora_shared::{
    builtin_themes, normalize_clip_segments, validate_and_normalize_manifest, AppSettings,
    LocalLibrarySortBy, LocalPlaylistItem, LyricsEntry, LyricsRevision, SmartPlaylistRuleSet,
    SonoraError, ThemeManifest, Track, TrackClip, TrackPart, UpdatePreferences,
    THEME_SCHEMA_VERSION, UPDATE_PREFERENCES_KEY,
};
use sqlx::SqliteConnection;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

mod restore;
#[cfg(test)]
mod tests;
mod validate;

type Result<T> = std::result::Result<T, SonoraError>;
const LIMIT: usize = 32 * 1024 * 1024;
const FORMAT: &str = "Sonora";
const VERSION: u32 = 1;

fn invalid(message: impl Into<String>) -> SonoraError {
    SonoraError::InvalidInput(message.into())
}

fn json<T: Serialize + ?Sized>(data: &T) -> Result<String> {
    serde_json::to_string(data).map_err(|e| invalid(format!("无法序列化备份：{e}")))
}

fn digest(data: &str) -> String {
    format!("{:x}", Sha256::digest(data.as_bytes()))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Library,
    Lyrics,
    Clips,
    Themes,
    Settings,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Merge,
    Skip,
    Replace,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    source: String,
    version: u32,
    app_version: String,
    created_at: i64,
    sha256: String,
    // Keep the exact JSON bytes intact, including 64-bit IDs, across the WebView boundary.
    payload: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Data {
    library: Option<Library>,
    lyrics: Option<Lyrics>,
    clips: Option<Vec<TrackClip>>,
    themes: Option<Vec<ThemeManifest>>,
    settings: Option<Settings>,
}

#[derive(Serialize, Deserialize)]
struct Playlist {
    id: String,
    title: String,
    description: String,
    cover_hash: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Serialize, Deserialize)]
struct Smart {
    id: String,
    title: String,
    description: String,
    rules: SmartPlaylistRuleSet,
    sort_by: LocalLibrarySortBy,
    limit_count: Option<u32>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Serialize, Deserialize)]
struct Favorite {
    bvid: String,
    cid: i64,
    aid: i64,
    added_at: i64,
}

#[derive(Serialize, Deserialize)]
struct Library {
    playlists: Vec<Playlist>,
    items: Vec<LocalPlaylistItem>,
    tracks: Vec<Track>,
    parts: Vec<TrackPart>,
    favorites: Vec<Favorite>,
    smart: Vec<Smart>,
    covers: BTreeMap<String, [String; 2]>,
}

#[derive(Serialize, Deserialize)]
struct Lyrics {
    active: Vec<LyricsEntry>,
    drafts: Vec<Draft>,
    revisions: Vec<LyricsRevision>,
}

#[derive(Serialize, Deserialize)]
struct Draft {
    track_key: String,
    format: String,
    content: String,
    offset_ms: i64,
    updated_at: i64,
}

#[derive(Serialize, Deserialize)]
struct Settings {
    app: AppSettings,
    auto_update: bool,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub app_version: String,
    pub created_at: i64,
    pub sections: Vec<Summary>,
    pub token: String,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub section: Section,
    pub total: usize,
    pub conflicts: usize,
    pub examples: Vec<String>,
    pub details: String,
}

#[derive(Debug, Serialize)]
pub struct Receipt {
    pub backup_path: Option<PathBuf>,
    pub written: u64,
}

// Only these compile-time column lists participate in read/write SQL. JSON columns
// map to typed fields, e.g. tags_json <-> tags. No key from a file becomes SQL.
struct Table(&'static str, &'static str);
const LISTS: Table = Table(
    "local_playlists",
    "id title description cover_hash created_at updated_at",
);
const ITEMS: Table = Table("local_playlist_items", "playlist_id item_id bvid cid segment_id custom_title custom_artist custom_album custom_cover_hash tags_json position added_at");
const TRACKS: Table = Table("tracks", "bvid aid title owner_mid owner_name cover_url cover_hash duration_sec page_count is_invalid palette_json updated_at");
const PARTS: Table = Table("track_parts", "bvid cid page_num part_title duration_sec");
const SMART: Table = Table(
    "smart_playlists",
    "id title description rules_json sort_by limit_count created_at updated_at",
);
const FAVORITES: Table = Table("local_favorites", "bvid cid aid added_at");
const CLIPS: Table = Table("track_clips", "track_key bvid cid segments_json updated_at");
const ACTIVE: Table = Table(
    "lyrics_cache",
    "track_key source format content offset_ms updated_at",
);
const DRAFTS: Table = Table(
    "lyrics_user_drafts",
    "track_key format content offset_ms updated_at",
);
const REVISIONS: Table = Table(
    "lyrics_revisions",
    "id track_key source format content offset_ms note created_at",
);

impl Table {
    async fn read<T: DeserializeOwned>(
        &self,
        conn: &mut SqliteConnection,
        suffix: &'static str,
    ) -> Result<Vec<T>> {
        let fields = self
            .1
            .split_whitespace()
            .map(|col| {
                if let Some(name) = col.strip_suffix("_json") {
                    format!("'{name}',json({col})")
                } else if col == "is_invalid" {
                    "'is_invalid',json(CASE WHEN is_invalid THEN 'true' ELSE 'false' END)".into()
                } else {
                    format!("'{col}',{col}")
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("SELECT json_object({fields}) FROM {} {suffix}", self.0);
        let rows: Vec<String> = sqlx::query_scalar(&sql)
            .fetch_all(conn)
            .await
            .map_err(db_err)?;
        rows.iter()
            .enumerate()
            .map(|(index, text)| {
                serde_json::from_str(text)
                    .map_err(|e| invalid(format!("本机 {} 第 {} 条损坏：{e}", self.0, index + 1)))
            })
            .collect()
    }
}

const SIZES: [CoverSize; 2] = [CoverSize::Thumb256, CoverSize::Large800];

fn cover_keys(lib: &Library) -> BTreeSet<&str> {
    lib.items
        .iter()
        .filter_map(|i| i.custom_cover_hash.as_deref())
        .chain(
            lib.playlists
                .iter()
                .filter_map(|p| p.cover_hash.as_deref().filter(|h| h.starts_with("c_"))),
        )
        .collect()
}

fn valid_hash(key: &str) -> bool {
    key.len() == 34 && key.starts_with("c_") && key[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

// Only retain stable Bilibili artwork paths. Never forward query strings or arbitrary URLs.
fn public_cover(url: &str) -> String {
    let url = crate::artwork::normalize_cover_url(url);
    let path = url.split(['?', '#']).next().unwrap_or_default();
    if [
        "https://i0.hdslb.com/bfs/",
        "https://i1.hdslb.com/bfs/",
        "https://i2.hdslb.com/bfs/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        && !path.contains(['\\', '\r', '\n'])
    {
        path.to_string()
    } else {
        String::new()
    }
}

async fn setting<T: DeserializeOwned + Default>(
    conn: &mut SqliteConnection,
    key: &str,
) -> Result<T> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value_json FROM app_settings WHERE key=?")
            .bind(key)
            .fetch_optional(conn)
            .await
            .map_err(db_err)?;
    match value {
        None => Ok(T::default()),
        Some(s) => serde_json::from_str(&s).map_err(|e| invalid(format!("设置 {key} 损坏：{e}"))),
    }
}

impl Data {
    async fn read(
        conn: &mut SqliteConnection,
        cache: Option<&CacheManager>,
        scope: &[Section],
        files: &[ThemeManifest],
    ) -> Result<Self> {
        let mut data = Data::default();
        if scope.contains(&Section::Library) {
            let linked = "WHERE bvid IN (SELECT bvid FROM local_playlist_items UNION SELECT bvid FROM local_favorites) ORDER BY bvid,cid";
            let mut lib = Library {
                playlists: LISTS.read(conn,"ORDER BY id").await?,
                items: ITEMS.read(conn,"ORDER BY playlist_id, position").await?,
                tracks: TRACKS.read(conn, "WHERE bvid IN (SELECT bvid FROM local_playlist_items UNION SELECT bvid FROM local_favorites) ORDER BY bvid").await?,
                parts: PARTS.read(conn, linked).await?,
                favorites: FAVORITES.read(conn,"ORDER BY bvid").await?,
                smart: SMART.read(conn,"ORDER BY id").await?,
                covers: BTreeMap::new(),
            };
            for t in &mut lib.tracks {
                t.cover_url = public_cover(&t.cover_url);
                t.cover_hash = (!t.cover_url.is_empty()).then(|| crate::cover_hash(&t.cover_url));
            }
            let mut size = 0;
            let mut covers = BTreeMap::new();
            for key in cover_keys(&lib) {
                let Some(cache) = cache else { break };
                if !valid_hash(key) {
                    return Err(invalid("本机自定义封面标识损坏"));
                }
                let mut pair = [String::new(), String::new()];
                for (dst, dim) in pair.iter_mut().zip(SIZES) {
                    let bytes = tokio::fs::read(cache.cover_path(key, dim))
                        .await
                        .map_err(|_| invalid(format!("自定义封面缺失：{key}，请重新设置封面")))?;
                    *dst = STANDARD.encode(bytes);
                    size += dst.len();
                    if size > LIMIT {
                        return Err(invalid("自定义封面超过备份大小上限"));
                    }
                }
                covers.insert(key.to_string(), pair);
            }
            lib.covers = covers;
            data.library = Some(lib);
        }
        if scope.contains(&Section::Lyrics) {
            data.lyrics = Some(Lyrics {
                active: ACTIVE.read(conn, "ORDER BY track_key").await?,
                drafts: DRAFTS.read(conn, "ORDER BY track_key").await?,
                revisions: REVISIONS.read(conn, "ORDER BY id").await?,
            });
        }
        if scope.contains(&Section::Clips) {
            data.clips = Some(CLIPS.read(conn, "ORDER BY track_key").await?);
        }
        if scope.contains(&Section::Themes) {
            let mut themes = BTreeMap::new();
            for manifest in files.iter().filter(|t| !t.is_builtin) {
                themes.insert(manifest.id.clone(), manifest.clone());
            }
            let stored: Vec<String> =
                sqlx::query_scalar("SELECT manifest_json FROM installed_themes")
                    .fetch_all(&mut *conn)
                    .await
                    .map_err(db_err)?;
            for s in stored {
                let t: ThemeManifest =
                    serde_json::from_str(&s).map_err(|e| invalid(format!("主题配置损坏：{e}")))?;
                themes.insert(t.id.clone(), t);
            }
            for t in themes.values_mut() {
                t.source_url = None;
            }
            data.themes = Some(themes.into_values().collect());
        }
        if scope.contains(&Section::Settings) {
            let mut app: AppSettings = setting(conn, "app_settings").await?;
            // Don't export device names or authorize remote account actions on another machine.
            app.output_device_name = None;
            app.sync_remote_favorite_on_heart = false;
            let prefs: UpdatePreferences = setting(conn, UPDATE_PREFERENCES_KEY).await?;
            data.settings = Some(Settings {
                app,
                auto_update: prefs.enabled,
            });
        }
        Ok(data)
    }

    fn scope(&self) -> Vec<Section> {
        [
            self.library.as_ref().map(|_| Section::Library),
            self.lyrics.as_ref().map(|_| Section::Lyrics),
            self.clips.as_ref().map(|_| Section::Clips),
            self.themes.as_ref().map(|_| Section::Themes),
            self.settings.as_ref().map(|_| Section::Settings),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn select(&mut self, scope: &[Section]) -> Result<()> {
        if scope.is_empty() || scope.iter().any(|s| !self.scope().contains(s)) {
            return Err(invalid("请选择备份中实际存在的数据类别"));
        }
        if !scope.contains(&Section::Library) {
            self.library = None;
        }
        if !scope.contains(&Section::Lyrics) {
            self.lyrics = None;
        }
        if !scope.contains(&Section::Clips) {
            self.clips = None;
        }
        if !scope.contains(&Section::Themes) {
            self.themes = None;
        }
        if !scope.contains(&Section::Settings) {
            self.settings = None;
        }
        Ok(())
    }
}

impl Database {
    pub async fn export_backup(
        &self,
        cache: &CacheManager,
        scope: &[Section],
        files: &[ThemeManifest],
    ) -> Result<String> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let mut data = Data::read(&mut tx, Some(cache), scope, files).await?;
        tx.commit().await.map_err(db_err)?;
        data.validate()?;
        let payload = json(&data)?;
        let text = json(&Envelope {
            source: FORMAT.into(),
            version: VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            created_at: now_unix_secs(),
            sha256: digest(&payload),
            payload,
        })?;
        if text.len() > LIMIT {
            return Err(invalid("备份超过 32 MiB，请按类别分别导出"));
        }
        Ok(text)
    }
}
