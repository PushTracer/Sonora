use super::*;
use crate::{generate_stable_item_id, DEFAULT_LIBRARY_ID as MASTER};
use sonora_shared::{builtin_default_theme, TrackClipSegment};

const ALL: [Section; 5] = [
    Section::Library,
    Section::Lyrics,
    Section::Clips,
    Section::Themes,
    Section::Settings,
];
const KEY: &str = "BV1A:123";

fn cache() -> CacheManager {
    CacheManager::new(std::env::temp_dir().join(generate_stable_item_id())).unwrap()
}

fn song(id: &str, bvid: &str) -> LocalPlaylistItem {
    LocalPlaylistItem {
        item_id: id.into(),
        playlist_id: MASTER.into(),
        bvid: bvid.into(),
        cid: 123,
        segment_id: Some("verse".into()),
        custom_title: Some("demo".into()),
        custom_artist: None,
        custom_album: None,
        custom_cover_hash: None,
        tags: vec!["音乐".into()],
        position: 0,
        added_at: 10,
    }
}

async fn fixture(cache: &CacheManager) -> Database {
    let db = Database::open_in_memory().await.unwrap();
    db.ensure_default_library(1).await.unwrap();
    let mut item = song("item", "BV1A");
    let hash = "c_00000000000000000000000000000000";
    item.custom_cover_hash = Some(hash.into());
    let mut bytes = std::io::Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut bytes, image::ImageFormat::WebP)
        .unwrap();
    for dim in SIZES {
        std::fs::write(cache.cover_path(hash, dim), bytes.get_ref()).unwrap();
    }
    db.append_local_playlist_items_tx(MASTER, &[item], false, 1)
        .await
        .unwrap();
    db.upsert_track(&Track {
        bvid: "BV1A".into(),
        aid: 9007199254740993,
        title: "test".into(),
        owner_mid: 1,
        owner_name: "owner".into(),
        cover_url: "https://i0.hdslb.com/bfs/test.jpg?token=private-signed-url".into(),
        cover_hash: None,
        duration_sec: 100,
        page_count: 1,
        is_invalid: false,
        palette: None,
        updated_at: 1,
    })
    .await
    .unwrap();
    db.replace_track_parts(
        "BV1A",
        &[TrackPart {
            bvid: "BV1A".into(),
            cid: 123,
            page_num: 1,
            part_title: "main".into(),
            duration_sec: 100,
        }],
    )
    .await
    .unwrap();
    db.create_smart_playlist(
        "smart",
        "All",
        "",
        &SmartPlaylistRuleSet::default(),
        LocalLibrarySortBy::AddedAtAsc,
        None,
        1,
    )
    .await
    .unwrap();
    db.save_user_lyrics(KEY, "lrc", "v1", Some(125), "old", 2)
        .await
        .unwrap();
    db.save_user_lyrics(KEY, "lrc", "v2", Some(225), "change", 3)
        .await
        .unwrap();
    db.save_track_clip(
        "BV1A",
        123,
        &[TrackClipSegment {
            start_ms: 1000,
            end_ms: 3000,
        }],
        4,
    )
    .await
    .unwrap();
    let mut theme = builtin_default_theme();
    theme.id = "personal".into();
    theme.is_builtin = false;
    theme.source_url = Some("https://example.org/private-source".into());
    db.upsert_installed_theme(&theme, 5).await.unwrap();
    let settings = AppSettings {
        volume: 0.35,
        output_device_name: Some("private-speaker".into()),
        sync_remote_favorite_on_heart: true,
        active_theme_id: "personal".into(),
        ..Default::default()
    };
    db.save_settings(&settings, 6).await.unwrap();
    db.save_update_preferences(
        &UpdatePreferences {
            enabled: false,
            ..Default::default()
        },
        7,
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO app_settings VALUES('unrelated', 'private-account', 8)")
        .execute(db.pool())
        .await
        .unwrap();
    db
}

#[tokio::test]
async fn l08_portable_roundtrip_and_idempotency() {
    let src = cache();
    let db = fixture(&src).await;
    let text = db.export_backup(&src, &ALL, &[]).await.unwrap();
    assert!(!text.contains("private-"));
    let dst = cache();
    let path = dst.root_dir().join("sonora.db");
    let target = Database::open(&path).await.unwrap();
    target.ensure_default_library(1).await.unwrap();
    let preview = target.preview_backup(&text, &[]).await.unwrap();
    assert_eq!(preview.sections.len(), 5);
    assert_eq!(preview.sections[0].conflicts, 1);
    assert!(target
        .get_local_playlist_items(MASTER)
        .await
        .unwrap()
        .is_empty());
    let receipt = target
        .import_backup(&dst, &text, &[], &ALL, Policy::Merge, &preview.token)
        .await
        .unwrap();
    assert!(receipt.written > 0);
    let saved = Database::open(&receipt.backup_path.unwrap()).await.unwrap();
    assert!(saved
        .get_local_playlist_items(MASTER)
        .await
        .unwrap()
        .is_empty());
    saved.close().await;
    let preview = target.preview_backup(&text, &[]).await.unwrap();
    let repeated = target
        .import_backup(&dst, &text, &[], &ALL, Policy::Merge, &preview.token)
        .await
        .unwrap();
    assert_eq!(repeated.written, 0);
    target.close().await;
    let target = Database::open(&path).await.unwrap();
    let items = target.get_local_playlist_items(MASTER).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].track.aid, 9007199254740993);
    assert_eq!(items[0].tags, ["音乐"]);
    assert_eq!(items[0].segment_id.as_deref(), Some("verse"));
    assert!(dst
        .cover_path(
            items[0].custom_cover_hash.as_ref().unwrap(),
            CoverSize::Large800
        )
        .is_file());
    assert_eq!(target.get_track_parts("BV1A").await.unwrap().len(), 1);
    assert_eq!(target.list_smart_playlists().await.unwrap().len(), 1);
    assert_eq!(
        target
            .get_user_lyrics_draft(KEY)
            .await
            .unwrap()
            .unwrap()
            .offset_ms,
        225
    );
    let original = db.list_lyrics_revisions(KEY).await.unwrap();
    assert_eq!(original.len(), 2);
    assert_eq!(target.list_lyrics_revisions(KEY).await.unwrap(), original);
    assert_eq!(
        target
            .get_track_clip_exact("BV1A", 123)
            .await
            .unwrap()
            .unwrap()
            .segments[0]
            .start_ms,
        1000
    );
    assert_eq!(
        target
            .get_installed_theme("personal")
            .await
            .unwrap()
            .unwrap()
            .source_url,
        None
    );
    let settings = target.get_settings().await.unwrap();
    assert_eq!(settings.volume, 0.35);
    assert!(!settings.sync_remote_favorite_on_heart);
    assert!(
        matches!(target.get_update_preferences().await.unwrap(),crate::UpdatePrefsLoad::Present(p) if !p.enabled)
    );
    target.close().await;
    for c in [src, dst] {
        let _ = std::fs::remove_dir_all(c.root_dir());
    }
}

#[tokio::test]
async fn l08_scopes_modes_and_failed_transaction() {
    let src = cache();
    let db = fixture(&src).await;
    let dst = cache();
    let target = Database::open_in_memory().await.unwrap();
    target.ensure_default_library(1).await.unwrap();
    target
        .append_local_playlist_items_tx(MASTER, &[song("local", "BV1B")], false, 1)
        .await
        .unwrap();
    let text = db.export_backup(&src, &ALL, &[]).await.unwrap();
    for section in ALL {
        let package = db.export_backup(&src, &[section], &[]).await.unwrap();
        let p = target.preview_backup(&package, &[]).await.unwrap();
        assert_eq!(p.sections.len(), 1);
        assert_eq!(p.sections[0].section, section);
    }
    let p = target.preview_backup(&text, &[]).await.unwrap();
    target
        .import_backup(
            &dst,
            &text,
            &[],
            &[Section::Library],
            Policy::Skip,
            &p.token,
        )
        .await
        .unwrap();
    assert_eq!(
        target.get_local_playlist_items(MASTER).await.unwrap()[0].item_id,
        "local"
    );
    assert!(target.get_lyrics(KEY).await.unwrap().is_none());
    assert!(target
        .import_backup(&dst, &text, &[], &ALL, Policy::Replace, &p.token)
        .await
        .is_err());
    let p = target.preview_backup(&text, &[]).await.unwrap();
    sqlx::query("CREATE TRIGGER fail_clip BEFORE INSERT ON track_clips BEGIN SELECT RAISE(ABORT, 'injected'); END")
        .execute(target.pool()).await.unwrap();
    assert!(target
        .import_backup(&dst, &text, &[], &ALL, Policy::Replace, &p.token)
        .await
        .unwrap_err()
        .to_string()
        .contains("injected"));
    assert_eq!(
        target.get_local_playlist_items(MASTER).await.unwrap()[0].item_id,
        "local"
    );
    assert!(target.get_lyrics(KEY).await.unwrap().is_none());
    sqlx::query("DROP TRIGGER fail_clip")
        .execute(target.pool())
        .await
        .unwrap();
    target
        .import_backup(
            &dst,
            &text,
            &[],
            &[Section::Library],
            Policy::Replace,
            &p.token,
        )
        .await
        .unwrap();
    assert_eq!(
        target.get_local_playlist_items(MASTER).await.unwrap()[0].item_id,
        "item"
    );
    assert!(target.get_lyrics(KEY).await.unwrap().is_none());
    for c in [src, dst] {
        let _ = std::fs::remove_dir_all(c.root_dir());
    }
}

#[tokio::test]
async fn l08_stale_preview_cover_failure_and_lyric_merge() {
    let src = cache();
    let db = fixture(&src).await;
    let dst = cache();
    let other = Database::open_in_memory().await.unwrap();
    other.ensure_default_library(1).await.unwrap();
    let text = db.export_backup(&src, &ALL, &[]).await.unwrap();
    let stale = other.preview_backup(&text, &[]).await.unwrap();
    other
        .save_user_lyrics(KEY, "lrc", "local", None, "local", 5)
        .await
        .unwrap();
    assert!(other
        .import_backup(&dst, &text, &[], &ALL, Policy::Replace, &stale.token)
        .await
        .unwrap_err()
        .to_string()
        .contains("重新预览"));
    let p = other.preview_backup(&text, &[]).await.unwrap();
    let hash = "c_00000000000000000000000000000000";
    let path = dst.cover_path(hash, CoverSize::Large800);
    std::fs::write(&path, b"local").unwrap();
    assert!(other
        .import_backup(&dst, &text, &[], &ALL, Policy::Replace, &p.token)
        .await
        .unwrap_err()
        .to_string()
        .contains("封面"));
    assert_eq!(std::fs::read(&path).unwrap(), b"local");
    assert!(!dst.cover_path(hash, CoverSize::Thumb256).exists());
    assert!(other
        .get_local_playlist_items(MASTER)
        .await
        .unwrap()
        .is_empty());
    other
        .import_backup(
            &dst,
            &text,
            &[],
            &[Section::Lyrics],
            Policy::Merge,
            &p.token,
        )
        .await
        .unwrap();
    assert_eq!(
        other.get_lyrics(KEY).await.unwrap().unwrap().content,
        "local"
    );
    assert_eq!(other.list_lyrics_revisions(KEY).await.unwrap().len(), 3);
    assert!(other
        .get_track_clip_exact("BV1A", 123)
        .await
        .unwrap()
        .is_none());
    for c in [src, dst] {
        let _ = std::fs::remove_dir_all(c.root_dir());
    }
}

#[tokio::test]
async fn l08_detects_invalid_files_before_writes() {
    let src = cache();
    let db = fixture(&src).await;
    let file = db.export_backup(&src, &ALL, &[]).await.unwrap();
    let (mut env, mut data) = Envelope::parse(&file).unwrap();
    assert!(db.preview_backup("{", &[]).await.is_err());
    env.version = 42;
    assert!(db
        .preview_backup(&json(&env).unwrap(), &[])
        .await
        .unwrap_err()
        .to_string()
        .contains("版本"));
    env.version = VERSION;
    env.payload.push(' ');
    assert!(db
        .preview_backup(&json(&env).unwrap(), &[])
        .await
        .unwrap_err()
        .to_string()
        .contains("SHA-256"));
    data.clips.as_mut().unwrap()[0].segments[0].end_ms = 1100;
    env.payload = json(&data).unwrap();
    env.sha256 = digest(&env.payload);
    assert!(db
        .preview_backup(&json(&env).unwrap(), &[])
        .await
        .unwrap_err()
        .to_string()
        .contains("剪辑"));
    let _ = std::fs::remove_dir_all(src.root_dir());
}
