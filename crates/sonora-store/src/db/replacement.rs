use super::*;

type Tx<'a> = sqlx::Transaction<'a, Sqlite>;
// Column names and predicates are compiled constants. Journal values are always bound.
const TABLES: [(&str, &str, &str); 5] = [
    (
        "local_favorites",
        "bvid,cid,aid,added_at",
        "bvid IN (?1,?2)",
    ),
    (
        "track_clips",
        "track_key,bvid,cid,segments_json,updated_at",
        "track_key IN (?2||':0',?2||':'||?3)",
    ),
    (
        "lyrics_cache",
        "track_key,source,format,content,offset_ms,updated_at",
        "track_key=?2||':'||?3",
    ),
    (
        "lyrics_user_drafts",
        "track_key,format,content,offset_ms,updated_at",
        "track_key=?2||':'||?3",
    ),
    (
        "lyrics_revisions",
        "id,track_key,source,format,content,offset_ms,note,created_at",
        "track_key=?2||':'||?3",
    ),
];
pub(super) async fn snapshot(
    tx: &mut Tx<'_>,
    old: &str,
    new: &str,
    cid: i64,
) -> Result<Vec<String>, SonoraError> {
    let mut rows = Vec::new();
    for (table, cols, filter) in TABLES {
        let sql=format!("SELECT json_group_array(json_array({cols})) FROM (SELECT {cols} FROM {table} WHERE {filter} AND ?1 IS NOT NULL AND ?3>=0 ORDER BY 1)");
        rows.push(
            sqlx::query_scalar(&sql)
                .bind(old)
                .bind(new)
                .bind(cid)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?,
        );
    }
    Ok(rows)
}

impl Database {
    pub async fn undo_replacement(&self) -> Result<usize, SonoraError> {
        let _guard = self.playlist_write_lock.lock().await;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let (old, new, cid, items, before, after): (String, String, i64, String, String, String) =
            sqlx::query_as("SELECT old,new,cid,items,prev,next FROM replacement_undo WHERE id=1")
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?
                .ok_or_else(|| SonoraError::NotFound("没有可撤销的替换".into()))?;
        let conflict =
            || SonoraError::InvalidInput("替换后的数据已变化，为保留新编辑无法撤销".into());
        let saved: Vec<String> = serde_json::from_str(&before).map_err(|_| conflict())?;
        let expected: Vec<String> = serde_json::from_str(&after).map_err(|_| conflict())?;
        if saved.len() != TABLES.len()
            || expected != replacement::snapshot(&mut tx, &old, &new, cid).await?
        {
            return Err(conflict());
        }
        let ids: Vec<(String, i64)> = serde_json::from_str(&items).map_err(|_| conflict())?;
        for (item, part) in &ids {
            let n = sqlx::query(
                "UPDATE local_playlist_items SET bvid=?,cid=? WHERE item_id=? AND bvid=? AND cid=?",
            )
            .bind(&old)
            .bind(part)
            .bind(item)
            .bind(&new)
            .bind(cid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            if n.rows_affected() != 1 {
                return Err(conflict());
            }
        }
        for (i, (table, cols, filter)) in TABLES.into_iter().enumerate() {
            if saved[i] == expected[i] {
                continue;
            }
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE {filter} AND ?1 IS NOT NULL AND ?3>=0"
            ))
            .bind(&old)
            .bind(&new)
            .bind(cid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            let fields = cols
                .split(',')
                .enumerate()
                .map(|(i, _)| format!("json_extract(value,'$[{i}]')"))
                .collect::<Vec<_>>()
                .join(",");
            sqlx::query(&format!(
                "INSERT INTO {table}({cols}) SELECT {fields} FROM json_each(?)"
            ))
            .bind(&saved[i])
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        sqlx::query("DELETE FROM replacement_undo")
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(ids.len())
    }
}
