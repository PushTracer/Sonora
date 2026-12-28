use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use sonora_shared::{LyricLine, LyricsCandidate, SonoraError};

use crate::client::BiliClient;

/// Cleans noisy Bilibili music titles (e.g. `【Hi-Res】周杰伦 - 晴天 (Official MV)`)
/// into `(title, artist)` search keys.
pub fn clean_music_title(raw_title: &str, owner_name: &str) -> (String, String) {
    static BRACKET_RE: OnceLock<Regex> = OnceLock::new();
    static NOISE_RE: OnceLock<Regex> = OnceLock::new();
    static FEAT_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();

    let bracket_re = BRACKET_RE.get_or_init(|| {
        Regex::new(r"【[^】]*】|\[[^\]]*\]|「[^」]*」|\([^)]*(?:MV|Live|live|Hi-Res|FLAC|4K|60fps|60FPS|完整版|无损|纯享|歌词|Official|official|Audio|audio|Lyric|lyric|Ver|ver|Remaster|remaster|Cover|cover)[^)]*\)|（[^）]*(?:MV|Live|Hi-Res|FLAC|4K|60fps|完整版|无损|纯享|歌词|官方)[^）]*）").unwrap()
    });
    let noise_re = NOISE_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(hi-?res|flac|official\s*mv|music\s*video|official\s*audio|4k|8k|60fps|1080p|hq|sq|lossless)\b|无损音质|无损|完整版|动态歌词|纯享版|纯享|高清|杜比全景声").unwrap()
    });
    let feat_re = FEAT_RE.get_or_init(|| Regex::new(r"(?i)\b(feat\.?|ft\.?)\s+[^/\-|]+").unwrap());
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap());

    let s = bracket_re.replace_all(raw_title, " ");
    let s = noise_re.replace_all(&s, " ");
    let s = feat_re.replace_all(&s, " ");
    let s = ws_re.replace_all(&s, " ").trim().to_string();
    let s = s
        .trim_matches(|c: char| matches!(c, '-' | '–' | '—' | '/' | '|' | '《' | '》' | ' ' | '　'))
        .to_string();

    if let Some((left, right)) = s.split_once(" - ") {
        let l = left.trim().trim_matches(|c| c == '《' || c == '》');
        let r = right.trim().trim_matches(|c| c == '《' || c == '》');
        if !l.is_empty() && !r.is_empty() {
            return (r.to_string(), l.to_string());
        }
    }

    let cleaned = if s.is_empty() {
        raw_title.trim().to_string()
    } else {
        s.trim_matches(|c| c == '《' || c == '》').to_string()
    };
    (cleaned, owner_name.trim().to_string())
}

/// Parses standard LRC text into sorted `LyricLine`s, merging duplicate timestamps as bilingual translations.
pub fn parse_lrc(content: &str) -> Vec<LyricLine> {
    static TIME_RE: OnceLock<Regex> = OnceLock::new();
    let time_re =
        TIME_RE.get_or_init(|| Regex::new(r"\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]").unwrap());

    let mut grouped: BTreeMap<u64, (String, Option<String>)> = BTreeMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut timestamps = Vec::new();
        let mut last_end = 0usize;
        for cap in time_re.captures_iter(line) {
            let Some(m) = cap.get(0) else { continue };
            if m.start() != last_end {
                break;
            }
            last_end = m.end();
            let mins: u64 = cap[1].parse().unwrap_or(0);
            let secs: u64 = cap[2].parse().unwrap_or(0);
            let frac_ms: u64 = match cap.get(3).map(|f| f.as_str()) {
                Some(f) if f.len() == 1 => f.parse::<u64>().unwrap_or(0) * 100,
                Some(f) if f.len() == 2 => f.parse::<u64>().unwrap_or(0) * 10,
                Some(f) => f.chars().take(3).collect::<String>().parse().unwrap_or(0),
                None => 0,
            };
            timestamps.push(mins * 60_000 + secs * 1000 + frac_ms);
        }

        if timestamps.is_empty() {
            continue;
        }
        let text = line[last_end..].trim().to_string();
        if text.is_empty() {
            continue;
        }
        for ts in timestamps {
            grouped
                .entry(ts)
                .and_modify(|entry| {
                    if entry.1.is_none() && entry.0 != text {
                        entry.1 = Some(text.clone());
                    }
                })
                .or_insert_with(|| (text.clone(), None));
        }
    }

    grouped
        .into_iter()
        .map(|(time_ms, (text, translation))| LyricLine {
            time_ms,
            text,
            translation,
        })
        .collect()
}

pub fn format_lrc_timestamp(secs: f64) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let mins = total_ms / 60_000;
    let rem_s = (total_ms % 60_000) / 1000;
    let cs = (total_ms % 1000) / 10;
    format!("[{mins:02}:{rem_s:02}.{cs:02}]")
}

#[derive(Debug, Deserialize)]
struct PlayerV2Data {
    #[serde(default)]
    subtitle: Option<PlayerV2Subtitle>,
}

#[derive(Debug, Deserialize)]
struct PlayerV2Subtitle {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    subtitles: Vec<SubtitleTrackMeta>,
}

#[derive(Debug, Deserialize)]
struct SubtitleTrackMeta {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    subtitle_url: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    lan: String,
}

#[derive(Debug, Deserialize)]
struct BiliSubtitleBody {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    body: Vec<BiliSubtitleEntry>,
}

#[derive(Debug, Deserialize)]
struct BiliSubtitleEntry {
    from: f64,
    content: String,
}

#[derive(Debug, Deserialize)]
struct LrcLibItem {
    id: i64,
    #[serde(rename = "trackName", default)]
    track_name: String,
    #[serde(rename = "artistName", default)]
    artist_name: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(rename = "syncedLyrics", default)]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics", default)]
    plain_lyrics: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NeteaseSearchResp {
    #[serde(default)]
    result: Option<NeteaseSearchResult>,
}

#[derive(Debug, Deserialize)]
struct NeteaseSearchResult {
    #[serde(default)]
    songs: Vec<NeteaseSong>,
}

#[derive(Debug, Deserialize)]
struct NeteaseSong {
    id: i64,
    name: String,
    #[serde(default)]
    duration: Option<i64>,
    #[serde(default)]
    artists: Vec<NeteaseArtist>,
}

#[derive(Debug, Deserialize)]
struct NeteaseArtist {
    name: String,
}

#[derive(Debug, Deserialize)]
struct NeteaseLyricResp {
    #[serde(default)]
    lrc: Option<NeteaseLyricBody>,
    #[serde(default)]
    tlyric: Option<NeteaseLyricBody>,
}

#[derive(Debug, Deserialize)]
struct NeteaseLyricBody {
    #[serde(default)]
    lyric: String,
}

/// Selects the best subtitle track: human Chinese > any human track > AI Chinese > first available.
fn select_best_subtitle(subs: &[SubtitleTrackMeta]) -> Option<&SubtitleTrackMeta> {
    let valid: Vec<&SubtitleTrackMeta> = subs
        .iter()
        .filter(|s| !s.subtitle_url.trim().is_empty())
        .collect();
    valid
        .iter()
        .find(|s| s.lan.starts_with("zh") && !s.lan.starts_with("ai-"))
        .or_else(|| valid.iter().find(|s| !s.lan.starts_with("ai-")))
        .or_else(|| valid.iter().find(|s| s.lan.contains("zh")))
        .or_else(|| valid.first())
        .copied()
}

fn normalize_subtitle_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    }
}

impl BiliClient {
    pub async fn chapter_marks(&self, bvid: &str, cid: i64) -> Result<String, SonoraError> {
        let data: serde_json::Value = self
            .get_wbi_json(
                "https://api.bilibili.com/x/player/wbi/v2",
                vec![
                    ("bvid".into(), bvid.to_owned()),
                    ("cid".into(), cid.to_string()),
                ],
            )
            .await?;
        let mut out = String::new();
        for item in data["view_points"].as_array().into_iter().flatten() {
            if let (Some(start), Some(title)) = (item["from"].as_u64(), item["content"].as_str()) {
                out.push_str(&format!("[{}:{:02}]{}\n", start / 60, start % 60, title));
            }
        }
        Ok(out)
    }

    /// Fetches Bilibili native CC subtitle track via `/x/player/wbi/v2` and converts it to LRC.
    pub async fn fetch_bili_cc_subtitle(
        &self,
        bvid: &str,
        cid: i64,
    ) -> Result<Option<String>, SonoraError> {
        let params = vec![
            ("bvid".into(), bvid.to_string()),
            ("cid".into(), cid.to_string()),
        ];
        let data: PlayerV2Data = self
            .get_wbi_json("https://api.bilibili.com/x/player/wbi/v2", params)
            .await?;

        let subs = data.subtitle.map(|s| s.subtitles).unwrap_or_default();
        if subs.is_empty() {
            return Ok(None);
        }

        let Some(track) = select_best_subtitle(&subs) else {
            return Ok(None);
        };

        let url = normalize_subtitle_url(&track.subtitle_url);
        let resp = self.public_get(&url).await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        let body: BiliSubtitleBody = resp.json().await.map_err(|e| {
            SonoraError::Network(format!("subtitle JSON error: {}", e.without_url()))
        })?;
        if body.body.is_empty() {
            return Ok(None);
        }

        let lrc = body
            .body
            .into_iter()
            .filter(|e| !e.content.trim().is_empty())
            .map(|e| format!("{}{}", format_lrc_timestamp(e.from), e.content.trim()))
            .collect::<Vec<_>>()
            .join("\n");

        Ok(if lrc.is_empty() { None } else { Some(lrc) })
    }

    /// Searches LRCLIB (free, no API key) for time-synced lyrics.
    pub async fn search_lrclib(
        &self,
        title: &str,
        artist: &str,
    ) -> Result<Vec<LyricsCandidate>, SonoraError> {
        let mut url = format!(
            "https://lrclib.net/api/search?track_name={}&artist_name={}",
            urlencoding::encode(title),
            urlencoding::encode(artist)
        );
        let items = self.fetch_lrclib_url(&url).await.unwrap_or_default();
        let final_items = if items.is_empty() && !title.is_empty() {
            url = format!(
                "https://lrclib.net/api/search?q={}",
                urlencoding::encode(title)
            );
            self.fetch_lrclib_url(&url).await.unwrap_or_default()
        } else {
            items
        };

        Ok(final_items
            .into_iter()
            .take(8)
            .map(|i| LyricsCandidate {
                confidence: 0,
                id: format!("lrclib:{}", i.id),
                source: "lrclib".into(),
                title: i.track_name,
                artist: i.artist_name,
                duration_sec: i.duration.map(|d| d.round() as i64),
                synced_lyrics: i.synced_lyrics.filter(|s| !s.trim().is_empty()),
                plain_lyrics: i.plain_lyrics.filter(|s| !s.trim().is_empty()),
            })
            .collect())
    }

    async fn fetch_lrclib_url(&self, url: &str) -> Result<Vec<LrcLibItem>, SonoraError> {
        let resp = self
            .public_http
            .get(url)
            .timeout(Duration::from_secs(7))
            .send()
            .await
            .map_err(|e| {
                SonoraError::Network(format!("lrclib request failed: {}", e.without_url()))
            })?;
        if !resp.status().is_success() {
            return Ok(Vec::new());
        }
        resp.json::<Vec<LrcLibItem>>()
            .await
            .map_err(|e| SonoraError::Network(format!("lrclib JSON error: {}", e.without_url())))
    }

    /// Best-effort fallback search against Netease public lyric API.
    pub async fn search_netease_lyrics(
        &self,
        query: &str,
    ) -> Result<Vec<LyricsCandidate>, SonoraError> {
        let search_url = format!(
            "https://music.163.com/api/search/get?s={}&type=1&limit=5",
            urlencoding::encode(query)
        );
        let resp = self
            .public_http
            .get(&search_url)
            .header("Referer", "https://music.163.com/")
            .timeout(Duration::from_secs(7))
            .send()
            .await
            .map_err(|e| {
                SonoraError::Network(format!("netease search failed: {}", e.without_url()))
            })?;
        if !resp.status().is_success() {
            return Ok(Vec::new());
        }
        let parsed: NeteaseSearchResp = resp.json().await.map_err(|e| {
            SonoraError::Network(format!("netease search JSON error: {}", e.without_url()))
        })?;
        let songs = parsed.result.map(|r| r.songs).unwrap_or_default();

        let mut candidates = Vec::new();
        for song in songs.into_iter().take(4) {
            let lyric_url = format!(
                "https://music.163.com/api/song/lyric?id={}&lv=1&tv=1",
                song.id
            );
            let lresp = self
                .public_http
                .get(&lyric_url)
                .header("Referer", "https://music.163.com/")
                .timeout(Duration::from_secs(6))
                .send()
                .await;
            let Ok(lr) = lresp else { continue };
            if !lr.status().is_success() {
                continue;
            }
            let Ok(body) = lr.json::<NeteaseLyricResp>().await else {
                continue;
            };
            let main_lrc = body.lrc.map(|l| l.lyric).unwrap_or_default();
            if main_lrc.trim().is_empty() {
                continue;
            }
            let trans = body.tlyric.map(|t| t.lyric).unwrap_or_default();
            let merged = if trans.trim().is_empty() {
                main_lrc
            } else {
                format!("{main_lrc}\n{trans}")
            };
            let artist = song
                .artists
                .into_iter()
                .map(|a| a.name)
                .collect::<Vec<_>>()
                .join(", ");
            candidates.push(LyricsCandidate {
                confidence: 0,
                id: format!("netease:{}", song.id),
                source: "netease".into(),
                title: song.name,
                artist,
                duration_sec: song.duration.map(|ms| ms / 1000),
                synced_lyrics: Some(merged),
                plain_lyrics: None,
            });
        }
        Ok(candidates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_noisy_bilibili_music_titles() {
        let (title, artist) = clean_music_title(
            "【Hi-Res无损】周杰伦 - 晴天 (Official MV) [4K]",
            "音乐搬运工",
        );
        assert_eq!(title, "晴天");
        assert_eq!(artist, "周杰伦");

        let (t2, a2) = clean_music_title("「4K」夜に駆ける feat. Ayase 完整版", "YOASOBI");
        assert_eq!(t2, "夜に駆ける");
        assert_eq!(a2, "YOASOBI");
    }

    #[test]
    fn parses_synced_multi_timestamp_and_bilingual_lrc() {
        let lrc = "\
[ar:Tester]
[00:12.50][00:42.50]Hello world
[00:12.50]你好世界
[00:20.005]Next line
";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, 12_500);
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].translation.as_deref(), Some("你好世界"));
        assert_eq!(lines[1].time_ms, 20_005);
        assert_eq!(lines[2].time_ms, 42_500);
    }

    #[test]
    fn subtitle_selector_prefers_human_chinese_over_other_and_ai() {
        let only_ai_and_en = vec![
            SubtitleTrackMeta {
                subtitle_url: "//aisubtitle.hdslb.com/ai.json".into(),
                lan: "ai-zh".into(),
            },
            SubtitleTrackMeta {
                subtitle_url: "//i0.hdslb.com/en.json".into(),
                lan: "en-US".into(),
            },
        ];
        assert_eq!(select_best_subtitle(&only_ai_and_en).unwrap().lan, "en-US");

        let with_human_zh = vec![
            SubtitleTrackMeta {
                subtitle_url: "//aisubtitle.hdslb.com/ai.json".into(),
                lan: "ai-zh".into(),
            },
            SubtitleTrackMeta {
                subtitle_url: "//i0.hdslb.com/zh.json".into(),
                lan: "zh-CN".into(),
            },
        ];
        assert_eq!(select_best_subtitle(&with_human_zh).unwrap().lan, "zh-CN");
    }
}
