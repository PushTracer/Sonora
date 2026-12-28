use super::*;

impl Database {
    // Checkpoint only the currently playing identity and position. A full
    // session save clears the checkpoint in the same transaction.
    pub async fn checkpoint_position(
        &self,
        bvid: &str,
        cid: i64,
        pos: u64,
        now: i64,
    ) -> Result<(), SonoraError> {
        let raw = serde_json::to_string(&(bvid, cid, pos))
            .map_err(|e| SonoraError::Database(e.to_string()))?;
        sqlx::query("INSERT OR REPLACE INTO app_settings (key, value_json, updated_at) VALUES ('position_checkpoint', ?1, ?2)")
            .bind(raw).bind(now).execute(&self.pool).await.map_err(db_err)?;
        Ok(())
    }

    pub async fn get_playback_session(
        &self,
    ) -> Result<Option<PersistedPlaybackSession>, SonoraError> {
        let row = sqlx::query("SELECT value_json, (SELECT value_json FROM app_settings WHERE key='position_checkpoint') AS checkpoint FROM app_settings WHERE key = ?1")
            .bind(PLAYBACK_SESSION_KEY)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        let Some(r) = row else {
            return Ok(None);
        };
        let json: String = r.get("value_json");
        match serde_json::from_str::<PersistedPlaybackSession>(&json) {
            Ok(mut session) => {
                let raw: Option<String> = r.get("checkpoint");
                if let Some((bvid, cid, pos)) =
                    raw.and_then(|v| serde_json::from_str::<(String, i64, u64)>(&v).ok())
                {
                    if session
                        .current_index
                        .and_then(|i| session.items.get(i))
                        .is_some_and(|t| t.bvid == bvid && t.cid == cid)
                    {
                        session.position_ms = pos;
                    }
                }
                Ok(Some(session))
            }
            Err(_) => Ok(None),
        }
    }

    pub async fn save_playback_session(
        &self,
        session: &PersistedPlaybackSession,
        now: i64,
    ) -> Result<(), SonoraError> {
        let mut to_save = session.clone();
        to_save.updated_at = now;
        let json = serde_json::to_string(&to_save)
            .map_err(|e| SonoraError::Database(format!("playback session serialize error: {e}")))?;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query(
            r#"
            INSERT INTO app_settings (key, value_json, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(PLAYBACK_SESSION_KEY)
        .bind(json)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        sqlx::query("DELETE FROM app_settings WHERE key='position_checkpoint'")
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }
}
