use super::*;

const PAGE_SIZE: i64 = 50;

#[derive(serde::Serialize)]
pub struct HistoryPage {
    pub entries: Vec<PlayHistoryEntry>,
    pub total: i64,
    pub tracks: i64,
    pub owners: i64,
    pub through_id: i64,
    pub page: i64,
    pub pages: i64,
}

// Use literal substring matching: '%' and '_' in song titles are ordinary text.
const FILTER: &str = " WHERE id <= ?1 AND (?2 = '' OR instr(lower(title), lower(?2)) > 0
    OR instr(lower(owner_name), lower(?2)) > 0 OR instr(lower(bvid), lower(?2)) > 0)";

impl Database {
    pub async fn history_page(
        &self,
        search: &str,
        page: i64,
        through_id: Option<i64>,
    ) -> Result<HistoryPage, SonoraError> {
        let search = search.trim();
        if search.len() > 1024 {
            return Err(SonoraError::InvalidInput("搜索内容过长".into()));
        }
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let newest: i64 = sqlx::query_scalar("SELECT coalesce(max(id),0) FROM play_history")
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
        let through_id = through_id.unwrap_or(newest).clamp(0, newest);
        let summary = format!(
            "SELECT count(*), count(DISTINCT bvid || ':' || cid),
            count(DISTINCT nullif(trim(owner_name),'')) FROM play_history{FILTER}"
        );
        let (total, tracks, owners): (i64, i64, i64) = sqlx::query_as(&summary)
            .bind(through_id)
            .bind(search)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
        let pages = ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
        let page = page.clamp(1, pages);
        let query = format!(
            "SELECT id,bvid,cid,title,owner_name,cover_hash,played_at
            FROM play_history{FILTER} ORDER BY played_at DESC, id DESC LIMIT ?3 OFFSET ?4"
        );
        let entries = sqlx::query(&query)
            .bind(through_id)
            .bind(search)
            .bind(PAGE_SIZE)
            .bind((page - 1) * PAGE_SIZE)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?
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
            .collect();
        tx.commit().await.map_err(db_err)?;
        Ok(HistoryPage {
            entries,
            total,
            tracks,
            owners,
            through_id,
            page,
            pages,
        })
    }

    /// Clear only the reviewed snapshot. A new play arriving during confirmation survives.
    pub async fn delete_history(
        &self,
        ids: &[i64],
        all: bool,
        through_id: i64,
    ) -> Result<u64, SonoraError> {
        if all != ids.is_empty()
            || ids.len() > PAGE_SIZE as usize
            || through_id <= 0
            || ids.iter().any(|&id| id <= 0 || id > through_id)
        {
            return Err(SonoraError::InvalidInput("请选择要删除的播放记录".into()));
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let mut q = QueryBuilder::<Sqlite>::new("DELETE FROM play_history WHERE id <= ");
        q.push_bind(through_id);
        if !all {
            q.push(" AND id IN (");
            let mut args = q.separated(",");
            for id in ids {
                args.push_bind(*id);
            }
            q.push(")");
        }
        let removed = q
            .build()
            .execute(&mut *tx)
            .await
            .map_err(db_err)?
            .rows_affected();
        if removed > 0 {
            sqlx::query("DELETE FROM track_play_stats")
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            sqlx::query("INSERT INTO track_play_stats (bvid,cid,play_count,last_played_at)
                SELECT bvid,cid,count(*),max(played_at) FROM play_history WHERE cid>0 GROUP BY bvid,cid
                UNION ALL SELECT bvid,0,count(*),max(played_at) FROM play_history GROUP BY bvid")
                .execute(&mut *tx).await.map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn l09_snapshot_paging_search_and_stats() {
        let db = Database::open_in_memory().await.unwrap();
        for i in 0..51 {
            db.add_play_history("BV1ABC", i % 2 + 1, "夜曲", "Artist", None, 100)
                .await
                .unwrap();
        }
        let first = db.history_page("artist", 1, None).await.unwrap();
        assert_eq!(
            (first.total, first.tracks, first.owners, first.pages),
            (51, 2, 1, 2)
        );
        assert_eq!(first.entries.len(), 50);
        db.add_play_history("BV2XYZ", 0, "100%_Live", "other", None, 101)
            .await
            .unwrap();
        let second = db
            .history_page("夜曲", 2, Some(first.through_id))
            .await
            .unwrap();
        assert_eq!(second.entries[0].id, 1);
        assert_eq!(db.history_page("%_", 1, None).await.unwrap().total, 1);
        assert_eq!(db.history_page("bv1", 1, None).await.unwrap().total, 51);
        assert_eq!(
            db.history_page("", 2, Some(first.through_id))
                .await
                .unwrap()
                .entries
                .len(),
            1
        );
        assert!(db.delete_history(&[], false, 51).await.is_err());
        assert!(db.delete_history(&[1], true, 51).await.is_err());
        assert!(db.delete_history(&[52], false, 51).await.is_err());
        assert_eq!(db.delete_history(&[50, 51], false, 51).await.unwrap(), 2);
        let counts: Vec<i64> = sqlx::query_scalar(
            "SELECT play_count FROM track_play_stats WHERE bvid='BV1ABC' ORDER BY cid",
        )
        .fetch_all(&db.pool)
        .await
        .unwrap();
        assert_eq!(counts, [49, 25, 24]);
        assert_eq!(db.delete_history(&[], true, 51).await.unwrap(), 49);
        let remaining = db.history_page("", 2, None).await.unwrap();
        assert_eq!(
            (remaining.total, remaining.page, remaining.entries[0].id),
            (1, 1, 52)
        );
        assert_eq!(db.delete_history(&[], true, 52).await.unwrap(), 1);
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM track_play_stats")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
