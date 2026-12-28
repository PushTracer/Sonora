use super::*;

impl PrepareContext {
    pub(super) fn prepare(
        &self,
        mut track: PlayableTrack,
        pref: AudioQualityPref,
        ignore_existing_cache: bool,
        cancel: CancellationToken,
    ) -> Result<PreparedTrack, SonoraError> {
        #[cfg(test)]
        let begin = Instant::now();
        let check_cancel = || -> Result<(), SonoraError> {
            if cancel.is_cancelled() {
                Err(SonoraError::Audio("load cancelled".into()))
            } else {
                Ok(())
            }
        };

        check_cancel()?;
        let requested_cid = track.cid;
        let parts = if track.cid <= 0 {
            let parts = self
                .rt
                .block_on(self.resolver.resolve_parts(track.bvid.clone()))?;
            if let Some(first) = parts.first() {
                track.cid = first.cid;
                if parts.len() > 1 {
                    track.part_title = Some(first.part_title.clone());
                    track.duration_sec = first.duration_sec;
                }
            }
            parts
        } else {
            Vec::new()
        };

        check_cancel()?;
        if let Some(segs) = self
            .rt
            .block_on(self.resolver.load_clip(track.bvid.clone(), track.cid))?
        {
            track.clip_segments = normalize_clip_segments(segs);
        } else if !track.clip_segments.is_empty() {
            track.clip_segments = normalize_clip_segments(track.clip_segments);
        }

        check_cancel()?;
        if track.bvid.starts_with("seg_") && track.clip_segments.is_empty() {
            return Err(SonoraError::InvalidInput(
                "分轨区间缺失，请检查剪辑后重试".into(),
            ));
        }
        let track_key = format!("{}:{}", track.bvid, track.cid);
        let album_key = track.bvid.clone();
        let cached_loudness = self
            .rt
            .block_on(
                self.resolver
                    .load_loudness(track_key, album_key, self.loudness_mode),
            )
            .ok()
            .flatten();

        let local = || -> Result<PreparedTrack, SonoraError> {
            let file = self
                .rt
                .block_on(self.resolver.local_file(track.bvid.clone(), track.cid))
                .ok_or_else(|| SonoraError::NotFound("本地文件失效，请重新扫描目录".into()))?;
            let total_bytes = file.metadata().map(|m| m.len()).unwrap_or_default();
            let decoder = SymphoniaDecoder::open(Box::new(file), None)?;
            check_cancel()?;
            let duration = decoder
                .duration_ms()
                .unwrap_or(track.duration_sec.max(0) as u64 * 1000);
            let quality = AudioQualityInfo {
                codec_id: 0,
                codec_label: "本地音频".into(),
                sample_rate: decoder.sample_rate(),
                bit_depth: decoder.bit_depth(),
                bitrate_kbps: (total_bytes.saturating_mul(8) / duration.max(1)) as u32,
                cdn_host: String::new(),
                is_fallback: !track.bvid.starts_with("local_"),
            };
            Ok(PreparedTrack {
                requested_cid,
                parts: parts.clone(),
                track: track.clone(),
                decoder: Box::new(decoder),
                quality,
                quality_pref: pref,
                stream_duration_ms: duration,
                buffered_bytes: Arc::new(AtomicU64::new(total_bytes)),
                total_bytes,
                cached_loudness,
                cancel_token: cancel.clone(),
            })
        };
        if track.bvid.starts_with("local_") {
            return local();
        }
        let tiers = quality_downgrade_chain(pref);
        let mut tried_codecs: Vec<u32> = Vec::new();
        let mut last_err: Option<SonoraError> = None;

        for (tier_idx, tier_pref) in tiers.into_iter().enumerate() {
            check_cancel()?;
            let stream = match self.rt.block_on(self.resolver.resolve(
                track.bvid.clone(),
                track.cid,
                tier_pref,
            )) {
                Ok(s) => s,
                Err(e) => {
                    let kind = e.playback_error_kind();
                    if matches!(
                        kind,
                        PlaybackErrorKind::Cancelled
                            | PlaybackErrorKind::AuthExpired
                            | PlaybackErrorKind::NetworkOffline
                    ) {
                        if kind != PlaybackErrorKind::Cancelled {
                            return local().map_err(|_| e);
                        }
                        return Err(e);
                    }
                    warn!(
                        "stream resolve failed for {} tier {:?} ({:?}): {e}; trying lower quality",
                        track.bvid, tier_pref, kind
                    );
                    last_err = Some(e);
                    continue;
                }
            };

            if tried_codecs.contains(&stream.quality.codec_id) {
                continue;
            }

            check_cancel()?;
            let resolver_cb = self.resolver.clone();
            let bvid_cb = track.bvid.clone();
            let cid_cb = track.cid;
            let refresh_urls: UrlRefreshCallback = Arc::new(move || {
                let r = resolver_cb.clone();
                let b = bvid_cb.clone();
                Box::pin(async move {
                    let res = r.resolve(b, cid_cb, tier_pref).await?;
                    Ok(res.urls)
                })
            });

            let cache_key = format!("{}_{}_{}", track.bvid, track.cid, stream.quality.codec_id);
            #[cfg(test)]
            let resolved = begin.elapsed();
            let open_res = ChunkedHttpSource::open(
                self.rt.clone(),
                ChunkedHttpSourceConfig {
                    cache_key: cache_key.clone(),
                    cache_dir: self.cache_dir.clone(),
                    urls: stream.urls,
                    refresh_urls: Some(refresh_urls),
                    http_client: Some(self.http_client.clone()),
                    cache_index: self.cache_index.clone(),
                    cache_limit_bytes: self.cache_limit_bytes,
                    protected_keys: Some(self.protected_keys.clone()),
                    cancel_token: Some(cancel.clone()),
                    ignore_existing_cache,
                    retry_base_delay_ms: 150,
                },
            )
            .and_then(|mut source| {
                check_cancel()?;
                #[cfg(test)]
                let opened = begin.elapsed();
                source.bind_transport(self.worker_id, self.transport.clone());
                let buffered_bytes = source.buffered_bytes_handle();
                let seekable = source.seekable_handle();
                let total_bytes = source.total_len();
                let decoder = SymphoniaDecoder::open_with_seekable_flag(
                    Box::new(source),
                    Some("m4s"),
                    Some(seekable),
                )?;
                #[cfg(test)]
                if track.bvid == "BV1_BENCH" {
                    eprint!(
                        "stages_us {} {} {} ",
                        resolved.as_micros(),
                        (opened - resolved).as_micros(),
                        (begin.elapsed() - opened).as_micros()
                    );
                }
                Ok((decoder, buffered_bytes, total_bytes))
            });

            match open_res {
                Ok((decoder, buffered_bytes, total_bytes)) => {
                    check_cancel()?;
                    let mut quality = stream.quality;
                    quality.sample_rate = decoder.sample_rate();
                    if decoder.bit_depth().is_some() {
                        quality.bit_depth = decoder.bit_depth();
                    }
                    if tier_idx > 0 {
                        quality.is_fallback = true;
                    }
                    return Ok(PreparedTrack {
                        requested_cid,
                        parts,
                        track,
                        decoder: Box::new(decoder),
                        quality,
                        quality_pref: pref,
                        stream_duration_ms: stream.duration_ms,
                        buffered_bytes,
                        total_bytes,
                        cached_loudness,
                        cancel_token: cancel,
                    });
                }
                Err(e) => {
                    let kind = e.playback_error_kind();
                    if kind == PlaybackErrorKind::Cancelled {
                        return Err(e);
                    }
                    tried_codecs.push(stream.quality.codec_id);
                    if kind == PlaybackErrorKind::DecodeCorrupted {
                        if let Some(ref idx) = self.cache_index {
                            let _ = self.rt.block_on(idx.delete_entry(&cache_key));
                        }
                    }
                    warn!(
                        "audio stream open/probe failed for {} codec {} ({:?}): {e}; attempting quality downgrade",
                        track.bvid, stream.quality.codec_id, kind
                    );
                    last_err = Some(e);
                }
            }
        }

        if let Ok(prepared) = local() {
            return Ok(prepared);
        }
        Err(last_err
            .unwrap_or_else(|| SonoraError::NotFound("no playable audio quality available".into())))
    }
}
