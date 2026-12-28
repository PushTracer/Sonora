use super::*;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cut {
    pub title: String,
    pub cid: i64,
    pub start_ms: u64,
    pub end_ms: u64,
}

pub fn source_bv(id: &str) -> &str {
    id.strip_prefix("seg_")
        .and_then(|s| s.split_once('_'))
        .map_or(id, |(bv, _)| bv)
}

impl Database {
    pub async fn split_album(
        &self,
        bv: &str,
        title: &str,
        cuts: Vec<Cut>,
        now: i64,
    ) -> Result<LocalPlaylist, SonoraError> {
        let invalid = || SonoraError::InvalidInput("请核对视频、标题、分 P、时长和片段顺序".into());
        if !bv.starts_with("BV")
            || !bv.bytes().all(|b| b.is_ascii_alphanumeric())
            || title.trim().is_empty()
            || title.len() > 1024
            || !(1..=500).contains(&cuts.len())
        {
            return Err(invalid());
        }
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let album = generate_stable_item_id();
        sqlx::query("INSERT INTO local_playlists(id,title,description,created_at,updated_at) VALUES(?,?,?,?,?)").bind(&album).bind(title).bind(bv).bind(now).bind(now).execute(&mut *tx).await.map_err(db_err)?;
        let base: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position)+1,0) FROM local_playlist_items WHERE playlist_id=?",
        )
        .bind(DEFAULT_LIBRARY_ID)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        let mut ends = std::collections::HashMap::new();
        let count = cuts.len();
        for (pos, cut) in cuts.into_iter().enumerate() {
            let dur: i64 =
                sqlx::query_scalar("SELECT duration_sec FROM track_parts WHERE bvid=? AND cid=?")
                    .bind(bv)
                    .bind(cut.cid)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(invalid)?;
            if cut.title.trim().is_empty()
                || cut.title.len() > 1024
                || cut.cid <= 0
                || cut.start_ms < ends.insert(cut.cid, cut.end_ms).unwrap_or(0)
                || cut.end_ms.saturating_sub(cut.start_ms) < 500
                || cut.end_ms > (dur.max(0) as u64).saturating_mul(1000)
            {
                return Err(invalid());
            }
            let sid = generate_stable_item_id();
            let id = format!("seg_{bv}_{sid}");
            sqlx::query("INSERT INTO tracks(bvid,aid,title,owner_mid,owner_name,cover_url,cover_hash,duration_sec,page_count,palette_json,updated_at) SELECT ?,aid,?,owner_mid,owner_name,cover_url,cover_hash,?,1,palette_json,? FROM tracks WHERE bvid=?").bind(&id).bind(cut.title.trim()).bind(dur).bind(now).bind(bv).execute(&mut *tx).await.map_err(db_err)?;
            sqlx::query("INSERT INTO track_parts(bvid,cid,page_num,part_title,duration_sec) VALUES(?,?,1,?,?)").bind(&id).bind(cut.cid).bind(&cut.title).bind(dur).execute(&mut *tx).await.map_err(db_err)?;
            let segments = serde_json::json!([{"start_ms":cut.start_ms,"end_ms":cut.end_ms}]);
            sqlx::query("INSERT INTO track_clips(track_key,bvid,cid,segments_json,updated_at) VALUES(?,?,?,?,?)").bind(format!("{id}:{}",cut.cid)).bind(&id).bind(cut.cid).bind(segments.to_string()).bind(now).execute(&mut *tx).await.map_err(db_err)?;
            for (pid, start) in [(DEFAULT_LIBRARY_ID, base), (&album, 0)] {
                sqlx::query("INSERT INTO local_playlist_items(item_id,playlist_id,bvid,cid,segment_id,position,custom_album,added_at) VALUES(?,?,?,?,?,?,?,?)").bind(generate_stable_item_id()).bind(pid).bind(&id).bind(cut.cid).bind(&sid).bind(start+pos as i64).bind(title).bind(now).execute(&mut *tx).await.map_err(db_err)?;
            }
        }
        tx.commit().await.map_err(db_err)?;
        Ok(LocalPlaylist {
            id: album,
            title: title.to_owned(),
            description: bv.to_owned(),
            cover_hash: None,
            item_count: count as _,
            is_default: false,
            created_at: now,
            updated_at: now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn album_atomic_and_independent() {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(1).await.unwrap();
        let bv = "BV1234567890";
        sqlx::query("INSERT INTO tracks(bvid,aid,title,owner_mid,owner_name,cover_url,duration_sec,page_count,updated_at) VALUES(?,1,'test',1,'A','',50,2,1)").bind(bv).execute(&db.pool).await.unwrap();
        for cid in [1, 2] {
            sqlx::query("INSERT INTO track_parts VALUES(?,?,?,'test',25)")
                .bind(bv)
                .bind(cid)
                .bind(cid)
                .execute(&db.pool)
                .await
                .unwrap();
        }
        let cut = |cid, start_ms| Cut {
            cid,
            start_ms,
            end_ms: start_ms + 2000,
            title: format!("song {cid}"),
        };
        assert!(db
            .split_album(bv, "test", vec![cut(1, 0), cut(1, 1000)], 2)
            .await
            .is_err());
        assert!(db
            .get_local_playlist_items(DEFAULT_LIBRARY_ID)
            .await
            .unwrap()
            .is_empty());
        let pl = db
            .split_album(bv, "test", vec![cut(1, 0), cut(1, 2000), cut(2, 0)], 3)
            .await
            .unwrap();
        let rows = db.get_local_playlist_items(&pl.id).await.unwrap();
        assert_eq!(rows.len(), 3);
        let a = &rows[0].track.bvid;
        let b = &rows[1].track.bvid;
        assert_ne!(a, b);
        assert_eq!(source_bv(a), bv);
        db.delete_track_clip(a, 1).await.unwrap();
        assert_eq!(
            db.get_track_clip(b, 1).await.unwrap().unwrap().segments[0].start_ms,
            2000
        );
    }
}
