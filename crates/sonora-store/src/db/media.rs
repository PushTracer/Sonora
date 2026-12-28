use super::*;
pub type ListeningRow = (i64, String, i64, String, String, i64);
impl Database {
    pub async fn record_listen(
        &self,
        t: &sonora_shared::PlayableTrack,
        ts: i64,
        us: i64,
    ) -> Result<(), SonoraError> {
        if us <= 0 {
            return Ok(());
        }
        sqlx::query("INSERT INTO listening VALUES(?,?,?,?,?,?) ON CONFLICT(bucket,bvid,cid) DO UPDATE SET played_us=played_us+excluded.played_us")
         .bind(ts.div_euclid(60)*60).bind(&t.bvid).bind(t.cid).bind(&t.title).bind(&t.owner_name).bind(us).execute(&self.pool).await.map_err(db_err)?;
        Ok(())
    }
    pub async fn listening(
        &self,
        start: i64,
        end: i64,
        clear: bool,
    ) -> Result<Vec<ListeningRow>, SonoraError> {
        if end <= start || end.saturating_sub(start) > 367 * 86400 {
            return Err(SonoraError::InvalidInput("年份范围无效".into()));
        }
        if clear {
            sqlx::query("DELETE FROM listening WHERE bucket>=? AND bucket<?")
                .bind(start)
                .bind(end)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
            return Ok(Vec::new());
        }
        sqlx::query_as("SELECT bucket,bvid,cid,title,artist,played_us FROM listening WHERE bucket>=? AND bucket<? ORDER BY bucket").bind(start).bind(end).fetch_all(&self.pool).await.map_err(db_err)
    }

    pub async fn index_audio(
        &self,
        root: &str,
        files: Vec<(Track, String)>,
        now: i64,
    ) -> Result<(usize, usize), SonoraError> {
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let mut pos: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position)+1,0) FROM local_playlist_items WHERE playlist_id=?",
        )
        .bind(DEFAULT_LIBRARY_ID)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        let mut added = 0;
        let mut moved = 0;
        for (t, path) in files {
            sqlx::query("INSERT OR IGNORE INTO tracks(bvid,aid,title,owner_mid,owner_name,cover_url,cover_hash,duration_sec,page_count,updated_at) VALUES(?,0,?,0,?,'',?,?,1,?)").bind(&t.bvid).bind(t.title).bind(t.owner_name).bind(t.cover_hash).bind(t.duration_sec).bind(now).execute(&mut *tx).await.map_err(db_err)?;
            sqlx::query("INSERT OR IGNORE INTO track_parts(bvid,cid,page_num,part_title,duration_sec) VALUES(?,1,1,'',?)").bind(&t.bvid).bind(t.duration_sec).execute(&mut *tx).await.map_err(db_err)?;
            moved += sqlx::query("UPDATE local_media SET root=?,path=? WHERE bvid=? AND path<>?")
                .bind(root)
                .bind(&path)
                .bind(&t.bvid)
                .bind(&path)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?
                .rows_affected() as usize;
            sqlx::query("INSERT OR IGNORE INTO local_media VALUES(?,?,?)")
                .bind(&t.bvid)
                .bind(root)
                .bind(path)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            if sqlx::query("INSERT INTO local_playlist_items(item_id,playlist_id,bvid,cid,position,added_at) SELECT ?1,?2,?3,1,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM local_playlist_items WHERE playlist_id=?2 AND bvid=?3)").bind(generate_stable_item_id()).bind(DEFAULT_LIBRARY_ID).bind(t.bvid).bind(pos).bind(now).execute(&mut *tx).await.map_err(db_err)?.rows_affected()>0{
                pos+=1;added+=1;
            }
        }
        tx.commit().await.map_err(db_err)?;
        Ok((added, moved))
    }
    pub async fn link_offline(
        &self,
        bv: &str,
        cid: i64,
        local: Option<String>,
    ) -> Result<(), SonoraError> {
        if let Some(id) = local {
            sqlx::query("INSERT OR REPLACE INTO offline_links VALUES(?,?,?)")
                .bind(bv)
                .bind(cid)
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        } else {
            sqlx::query("DELETE FROM offline_links WHERE bvid=? AND cid=?")
                .bind(bv)
                .bind(cid)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        }
        Ok(())
    }
    pub async fn local_choices(&self) -> Result<Vec<(String, String)>, SonoraError> {
        sqlx::query_as("SELECT t.bvid,t.title||' · '||t.owner_name FROM tracks t JOIN local_media m ON m.bvid=t.bvid ORDER BY t.title").fetch_all(&self.pool).await.map_err(db_err)
    }
    pub async fn audio_location(
        &self,
        id: &str,
        cid: i64,
    ) -> Result<Option<(String, String)>, SonoraError> {
        sqlx::query_as("SELECT root,path FROM local_media WHERE bvid=?1 OR bvid=(SELECT local FROM offline_links WHERE bvid=?1 AND cid=?2)").bind(id).bind(cid).fetch_optional(&self.pool).await.map_err(db_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn replay_across_local_year_and_cleanup() {
        let db = Database::open_in_memory().await.unwrap();
        let t = sonora_shared::PlayableTrack {
            bvid: "local_a".into(),
            cid: 1,
            title: "A".into(),
            owner_name: "B".into(),
            aid: 0,
            part_title: None,
            cover_hash: None,
            cover_url: String::new(),
            duration_sec: 30,
            clip_segments: vec![],
        };
        let boundary = 1798761600 - 8 * 3600;
        for ts in [boundary - 1, boundary, boundary + 1] {
            db.record_listen(&t, ts, 750000).await.unwrap()
        }
        assert_eq!(
            db.listening(boundary, boundary + 60, false).await.unwrap()[0].5,
            1500000
        );
        db.listening(boundary, boundary + 60, true).await.unwrap();
        assert_eq!(
            db.listening(boundary - 60, boundary + 60, false)
                .await
                .unwrap()[0]
                .5,
            750000
        );
    }
    #[tokio::test]
    async fn rescan_relocates_and_preserves_fallback() {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(0).await.unwrap();
        let t = Track {
            bvid: "local_test".into(),
            title: "Song".into(),
            owner_name: "A".into(),
            cover_hash: None,
            cover_url: String::new(),
            duration_sec: 5,
            owner_mid: 0,
            aid: 0,
            page_count: 1,
            palette: None,
            is_invalid: false,
            updated_at: 1,
        };
        assert_eq!(
            db.index_audio("a", vec![(t.clone(), "a/file".into()); 2], 1)
                .await
                .unwrap(),
            (1, 0)
        );
        db.link_offline("BVx", 3, Some(t.bvid.clone()))
            .await
            .unwrap();
        assert_eq!(
            db.index_audio("b", vec![(t, "b/file".into())], 2)
                .await
                .unwrap(),
            (0, 1)
        );
        assert_eq!(
            db.audio_location("BVx", 3).await.unwrap().unwrap().1,
            "b/file"
        );
        assert!(db.audio_location("BVx", 4).await.unwrap().is_none());
        assert_eq!(
            db.get_local_playlist_items(DEFAULT_LIBRARY_ID)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}
