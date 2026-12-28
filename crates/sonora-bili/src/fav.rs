use serde::Deserialize;
use sonora_shared::{FavFolder, FolderKind, FolderTrackItem, SonoraError, Track};

use crate::client::{now_unix_secs, BiliClient};

#[derive(Debug, Deserialize)]
struct CreatedListData {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    list: Vec<RawFolder>,
}

#[derive(Debug, Deserialize)]
struct CollectedListData {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    list: Vec<RawFolder>,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    has_more: bool,
}

#[derive(Debug, Deserialize)]
struct RawFolder {
    id: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    mid: i64,
    #[serde(
        rename = "type",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    folder_type: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    title: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    intro: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    cover: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    media_count: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    attr: i64,
}

#[derive(Debug, Deserialize)]
struct ResourceListData {
    #[serde(default)]
    medias: Option<Vec<RawMedia>>,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    has_more: bool,
}

#[derive(Debug, Deserialize)]
struct RawMedia {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    id: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    bvid: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    bv_id: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    title: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    cover: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    duration: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    page: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    attr: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    fav_time: i64,
    #[serde(default)]
    upper: Option<RawUpper>,
}

#[derive(Debug, Deserialize)]
struct RawUpper {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    mid: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    name: String,
}

#[derive(Debug, Deserialize)]
struct CreatedFolderResp {
    id: i64,
    mid: i64,
    title: String,
    #[serde(default)]
    intro: String,
    #[serde(default)]
    attr: i64,
}

impl BiliClient {
    pub async fn list_created_folders(&self, mid: i64) -> Result<Vec<FavFolder>, SonoraError> {
        let url = self.api_url(&format!("/x/v3/fav/folder/created/list-all?up_mid={mid}"));
        let data: CreatedListData = self.get_json(&url).await?;
        let now = now_unix_secs() as i64;
        let mut folders: Vec<FavFolder> = data
            .list
            .into_iter()
            .enumerate()
            .map(|(i, f)| raw_folder_to_dto(f, FolderKind::Created, mid, i as i64, now))
            .collect();
        if !folders.is_empty() && !folders.iter().any(|f| f.is_default) {
            folders[0].is_default = true;
        }
        Ok(folders)
    }

    pub async fn list_collected_folders(
        &self,
        mid: i64,
        page: u32,
    ) -> Result<(Vec<FavFolder>, bool), SonoraError> {
        let url = self.api_url(&format!(
            "/x/v3/fav/folder/collected/list?up_mid={mid}&pn={page}&ps=20"
        ));
        let data: CollectedListData = self.get_json(&url).await?;
        let now = now_unix_secs() as i64;
        let offset = (page.saturating_sub(1) as i64) * 20;
        let folders = data
            .list
            .into_iter()
            .enumerate()
            .map(|(i, f)| {
                let kind = if f.folder_type == 21 {
                    FolderKind::Season
                } else {
                    FolderKind::Collected
                };
                raw_folder_to_dto(f, kind, mid, offset + i as i64, now)
            })
            .collect();
        Ok((folders, data.has_more))
    }

    pub async fn list_folder_resources(
        &self,
        media_id: i64,
        page: u32,
    ) -> Result<(Vec<FolderTrackItem>, bool), SonoraError> {
        let url = self.api_url(&format!(
            "/x/v3/fav/resource/list?media_id={media_id}&pn={page}&ps=20&order=mtime&type=0&platform=web"
        ));
        let data: ResourceListData = self.get_json(&url).await?;
        let now = now_unix_secs() as i64;
        let offset = (page.saturating_sub(1) as i64) * 20;
        let items = map_raw_medias(data.medias, offset, now);
        Ok((items, data.has_more))
    }

    pub async fn list_season_resources(
        &self,
        season_id: i64,
        page: u32,
    ) -> Result<(Vec<FolderTrackItem>, bool), SonoraError> {
        let url = self.api_url(&format!(
            "/x/space/fav/season/list?season_id={season_id}&pn={page}&ps=20"
        ));
        let data: ResourceListData = self.get_json(&url).await?;
        let now = now_unix_secs() as i64;
        let offset = (page.saturating_sub(1) as i64) * 20;
        let items = map_raw_medias(data.medias, offset, now);
        Ok((items, data.has_more))
    }

    pub async fn create_folder(
        &self,
        title: &str,
        intro: &str,
        is_private: bool,
    ) -> Result<FavFolder, SonoraError> {
        let csrf = self.require_csrf().await?;
        let form = vec![
            ("title".into(), title.to_string()),
            ("intro".into(), intro.to_string()),
            ("privacy".into(), if is_private { "1" } else { "0" }.into()),
            ("csrf".into(), csrf),
        ];
        let url = self.api_url("/x/v3/fav/folder/add");
        let resp: CreatedFolderResp = self.post_form_json(&url, &form).await?;
        Ok(FavFolder {
            media_id: resp.id,
            owner_mid: resp.mid,
            account_mid: resp.mid,
            kind: FolderKind::Created,
            title: resp.title,
            intro: resp.intro,
            cover_url: None,
            cover_hash: None,
            media_count: 0,
            is_private: (resp.attr & 1) == 1,
            is_default: (resp.attr & 2) == 0,
            sort_order: 0,
            synced_at: now_unix_secs() as i64,
        })
    }

    pub async fn edit_folder(
        &self,
        media_id: i64,
        title: &str,
        intro: &str,
        is_private: bool,
    ) -> Result<(), SonoraError> {
        let csrf = self.require_csrf().await?;
        let form = vec![
            ("media_id".into(), media_id.to_string()),
            ("title".into(), title.to_string()),
            ("intro".into(), intro.to_string()),
            ("privacy".into(), if is_private { "1" } else { "0" }.into()),
            ("csrf".into(), csrf),
        ];
        let url = self.api_url("/x/v3/fav/folder/edit");
        let _: serde_json::Value = self.post_form_json(&url, &form).await?;
        Ok(())
    }

    pub async fn delete_folder(&self, media_id: i64) -> Result<(), SonoraError> {
        let csrf = self.require_csrf().await?;
        let form = vec![
            ("media_ids".into(), media_id.to_string()),
            ("csrf".into(), csrf),
        ];
        let url = self.api_url("/x/v3/fav/folder/del");
        let _: serde_json::Value = self.post_form_json(&url, &form).await?;
        Ok(())
    }

    pub async fn deal_resource(
        &self,
        aid: i64,
        add_media_ids: &[i64],
        del_media_ids: &[i64],
    ) -> Result<(), SonoraError> {
        let csrf = self.require_csrf().await?;
        let add_str = add_media_ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let del_str = del_media_ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let form = vec![
            ("rid".into(), aid.to_string()),
            ("type".into(), "2".into()),
            ("add_media_ids".into(), add_str),
            ("del_media_ids".into(), del_str),
            ("csrf".into(), csrf),
        ];
        let url = self.api_url("/x/v3/fav/resource/deal");
        let _: serde_json::Value = self.post_form_json(&url, &form).await?;
        Ok(())
    }
}

fn map_raw_medias(medias: Option<Vec<RawMedia>>, offset: i64, now: i64) -> Vec<FolderTrackItem> {
    medias
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(idx, m)| {
            let bvid = if m.bvid.is_empty() { m.bv_id } else { m.bvid };
            if bvid.is_empty() {
                return None;
            }
            let (owner_mid, owner_name) = m.upper.map(|u| (u.mid, u.name)).unwrap_or_default();
            let is_invalid = m.attr == 9;
            Some(FolderTrackItem {
                track: Track {
                    bvid,
                    aid: m.id,
                    title: m.title,
                    owner_mid,
                    owner_name,
                    cover_url: normalize_cover(&m.cover),
                    cover_hash: None,
                    duration_sec: m.duration,
                    page_count: m.page.max(1),
                    is_invalid,
                    palette: None,
                    updated_at: now,
                },
                position: offset + idx as i64,
                fav_time: m.fav_time,
            })
        })
        .collect()
}

fn raw_folder_to_dto(
    f: RawFolder,
    kind: FolderKind,
    account_mid: i64,
    sort_order: i64,
    synced_at: i64,
) -> FavFolder {
    FavFolder {
        media_id: f.id,
        owner_mid: f.mid,
        account_mid,
        kind,
        title: f.title,
        intro: f.intro,
        cover_url: if f.cover.is_empty() {
            None
        } else {
            Some(normalize_cover(&f.cover))
        },
        cover_hash: None,
        media_count: f.media_count,
        is_private: (f.attr & 1) == 1,
        is_default: kind == FolderKind::Created && (f.attr & 2) == 0,
        sort_order,
        synced_at,
    }
}

fn normalize_cover(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_lists_and_fields_deserialize_safely() {
        let collected: CollectedListData =
            serde_json::from_str(r#"{"list": null, "has_more": null}"#).unwrap();
        assert!(collected.list.is_empty());
        assert!(!collected.has_more);

        let created: CreatedListData = serde_json::from_str(r#"{"list": null}"#).unwrap();
        assert!(created.list.is_empty());
    }

    #[test]
    fn season_type_and_bv_id_fallback_parse() {
        let collected: CollectedListData = serde_json::from_str(
            r#"{"list": [{"id": 123, "mid": 1, "type": 21, "title": "合集"}], "has_more": false}"#,
        )
        .unwrap();
        assert_eq!(collected.list[0].folder_type, 21);
        let dto = raw_folder_to_dto(
            collected.list.into_iter().next().unwrap(),
            FolderKind::Season,
            999,
            0,
            100,
        );
        assert_eq!(dto.kind, FolderKind::Season);
        assert_eq!(dto.account_mid, 999);
        assert!(!dto.is_default);

        let res: ResourceListData = serde_json::from_str(
            r#"{"medias": [{"id": 1, "bv_id": "BV1LEGACY123", "title": "Old", "duration": 90}], "has_more": false}"#,
        )
        .unwrap();
        let mapped = map_raw_medias(res.medias, 0, 100);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].track.bvid, "BV1LEGACY123");
    }
}
