use super::*;
use std::io::Write;

fn summary<'a>(
    section: Section,
    details: String,
    entries: impl Iterator<Item = (&'a str, bool)>,
) -> Summary {
    let mut s = Summary {
        section,
        details,
        total: 0,
        conflicts: 0,
        examples: vec![],
    };
    for (label, conflict) in entries {
        s.total += 1;
        if conflict {
            s.conflicts += 1;
            if s.examples.len() < 3 {
                s.examples.push(label.chars().take(50).collect());
            }
        }
    }
    s
}

fn lyric_keys(l: &Lyrics) -> BTreeSet<&str> {
    l.active
        .iter()
        .map(|v| v.track_key.as_str())
        .chain(l.drafts.iter().map(|v| v.track_key.as_str()))
        .chain(l.revisions.iter().map(|v| v.track_key.as_str()))
        .collect()
}

impl Data {
    fn summaries(&self, local: &Self, settings_exist: bool) -> Vec<Summary> {
        let mut out = Vec::new();
        if let (Some(l), Some(old)) = (&self.library, &local.library) {
            let lists: HashSet<_> = old.playlists.iter().map(|v| &v.id).collect();
            let smart: HashSet<_> = old.smart.iter().map(|v| &v.id).collect();
            let fav: HashSet<_> = old.favorites.iter().map(|v| &v.bvid).collect();
            let incoming: HashSet<_> = l.playlists.iter().map(|v| &v.id).collect();
            let affected = old
                .items
                .iter()
                .filter(|i| incoming.contains(&i.playlist_id))
                .count();
            let titles: HashSet<_> = old.playlists.iter().map(|v| v.title.trim()).collect();
            let same_name = l
                .playlists
                .iter()
                .filter(|p| !lists.contains(&p.id) && titles.contains(p.title.trim()))
                .count();
            let note = if same_name > 0 {
                format!("另有 {same_name} 个同名但 ID 不同的曲库，会独立添加。")
            } else {
                String::new()
            };
            out.push(summary(Section::Library,
                format!("{} 个曲库，{} 首，{} 个智能歌单，{} 个收藏，{} 张自定义封面。替换将重写同 ID 曲库中原有的 {affected} 条记录。{note}",l.playlists.len(),l.items.len(),l.smart.len(),l.favorites.len(),l.covers.len()),
                l.playlists.iter().map(|p|(p.title.as_str(),lists.contains(&p.id)))
                    .chain(l.smart.iter().map(|p|(p.title.as_str(),smart.contains(&p.id))))
                    .chain(l.favorites.iter().map(|p|(p.bvid.as_str(),fav.contains(&p.bvid))))));
        }
        if let (Some(l), Some(old)) = (&self.lyrics, &local.lyrics) {
            let keys = lyric_keys(old);
            out.push(summary(
                Section::Lyrics,
                format!(
                    "{} 份当前歌词，{} 份草稿，{} 条历史版本",
                    l.active.len(),
                    l.drafts.len(),
                    l.revisions.len()
                ),
                lyric_keys(l).into_iter().map(|k| (k, keys.contains(k))),
            ));
        }
        if let (Some(v), Some(old)) = (&self.clips, &local.clips) {
            let keys: HashSet<_> = old.iter().map(|c| &c.track_key).collect();
            out.push(summary(
                Section::Clips,
                format!("{} 组时间码", v.len()),
                v.iter()
                    .map(|c| (c.track_key.as_str(), keys.contains(&c.track_key))),
            ));
        }
        if let (Some(v), Some(old)) = (&self.themes, &local.themes) {
            let keys: HashSet<_> = old.iter().map(|t| &t.id).collect();
            out.push(summary(
                Section::Themes,
                format!("{} 个自定义或已安装主题", v.len()),
                v.iter().map(|t| (t.name.as_str(), keys.contains(&t.id))),
            ));
        }
        if let Some(s) = &self.settings {
            out.push(summary(
                Section::Settings,
                format!(
                    "含音效、缓存、界面及自动检查更新（{}）",
                    if s.auto_update { "开" } else { "关" }
                ),
                std::iter::once(("应用设置", settings_exist)),
            ));
        }
        out
    }
}

impl Table {
    // Bind a JSON array as one parameter; sqlite handles large libraries without
    // hitting its bound-variable limit or issuing a database call for each row.
    async fn write<T: Serialize>(
        &self,
        conn: &mut SqliteConnection,
        rows: &[T],
        replace: bool,
    ) -> Result<u64> {
        if rows.is_empty() {
            return Ok(0);
        }
        let cols: Vec<_> = self
            .1
            .split_whitespace()
            .filter(|c| !(self.0 == "lyrics_revisions" && *c == "id"))
            .collect();
        let values = cols
            .iter()
            .map(|c| {
                format!(
                    "json_extract(value,'$.{}')",
                    c.strip_suffix("_json").unwrap_or(c)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let clause = if self.0 == "local_playlist_items" || self.0 == "lyrics_revisions" {
            String::new()
        } else if replace {
            let set = cols
                .iter()
                .skip(1)
                .map(|c| format!("{c}=excluded.{c}"))
                .collect::<Vec<_>>()
                .join(",");
            format!(" ON CONFLICT({}) DO UPDATE SET {set}", cols[0])
        } else {
            " ON CONFLICT DO NOTHING".to_string()
        };
        let sql = format!(
            "INSERT INTO {} ({}) SELECT {values} FROM json_each(?1) WHERE true{clause}",
            self.0,
            cols.join(",")
        );
        Ok(sqlx::query(&sql)
            .bind(json(rows)?)
            .execute(conn)
            .await
            .map_err(db_err)?
            .rows_affected())
    }
}

impl Library {
    async fn write(
        &mut self,
        conn: &mut SqliteConnection,
        local: &Library,
        policy: Policy,
    ) -> Result<u64> {
        let existing: HashSet<_> = local.playlists.iter().map(|p| p.id.as_str()).collect();
        let mut next = HashMap::new();
        let ids: HashMap<_, _> = local
            .items
            .iter()
            .map(|i| (&i.item_id, &i.playlist_id))
            .collect();
        let mut seen = HashSet::new();
        for i in &local.items {
            next.insert(i.playlist_id.clone(), i.position + 1);
            seen.insert((
                i.playlist_id.clone(),
                i.bvid.clone(),
                i.cid,
                i.segment_id.clone(),
            ));
        }
        let replace = policy == Policy::Replace;
        let incoming: HashSet<_> = self.playlists.iter().map(|p| p.id.as_str()).collect();
        if self.items.iter().any(|i| {
            ids.get(&i.item_id)
                .is_some_and(|pid| *pid != &i.playlist_id)
        }) {
            return Err(invalid("曲目 ID 已属于另一个曲库，无法安全导入"));
        }
        if replace {
            let list_ids: Vec<_> = incoming.into_iter().collect();
            sqlx::query("DELETE FROM local_playlist_items WHERE playlist_id IN (SELECT value FROM json_each(?))")
                .bind(json(&list_ids)?).execute(&mut *conn).await.map_err(db_err)?;
        } else {
            self.items.retain_mut(|i| {
                if !existing.contains(i.playlist_id.as_str()) {
                    return true;
                }
                if policy == Policy::Skip
                    || ids.contains_key(&i.item_id)
                    || !seen.insert((
                        i.playlist_id.clone(),
                        i.bvid.clone(),
                        i.cid,
                        i.segment_id.clone(),
                    ))
                {
                    return false;
                }
                let pos = next.entry(i.playlist_id.clone()).or_insert(0);
                i.position = *pos;
                *pos += 1;
                true
            });
        }
        // Do not change a cached video's metadata when importing other playlists.
        let mut n = LISTS.write(conn, &self.playlists, replace).await?;
        n += SMART.write(conn, &self.smart, replace).await?;
        n += FAVORITES.write(conn, &self.favorites, replace).await?;
        let needed: HashSet<_> = self
            .items
            .iter()
            .map(|i| &i.bvid)
            .chain(self.favorites.iter().map(|f| &f.bvid))
            .collect();
        self.tracks.retain(|v| needed.contains(&v.bvid));
        self.parts.retain(|p| needed.contains(&p.bvid));
        n += TRACKS.write(conn, &self.tracks, false).await?;
        n += PARTS.write(conn, &self.parts, false).await?;
        n += ITEMS.write(conn, &self.items, false).await?;
        Ok(n)
    }
}

impl Lyrics {
    async fn write(
        &mut self,
        conn: &mut SqliteConnection,
        local: &Lyrics,
        policy: Policy,
    ) -> Result<u64> {
        let replace = policy == Policy::Replace;
        if policy == Policy::Skip {
            let keys = lyric_keys(local);
            self.active.retain(|v| !keys.contains(v.track_key.as_str()));
            self.drafts.retain(|v| !keys.contains(v.track_key.as_str()));
            self.revisions
                .retain(|v| !keys.contains(v.track_key.as_str()));
        }
        // IDs are database-local. Preserve independent revisions and deduplicate
        // by their full contents, including timestamps, instead of the row ID.
        let revision_key = |v: &LyricsRevision| {
            let mut key = v.clone();
            key.id = 0;
            json(&key)
        };
        let mut keys = local
            .revisions
            .iter()
            .map(revision_key)
            .collect::<Result<HashSet<_>>>()?;
        let mut additions = Vec::new();
        for rev in &self.revisions {
            if keys.insert(revision_key(rev)?) {
                additions.push(rev);
            }
        }
        let mut n = REVISIONS.write(conn, &additions, false).await?;
        n += ACTIVE.write(conn, &self.active, replace).await?;
        n += DRAFTS.write(conn, &self.drafts, replace).await?;
        Ok(n)
    }
}

async fn save_setting<T: Serialize>(
    conn: &mut SqliteConnection,
    key: &str,
    value: &T,
) -> Result<()> {
    sqlx::query("INSERT INTO app_settings(key,value_json,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at")
        .bind(key).bind(json(value)?).bind(now_unix_secs()).execute(conn).await.map_err(db_err)?;
    Ok(())
}

struct CreatedFiles(Vec<PathBuf>);
impl Drop for CreatedFiles {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl CreatedFiles {
    fn install(&mut self, lib: &Library, cache: &CacheManager) -> Result<()> {
        for key in cover_keys(lib) {
            for (s, dim) in lib.covers[key].iter().zip(SIZES) {
                let bytes = STANDARD.decode(s).map_err(|_| invalid("封面编码无效"))?;
                let path = cache.cover_path(key, dim);
                let io_err = |e| SonoraError::Cache(format!("无法恢复自定义封面：{e}"));
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(mut file) => {
                        self.0.push(path);
                        file.write_all(&bytes).map_err(io_err)?;
                        file.sync_all().map_err(io_err)?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        if std::fs::read(&path).map_err(io_err)? != bytes {
                            return Err(invalid("同一自定义封面标识对应不同图片，已停止导入"));
                        }
                    }
                    Err(e) => return Err(io_err(e)),
                }
            }
        }
        Ok(())
    }
}

async fn existing(
    conn: &mut SqliteConnection,
    data: &Data,
    env: &Envelope,
    files: &[ThemeManifest],
) -> Result<(Data, bool, String)> {
    let local = Data::read(conn, None, &data.scope(), files).await?;
    let exists:bool=data.settings.is_some() && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM app_settings WHERE key IN ('app_settings','update_preferences'))")
        .fetch_one(conn).await.map_err(db_err)?;
    let token = digest(&json(&(&env.sha256, &local, exists))?);
    Ok((local, exists, token))
}

impl Database {
    pub async fn preview_backup(&self, text: &str, files: &[ThemeManifest]) -> Result<Preview> {
        let (env, data) = Envelope::parse(text)?;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let (local, exists, token) = existing(&mut tx, &data, &env, files).await?;
        tx.commit().await.map_err(db_err)?;
        Ok(Preview {
            app_version: env.app_version,
            created_at: env.created_at,
            sections: data.summaries(&local, exists),
            token,
        })
    }

    pub async fn import_backup(
        &self,
        cache: &CacheManager,
        text: &str,
        files: &[ThemeManifest],
        scope: &[Section],
        policy: Policy,
        token: &str,
    ) -> Result<Receipt> {
        let (env, mut data) = Envelope::parse(text)?;
        let _lock = self.playlist_write_lock.lock().await;
        // Reserve the SQLite writer before re-checking the preview. VACUUM INTO
        // uses another read connection in WAL mode and sees the same pre-import data.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let (local, exists, current) = existing(&mut tx, &data, &env, files).await?;
        if token != current {
            return Err(invalid("备份或本机数据已变化，请重新预览后再导入"));
        }
        data.select(scope)?;
        let backup_path = if let Some(path) = &self.db_path {
            let dir = Self::backup_dir_for(path);
            let dest = dir.join(format!(
                "pre-import-{}.db",
                super::super::generate_stable_item_id()
            ));
            Some(self.create_consistent_backup(&dest).await?)
        } else {
            None
        };

        let replace = policy == Policy::Replace;
        let mut written = 0;
        if let (Some(v), Some(old)) = (&mut data.library, &local.library) {
            written += v.write(&mut tx, old, policy).await?;
        }
        if let (Some(v), Some(old)) = (&mut data.lyrics, &local.lyrics) {
            written += v.write(&mut tx, old, policy).await?;
        }
        if let Some(v) = &data.clips {
            written += CLIPS.write(&mut tx, v, replace).await?;
        }
        if let (Some(themes), Some(old)) = (&data.themes, &local.themes) {
            let ids: HashSet<_> = old.iter().map(|t| &t.id).collect();
            for t in themes {
                if !replace && ids.contains(&t.id) {
                    continue;
                }
                sqlx::query("INSERT INTO installed_themes(id,manifest_json,installed_at,updated_at) VALUES(?1,?2,?3,?3) ON CONFLICT(id) DO UPDATE SET manifest_json=excluded.manifest_json,source_url=NULL,updated_at=excluded.updated_at")
                    .bind(&t.id).bind(json(t)?).bind(now_unix_secs()).execute(&mut *tx).await.map_err(db_err)?;
                written += 1;
            }
        }
        if let Some(mut s) = data.settings.filter(|_| replace || !exists) {
            let old: AppSettings = setting(&mut tx, "app_settings").await?;
            s.app.output_device_name = old.output_device_name;
            s.app.sync_remote_favorite_on_heart = old.sync_remote_favorite_on_heart;
            save_setting(&mut tx, "app_settings", &s.app).await?;
            let mut prefs: UpdatePreferences = setting(&mut tx, UPDATE_PREFERENCES_KEY).await?;
            prefs.enabled = s.auto_update;
            save_setting(&mut tx, UPDATE_PREFERENCES_KEY, &prefs).await?;
            written += 1;
        }
        let mut created = CreatedFiles(vec![]);
        if let Some(lib) = &data.library {
            created.install(lib, cache)?;
        }
        tx.commit().await.map_err(db_err)?;
        created.0.clear();
        Ok(Receipt {
            backup_path,
            written,
        })
    }
}
