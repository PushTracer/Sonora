use serde::Deserialize;
use sonora_shared::{AudioQualityInfo, AudioQualityPref, ResolvedAudioStream, SonoraError};
use url::Url;

use crate::client::BiliClient;

pub const AUDIO_ID_HIRES_FLAC: u32 = 30251;
pub const AUDIO_ID_DOLBY: u32 = 30250; // ec-3: intentionally excluded from Symphonia default selection
pub const AUDIO_ID_HQ_AAC: u32 = 30280;
pub const AUDIO_ID_STD_AAC: u32 = 30232;
pub const AUDIO_ID_LOW_AAC: u32 = 30216;

#[derive(Debug, Deserialize)]
pub struct PlayUrlData {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pub timelength: u64,
    #[serde(default)]
    pub dash: Option<DashPayload>,
}

#[derive(Debug, Default, Deserialize)]
pub struct DashPayload {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pub audio: Vec<DashStream>,
    #[serde(default)]
    pub flac: Option<DashFlacContainer>,
    #[serde(default)]
    pub dolby: Option<DashDolbyContainer>,
}

#[derive(Debug, Deserialize)]
pub struct DashFlacContainer {
    #[serde(default)]
    pub audio: Option<DashStream>,
}

#[derive(Debug, Deserialize)]
pub struct DashDolbyContainer {
    #[serde(default)]
    pub audio: Option<Vec<DashStream>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DashStream {
    pub id: u32,
    #[serde(
        rename = "baseUrl",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    pub base_url: String,
    #[serde(
        rename = "base_url",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    pub base_url_snake: String,
    #[serde(rename = "backupUrl", default)]
    pub backup_url: Option<Vec<String>>,
    #[serde(rename = "backup_url", default)]
    pub backup_url_snake: Option<Vec<String>>,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pub bandwidth: u64,
    #[serde(
        rename = "mimeType",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    pub mime_type: String,
    #[serde(
        rename = "mime_type",
        default,
        deserialize_with = "crate::client::null_default"
    )]
    pub mime_type_snake: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pub codecs: String,
}

impl BiliClient {
    /// Requests DASH streams with `fnval=4048` and selects the best native Symphonia-decodable stream.
    /// Raw signed CDN URLs are never logged.
    pub async fn get_playurl(
        &self,
        bvid: &str,
        cid: i64,
        pref: AudioQualityPref,
    ) -> Result<ResolvedAudioStream, SonoraError> {
        let params = vec![
            ("bvid".into(), bvid.to_string()),
            ("cid".into(), cid.to_string()),
            ("qn".into(), "120".into()),
            ("fnver".into(), "0".into()),
            ("fnval".into(), "4048".into()),
            ("fourk".into(), "1".into()),
        ];
        let data: PlayUrlData = self
            .get_wbi_json("https://api.bilibili.com/x/player/wbi/playurl", params)
            .await?;
        let dash = data.dash.ok_or_else(|| SonoraError::Api {
            code: -404,
            message: "DASH payload missing from playurl response".into(),
        })?;
        let mut resolved = select_best_audio_stream(&dash, pref)?;
        resolved.duration_ms = data.timelength;
        Ok(resolved)
    }
}

/// Pure stream selector enforcing `30251 (Hi-Res FLAC) > 30280 (HQ AAC) > 30232 > 30216`
/// and strictly excluding `30250` (`ec-3` Dolby) because Symphonia cannot decode E-AC-3.
pub fn select_best_audio_stream(
    dash: &DashPayload,
    pref: AudioQualityPref,
) -> Result<ResolvedAudioStream, SonoraError> {
    let mut candidates: Vec<&DashStream> = Vec::new();
    if let Some(flac) = dash.flac.as_ref().and_then(|f| f.audio.as_ref()) {
        if flac.id == AUDIO_ID_HIRES_FLAC || flac.codecs.eq_ignore_ascii_case("flac") {
            candidates.push(flac);
        }
    }
    for s in &dash.audio {
        if s.id != AUDIO_ID_DOLBY && !s.codecs.to_ascii_lowercase().starts_with("ec-3") {
            candidates.push(s);
        }
    }

    if candidates.is_empty() {
        return Err(SonoraError::NotFound(
            "no Symphonia-compatible audio stream found in DASH payload".into(),
        ));
    }

    let priority: &[u32] = match pref {
        AudioQualityPref::AutoMax | AudioQualityPref::LosslessOnlyFallbackHQ => &[
            AUDIO_ID_HIRES_FLAC,
            AUDIO_ID_HQ_AAC,
            AUDIO_ID_STD_AAC,
            AUDIO_ID_LOW_AAC,
        ],
        AudioQualityPref::HighAac => &[AUDIO_ID_HQ_AAC, AUDIO_ID_STD_AAC, AUDIO_ID_LOW_AAC],
        AudioQualityPref::DataSaver => &[AUDIO_ID_STD_AAC, AUDIO_ID_LOW_AAC, AUDIO_ID_HQ_AAC],
    };

    let chosen = priority
        .iter()
        .find_map(|&wanted_id| {
            candidates
                .iter()
                .filter(|c| c.id == wanted_id)
                .max_by_key(|c| c.bandwidth)
                .copied()
        })
        .or_else(|| candidates.iter().max_by_key(|c| c.bandwidth).copied())
        .ok_or_else(|| SonoraError::NotFound("no playable audio stream available".into()))?;

    let mut urls = Vec::new();
    let primary = if !chosen.base_url.is_empty() {
        &chosen.base_url
    } else {
        &chosen.base_url_snake
    };
    if !primary.is_empty() {
        urls.push(primary.clone());
    }
    for backups in [&chosen.backup_url, &chosen.backup_url_snake]
        .into_iter()
        .flatten()
    {
        for b in backups {
            if !b.is_empty() && !urls.contains(b) {
                urls.push(b.clone());
            }
        }
    }
    if urls.is_empty() {
        return Err(SonoraError::NotFound(
            "selected audio stream has no CDN URLs".into(),
        ));
    }

    let mime_type = if !chosen.mime_type.is_empty() {
        chosen.mime_type.clone()
    } else {
        chosen.mime_type_snake.clone()
    };

    let cdn_host = Url::parse(&urls[0])
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default();

    let (codec_label, sample_rate, bit_depth) = match chosen.id {
        AUDIO_ID_HIRES_FLAC => ("Hi-Res FLAC".to_string(), 96_000, Some(24)),
        AUDIO_ID_HQ_AAC => ("HQ AAC".to_string(), 48_000, None),
        AUDIO_ID_STD_AAC => ("Standard AAC".to_string(), 48_000, None),
        AUDIO_ID_LOW_AAC => ("AAC".to_string(), 48_000, None),
        _ => (chosen.codecs.clone(), 48_000, None),
    };

    let is_fallback =
        pref == AudioQualityPref::LosslessOnlyFallbackHQ && chosen.id != AUDIO_ID_HIRES_FLAC;

    Ok(ResolvedAudioStream {
        urls,
        quality: AudioQualityInfo {
            codec_id: chosen.id,
            codec_label,
            sample_rate,
            bit_depth,
            bitrate_kbps: (chosen.bandwidth / 1000) as u32,
            cdn_host,
            is_fallback,
        },
        mime_type,
        codecs: chosen.codecs.clone(),
        duration_ms: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_stream(id: u32, codecs: &str, bandwidth: u64, host: &str) -> DashStream {
        DashStream {
            id,
            base_url: format!("https://{host}/stream/{id}.m4s"),
            base_url_snake: String::new(),
            backup_url: Some(vec![format!(
                "https://backup.bilivideo.com/stream/{id}.m4s"
            )]),
            backup_url_snake: None,
            bandwidth,
            mime_type: "audio/mp4".into(),
            mime_type_snake: String::new(),
            codecs: codecs.into(),
        }
    }

    #[test]
    fn auto_max_prefers_hires_flac_over_dolby_and_aac() {
        let dash = DashPayload {
            flac: Some(DashFlacContainer {
                audio: Some(mk_stream(
                    AUDIO_ID_HIRES_FLAC,
                    "fLaC",
                    3_500_000,
                    "cdn1.bilivideo.com",
                )),
            }),
            dolby: Some(DashDolbyContainer {
                audio: Some(vec![mk_stream(
                    AUDIO_ID_DOLBY,
                    "ec-3",
                    640_000,
                    "cdn-d.bilivideo.com",
                )]),
            }),
            audio: vec![
                mk_stream(AUDIO_ID_HQ_AAC, "mp4a.40.2", 320_000, "cdn2.bilivideo.com"),
                mk_stream(AUDIO_ID_STD_AAC, "mp4a.40.2", 132_000, "cdn3.bilivideo.com"),
                mk_stream(AUDIO_ID_LOW_AAC, "mp4a.40.2", 64_000, "cdn4.bilivideo.com"),
            ],
        };

        let chosen = select_best_audio_stream(&dash, AudioQualityPref::AutoMax).unwrap();
        assert_eq!(chosen.quality.codec_id, AUDIO_ID_HIRES_FLAC);
        assert_eq!(chosen.quality.codec_label, "Hi-Res FLAC");
        assert!(!chosen.quality.is_fallback);
        assert_eq!(chosen.urls.len(), 2);
        assert_eq!(chosen.quality.cdn_host, "cdn1.bilivideo.com");
    }

    #[test]
    fn skips_dolby_30250_even_when_listed_inside_audio_array() {
        let dash = DashPayload {
            flac: None,
            dolby: None,
            audio: vec![
                mk_stream(AUDIO_ID_DOLBY, "ec-3", 640_000, "cdn-dolby.bilivideo.com"),
                mk_stream(
                    AUDIO_ID_HQ_AAC,
                    "mp4a.40.2",
                    192_000,
                    "cdn-hq.bilivideo.com",
                ),
                mk_stream(
                    AUDIO_ID_STD_AAC,
                    "mp4a.40.2",
                    132_000,
                    "cdn-std.bilivideo.com",
                ),
            ],
        };

        let chosen = select_best_audio_stream(&dash, AudioQualityPref::AutoMax).unwrap();
        assert_eq!(chosen.quality.codec_id, AUDIO_ID_HQ_AAC);
    }

    #[test]
    fn lossless_only_marks_fallback_when_flac_missing() {
        let dash = DashPayload {
            flac: None,
            dolby: None,
            audio: vec![mk_stream(
                AUDIO_ID_HQ_AAC,
                "mp4a.40.2",
                192_000,
                "cdn.bilivideo.com",
            )],
        };

        let chosen =
            select_best_audio_stream(&dash, AudioQualityPref::LosslessOnlyFallbackHQ).unwrap();
        assert_eq!(chosen.quality.codec_id, AUDIO_ID_HQ_AAC);
        assert!(chosen.quality.is_fallback);
    }

    #[test]
    fn respect_high_aac_and_data_saver_prefs() {
        let dash = DashPayload {
            flac: Some(DashFlacContainer {
                audio: Some(mk_stream(
                    AUDIO_ID_HIRES_FLAC,
                    "fLaC",
                    3_000_000,
                    "cdn1.bilivideo.com",
                )),
            }),
            dolby: None,
            audio: vec![
                mk_stream(AUDIO_ID_HQ_AAC, "mp4a.40.2", 256_000, "cdn2.bilivideo.com"),
                mk_stream(AUDIO_ID_STD_AAC, "mp4a.40.2", 132_000, "cdn3.bilivideo.com"),
                mk_stream(AUDIO_ID_LOW_AAC, "mp4a.40.2", 64_000, "cdn4.bilivideo.com"),
            ],
        };

        let hq = select_best_audio_stream(&dash, AudioQualityPref::HighAac).unwrap();
        assert_eq!(hq.quality.codec_id, AUDIO_ID_HQ_AAC);

        let saver = select_best_audio_stream(&dash, AudioQualityPref::DataSaver).unwrap();
        assert_eq!(saver.quality.codec_id, AUDIO_ID_STD_AAC);
    }

    #[test]
    fn null_audio_array_deserializes_safely() {
        let dash: DashPayload =
            serde_json::from_str(r#"{"audio": null, "flac": null, "dolby": null}"#).unwrap();
        assert!(dash.audio.is_empty());
    }

    #[test]
    fn duplicate_camel_and_snake_case_fields_deserialize_and_merge() {
        let raw = r#"{
            "audio": [{
                "id": 30280,
                "baseUrl": "https://cdn-camel.bilivideo.com/30280.m4s",
                "base_url": "https://cdn-snake.bilivideo.com/30280.m4s",
                "backupUrl": ["https://backup-camel.bilivideo.com/30280.m4s"],
                "backup_url": ["https://backup-snake.bilivideo.com/30280.m4s"],
                "bandwidth": 192000,
                "mimeType": "audio/mp4",
                "mime_type": "audio/mp4",
                "codecs": "mp4a.40.2"
            }],
            "flac": null,
            "dolby": null
        }"#;
        let dash: DashPayload = serde_json::from_str(raw).unwrap();
        let resolved = select_best_audio_stream(&dash, AudioQualityPref::AutoMax).unwrap();
        assert_eq!(resolved.quality.codec_id, 30280);
        assert_eq!(resolved.mime_type, "audio/mp4");
        assert_eq!(
            resolved.urls,
            vec![
                "https://cdn-camel.bilivideo.com/30280.m4s",
                "https://backup-camel.bilivideo.com/30280.m4s",
                "https://backup-snake.bilivideo.com/30280.m4s",
            ]
        );
    }

    #[test]
    fn audio_quality_pref_wire_names_and_legacy_alias_roundtrip() {
        let cases = [
            (AudioQualityPref::AutoMax, "\"auto_max\""),
            (
                AudioQualityPref::LosslessOnlyFallbackHQ,
                "\"lossless_only_fallback_hq\"",
            ),
            (AudioQualityPref::HighAac, "\"high_aac\""),
            (AudioQualityPref::DataSaver, "\"data_saver\""),
        ];
        for (pref, wire) in cases {
            assert_eq!(serde_json::to_string(&pref).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<AudioQualityPref>(wire).unwrap(),
                pref
            );
        }
        // Legacy serialized name from 0.1.0 must still deserialize cleanly.
        let legacy: AudioQualityPref =
            serde_json::from_str("\"lossless_only_fallback_h_q\"").unwrap();
        assert_eq!(legacy, AudioQualityPref::LosslessOnlyFallbackHQ);
    }
}
