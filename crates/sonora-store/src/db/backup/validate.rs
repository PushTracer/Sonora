use super::*;

fn key_ok(key: &str) -> bool {
    !key.trim().is_empty() && key.len() <= 256 && !key.chars().any(char::is_control)
}

fn unique<'a>(keys: impl Iterator<Item = &'a str>, label: &str) -> Result<()> {
    let mut seen = HashSet::new();
    for key in keys {
        if !key_ok(key) || !seen.insert(key) {
            return Err(invalid(format!("{label}的标识为空、重复或无效")));
        }
    }
    Ok(())
}

impl Envelope {
    pub(super) fn parse(text: &str) -> Result<(Self, Data)> {
        if text.len() > LIMIT {
            return Err(invalid("备份超过 32 MiB 上限"));
        }
        let env: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| invalid(format!("无法读取 Sonora 备份，请检查文件是否完整：{e}")))?;
        if env.source != FORMAT {
            return Err(invalid("来源不是 Sonora 备份"));
        }
        if env.version != VERSION {
            return Err(invalid(format!(
                "不支持备份格式版本 {}，当前支持版本 {VERSION}",
                env.version
            )));
        }
        if digest(&env.payload) != env.sha256 {
            return Err(invalid("SHA-256 校验失败，备份已损坏或被修改"));
        }
        let mut data: Data = serde_json::from_str(&env.payload)
            .map_err(|e| invalid(format!("备份数据结构损坏：{e}")))?;
        data.validate()?;
        Ok((env, data))
    }
}

impl Data {
    pub(super) fn validate(&mut self) -> Result<()> {
        if self.scope().is_empty() {
            return Err(invalid("备份中没有可用的数据类别"));
        }
        if let Some(lib) = &mut self.library {
            unique(lib.playlists.iter().map(|p| p.id.as_str()), "曲库")?;
            unique(lib.smart.iter().map(|p| p.id.as_str()), "智能歌单")?;
            unique(lib.items.iter().map(|i| i.item_id.as_str()), "曲目")?;
            unique(lib.tracks.iter().map(|t| t.bvid.as_str()), "视频")?;
            unique(lib.favorites.iter().map(|f| f.bvid.as_str()), "本地收藏")?;
            let mut positions: HashMap<_, i64> =
                lib.playlists.iter().map(|p| (p.id.as_str(), 0)).collect();
            lib.items
                .sort_by(|a, b| (&a.playlist_id, a.position).cmp(&(&b.playlist_id, b.position)));
            let mut linked = HashSet::new();
            for item in &lib.items {
                let pos = positions
                    .get_mut(item.playlist_id.as_str())
                    .ok_or_else(|| invalid("曲目缺少所属曲库"))?;
                if item.position != *pos || !key_ok(&item.bvid) || item.cid < 0 {
                    return Err(invalid("曲目位置或分 P 数据无效"));
                }
                *pos += 1;
                linked.insert(item.bvid.as_str());
            }
            linked.extend(lib.favorites.iter().map(|f| f.bvid.as_str()));
            for t in &mut lib.tracks {
                if !linked.contains(t.bvid.as_str())
                    || t.duration_sec < 0
                    || t.duration_sec > 31_536_000
                {
                    return Err(invalid("视频引用或时长无效"));
                }
                t.cover_url = public_cover(&t.cover_url);
                t.cover_hash = (!t.cover_url.is_empty()).then(|| crate::cover_hash(&t.cover_url));
            }
            let tracks: HashSet<_> = lib.tracks.iter().map(|t| &t.bvid).collect();
            let mut parts = HashSet::new();
            if lib.parts.iter().any(|p| {
                !tracks.contains(&p.bvid)
                    || p.cid < 0
                    || p.page_num < 1
                    || p.duration_sec < 0
                    || !parts.insert((&p.bvid, p.cid))
            }) {
                return Err(invalid("视频分 P 重复或缺少关联视频"));
            }
            if cover_keys(lib) != lib.covers.keys().map(String::as_str).collect() {
                return Err(invalid("自定义封面资源清单与曲目不一致"));
            }
            for (key, pair) in &lib.covers {
                if !valid_hash(key) {
                    return Err(invalid("自定义封面标识无效"));
                }
                for (s, dim) in pair.iter().zip(SIZES) {
                    let bytes = STANDARD.decode(s).map_err(|_| invalid("封面编码错误"))?;
                    let reader = image::ImageReader::with_format(
                        std::io::Cursor::new(&bytes),
                        image::ImageFormat::WebP,
                    );
                    let (w, h) = reader
                        .into_dimensions()
                        .map_err(|_| invalid("封面格式错误"))?;
                    if w.max(h) > dim.max_px()
                        || bytes.len() > 4 * 1024 * 1024
                        || image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)
                            .is_err()
                    {
                        return Err(invalid("自定义封面损坏或尺寸过大"));
                    }
                }
            }
        }
        if let Some(lyrics) = &self.lyrics {
            unique(lyrics.active.iter().map(|v| v.track_key.as_str()), "歌词")?;
            unique(
                lyrics.drafts.iter().map(|v| v.track_key.as_str()),
                "歌词草稿",
            )?;
            if lyrics.revisions.iter().any(|r| !key_ok(&r.track_key)) {
                return Err(invalid("歌词历史记录缺少曲目标识"));
            }
        }
        if let Some(clips) = &self.clips {
            unique(clips.iter().map(|v| v.track_key.as_str()), "剪辑")?;
            for c in clips {
                if c.track_key != format!("{}:{}", c.bvid, c.cid)
                    || c.cid < 0
                    || !key_ok(&c.bvid)
                    || c.segments.is_empty()
                    || c.segments.iter().any(|s| s.end_ms > i64::MAX as u64)
                    || normalize_clip_segments(c.segments.clone()) != c.segments
                {
                    return Err(invalid(format!("剪辑 {} 的分 P 或时间段无效", c.track_key)));
                }
            }
        }
        if let Some(themes) = &mut self.themes {
            let builtins = builtin_themes();
            for t in themes.iter_mut() {
                if t.schema_version != THEME_SCHEMA_VERSION
                    || t.is_builtin
                    || t.id != sonora_shared::sanitize_theme_id(&t.id)
                    || builtins.iter().any(|b| b.id == t.id)
                {
                    return Err(invalid("主题版本或 ID 无效，不能覆盖内置主题"));
                }
                t.source_url = None;
                *t = validate_and_normalize_manifest(t.clone())?;
            }
            unique(themes.iter().map(|t| t.id.as_str()), "主题")?;
        }
        if let Some(s) = &self.settings {
            let a = &s.app;
            if !(0.0..=1.0).contains(&a.volume)
                || !(0.0..=30.0).contains(&a.crossfade_secs)
                || !(-40.0..=0.0).contains(&a.loudness_target_lufs)
                || a.eq.bands.len() != 10
                || a.eq.preamp_db.abs() > 30.0
                || a.eq.bands.iter().any(|b| {
                    b.gain_db.abs() > 30.0
                        || !(1.0..=24000.0).contains(&b.freq_hz)
                        || !(0.01..=100.0).contains(&b.q)
                })
            {
                return Err(invalid("音量、均衡器或响度设置超出有效范围"));
            }
        }
        Ok(())
    }
}
