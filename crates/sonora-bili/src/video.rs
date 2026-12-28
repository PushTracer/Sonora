use std::sync::OnceLock;

use regex::Regex;
use serde::Deserialize;
use sonora_shared::{
    ResolvedBiliInput, ResolvedBiliVideo, SearchResultPage, SonoraError, Track, TrackPart,
};
use url::Url;

use crate::client::{now_unix_secs, BiliClient};

fn string_or_int<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    Ok(match val {
        serde_json::Value::String(s) => s,
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

#[derive(Debug, Deserialize)]
struct ViewData {
    bvid: String,
    aid: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    title: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pic: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    duration: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    videos: i64,
    owner: ViewOwner,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pages: Vec<ViewPage>,
}

#[derive(Debug, Deserialize)]
struct ViewOwner {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    mid: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    name: String,
}

#[derive(Debug, Deserialize)]
struct ViewPage {
    cid: i64,
    page: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    part: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    duration: i64,
}

#[derive(Debug, Deserialize)]
struct SearchData {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    num_results: u64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    num_pages: u32,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    page: u32,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pagesize: u32,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    result: Vec<SearchVideoItem>,
}

#[derive(Debug, Deserialize)]
struct SearchVideoItem {
    #[serde(default, deserialize_with = "crate::client::null_default")]
    bvid: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    aid: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    title: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    mid: i64,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    author: String,
    #[serde(default, deserialize_with = "crate::client::null_default")]
    pic: String,
    #[serde(default, deserialize_with = "string_or_int")]
    duration: String,
}

/// Returns true when a Bilibili `/x/web-interface/view` error indicates the video is
/// genuinely deleted, hidden, or unavailable (as opposed to transient network/rate-limit errors).
pub fn is_video_invalid_error(err: &SonoraError) -> bool {
    matches!(
        err,
        SonoraError::Api {
            code: -404 | 62002 | 62004 | 62012,
            ..
        } | SonoraError::NotFound(_)
    )
}

impl BiliClient {
    pub async fn get_video_view(&self, bvid: &str) -> Result<(Track, Vec<TrackPart>), SonoraError> {
        let url = self.api_url(&format!(
            "/x/web-interface/view?bvid={}",
            urlencoding::encode(bvid)
        ));
        let data: ViewData = self.get_json(&url).await?;
        let now = now_unix_secs() as i64;
        let parts: Vec<TrackPart> = data
            .pages
            .into_iter()
            .map(|p| TrackPart {
                bvid: data.bvid.clone(),
                cid: p.cid,
                page_num: p.page,
                part_title: p.part,
                duration_sec: p.duration,
            })
            .collect();
        let track = Track {
            bvid: data.bvid,
            aid: data.aid,
            title: data.title,
            owner_mid: data.owner.mid,
            owner_name: data.owner.name,
            cover_url: normalize_url(&data.pic),
            cover_hash: None,
            duration_sec: data.duration,
            page_count: data.videos.max(parts.len() as i64).max(1),
            is_invalid: false,
            palette: None,
            updated_at: now,
        };
        Ok((track, parts))
    }

    pub async fn get_video_view_by_aid(
        &self,
        aid: i64,
    ) -> Result<(Track, Vec<TrackPart>), SonoraError> {
        let url = self.api_url(&format!("/x/web-interface/view?aid={aid}"));
        let data: ViewData = self.get_json(&url).await?;
        let now = now_unix_secs() as i64;
        let parts: Vec<TrackPart> = data
            .pages
            .into_iter()
            .map(|p| TrackPart {
                bvid: data.bvid.clone(),
                cid: p.cid,
                page_num: p.page,
                part_title: p.part,
                duration_sec: p.duration,
            })
            .collect();
        let track = Track {
            bvid: data.bvid,
            aid: data.aid,
            title: data.title,
            owner_mid: data.owner.mid,
            owner_name: data.owner.name,
            cover_url: normalize_url(&data.pic),
            cover_hash: None,
            duration_sec: data.duration,
            page_count: data.videos.max(parts.len() as i64).max(1),
            is_invalid: false,
            palette: None,
            updated_at: now,
        };
        Ok((track, parts))
    }

    pub async fn search_videos(
        &self,
        keyword: &str,
        page: u32,
    ) -> Result<SearchResultPage, SonoraError> {
        let params = vec![
            ("search_type".into(), "video".into()),
            ("keyword".into(), keyword.to_string()),
            ("page".into(), page.max(1).to_string()),
        ];
        let data: SearchData = self
            .get_wbi_json(
                "https://api.bilibili.com/x/web-interface/wbi/search/type",
                params,
            )
            .await?;
        let now = now_unix_secs() as i64;
        let items: Vec<Track> = data
            .result
            .into_iter()
            .filter(|i| !i.bvid.is_empty())
            .map(|i| Track {
                bvid: i.bvid,
                aid: i.aid,
                title: strip_html_tags(&i.title),
                owner_mid: i.mid,
                owner_name: i.author,
                cover_url: normalize_url(&i.pic),
                cover_hash: None,
                duration_sec: parse_duration_str(&i.duration),
                page_count: 1,
                is_invalid: false,
                palette: None,
                updated_at: now,
            })
            .collect();
        let cur_page = data.page.max(page.max(1));
        let page_size = data.pagesize.max(20);
        let has_more = if data.num_pages > 0 {
            cur_page < data.num_pages
        } else {
            !items.is_empty() && (cur_page as u64 * page_size as u64) < data.num_results
        };
        Ok(SearchResultPage {
            items,
            page: cur_page,
            page_size,
            total: data.num_results,
            has_more,
        })
    }

    /// Resolves direct BV/av identifiers, full bilibili video URLs, share text, or `b23.tv` short links.
    pub async fn resolve_bili_input(&self, input: &str) -> Result<ResolvedBiliInput, SonoraError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(SonoraError::InvalidInput(
                "请输入有效的 B 站链接或 BV/AV 号".into(),
            ));
        }
        if let Some(parsed) = parse_bili_input(trimmed) {
            return Ok(parsed);
        }

        if let Some((short_url, fallback_page)) = extract_b23_short_url(trimmed) {
            return self.resolve_short_url(&short_url, fallback_page).await;
        }

        Err(SonoraError::InvalidInput(format!(
            "无法解析该 B 站链接或视频号：{trimmed}"
        )))
    }

    /// Follows a short link (e.g. `https://b23.tv/...`) and parses the final redirected URL,
    /// preserving any 1-based `?p=N` page parameter from the redirect target or original short URL.
    pub async fn resolve_short_url(
        &self,
        short_url: &str,
        fallback_page: Option<u32>,
    ) -> Result<ResolvedBiliInput, SonoraError> {
        let resp = self.public_get(short_url).await?;
        let final_url = resp.url().as_str().to_string();
        if let Some(parsed) = parse_bili_input(&final_url) {
            return Ok(with_fallback_page(parsed, fallback_page));
        }
        if let Some(loc) = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(parsed) = parse_bili_input(loc) {
                return Ok(with_fallback_page(parsed, fallback_page));
            }
        }
        Err(SonoraError::InvalidInput(
            "短链跳转目标不是有效的 B 站视频地址".into(),
        ))
    }

    /// Unified resolution pipeline for BV, AV, full URLs, and `b23.tv` short links:
    /// resolves the identifier, loads video metadata & parts (`get_video_view` / `get_video_view_by_aid`),
    /// and selects the 1-based requested part with explicit out-of-range detection.
    pub async fn resolve_bili_video(&self, input: &str) -> Result<ResolvedBiliVideo, SonoraError> {
        let resolved = self.resolve_bili_input(input).await?;
        let (track, parts, requested_page) = match &resolved {
            ResolvedBiliInput::Bvid { bvid, page } => {
                let (t, p) = self.get_video_view(bvid).await?;
                (t, p, *page)
            }
            ResolvedBiliInput::Aid { aid, page } => {
                let (t, p) = self.get_video_view_by_aid(*aid).await?;
                (t, p, *page)
            }
        };
        let (selected_part, page_out_of_range, warning) = select_video_part(&parts, requested_page);
        Ok(ResolvedBiliVideo {
            input: resolved,
            track,
            parts,
            requested_page,
            selected_part,
            page_out_of_range,
            warning,
        })
    }
}

fn with_fallback_page(parsed: ResolvedBiliInput, fallback_page: Option<u32>) -> ResolvedBiliInput {
    match parsed {
        ResolvedBiliInput::Bvid { bvid, page } => ResolvedBiliInput::Bvid {
            bvid,
            page: page.or(fallback_page),
        },
        ResolvedBiliInput::Aid { aid, page } => ResolvedBiliInput::Aid {
            aid,
            page: page.or(fallback_page),
        },
    }
}

/// Extracts a `b23.tv` short link (even from share text) and any `?p=N` parameter attached to it.
pub fn extract_b23_short_url(input: &str) -> Option<(String, Option<u32>)> {
    static CAND_RE: OnceLock<Regex> = OnceLock::new();
    let re = CAND_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:https?://)?[0-9A-Za-z.-]+\.[A-Za-z]{2,}/[0-9A-Za-z._~:/?#\[\]@!$&'()*+,;=%-]+",
        )
        .unwrap()
    });
    for m in re.find_iter(input.trim()) {
        let raw = m.as_str().trim_end_matches(|c: char| {
            matches!(
                c,
                ')' | ']' | '》' | '】' | ',' | '，' | ';' | '；' | '.' | '。'
            )
        });
        let normalized = if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        let Ok(parsed_url) = Url::parse(&normalized) else {
            continue;
        };
        let Some(host) = parsed_url.host_str() else {
            continue;
        };
        let host_lower = host.to_ascii_lowercase();
        if host_lower == "b23.tv" || host_lower.ends_with(".b23.tv") {
            let page = extract_page_from_url(&parsed_url);
            return Some((parsed_url.to_string(), page));
        }
    }
    None
}

fn extract_page_from_url(url: &Url) -> Option<u32> {
    url.query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case("p"))
        .and_then(|(_, v)| parse_page_value(&v))
}

fn parse_page_value(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.parse::<i64>() {
        Ok(v) if v <= 0 => Some(0), // Preserve non-positive page as 0 so caller emits out-of-range warning.
        Ok(v) if v > u32::MAX as i64 => Some(u32::MAX),
        Ok(v) => Some(v as u32),
        Err(_) => None,
    }
}

/// Selects the target part using 1-based page numbering and returns `(selected_part, page_out_of_range, warning)`.
pub fn select_video_part(
    parts: &[TrackPart],
    requested_page: Option<u32>,
) -> (Option<TrackPart>, bool, Option<String>) {
    if parts.is_empty() {
        return match requested_page {
            Some(p) => (
                None,
                true,
                Some(format!("指定分 P（P{p}）不可用：该视频暂无可播放分 P")),
            ),
            None => (None, false, None),
        };
    }

    let Some(req_p) = requested_page else {
        return (parts.first().cloned(), false, None);
    };

    if req_p == 0 {
        return (
            None,
            true,
            Some(format!(
                "指定分 P（P0）无效：分 P 页号从 1 开始，该视频共有 {} 个分 P（有效范围 P1~P{}）",
                parts.len(),
                parts.len()
            )),
        );
    }

    if let Some(exact) = parts.iter().find(|part| part.page_num == req_p as i64) {
        return (Some(exact.clone()), false, None);
    }
    if let Some(by_idx) = parts.get((req_p - 1) as usize) {
        return (Some(by_idx.clone()), false, None);
    }

    (
        None,
        true,
        Some(format!(
            "指定分 P（P{req_p}）超出范围：该视频共有 {} 个分 P（有效范围 P1~P{}）",
            parts.len(),
            parts.len()
        )),
    )
}

/// Pure parser for BV IDs, av IDs, full Bilibili video URLs (with or without scheme),
/// and share text containing a Bilibili video link or ID. Preserves 1-based `?p=N` / `p=N`.
pub fn parse_bili_input(input: &str) -> Option<ResolvedBiliInput> {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    static PAGE_INLINE_RE: OnceLock<Regex> = OnceLock::new();
    static BV_RE: OnceLock<Regex> = OnceLock::new();
    static AV_RE: OnceLock<Regex> = OnceLock::new();

    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Try parsing an embedded or standalone URL first (handles bilibili.com, m.bilibili.com, watchlater?bvid=..., etc.).
    let url_re = URL_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:https?://)?(?:(?:www|m)\.)?bilibili\.com/[^\s\u{3000}]+").unwrap()
    });
    let mut url_page: Option<u32> = None;
    if let Some(u) = Url::parse(trimmed).ok().or_else(|| {
        let m = url_re.find(trimmed)?;
        let raw = m.as_str().trim_end_matches(|c: char| {
            matches!(
                c,
                ')' | ']' | '》' | '】' | ',' | '，' | ';' | '；' | '.' | '。'
            )
        });
        let candidate = if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        Url::parse(&candidate).ok()
    }) {
        url_page = extract_page_from_url(&u);
        // Check `?bvid=BV...` or `?aid=123` query parameters as well as path.
        if let Some((_, q_bvid)) = u
            .query_pairs()
            .find(|(k, _)| k.eq_ignore_ascii_case("bvid"))
        {
            let bv_re = BV_RE.get_or_init(|| Regex::new(r"(?i)\b(BV[0-9A-Za-z]{10})\b").unwrap());
            if let Some(cap) = bv_re.captures(&q_bvid) {
                let bvid = normalize_bvid(&cap[1]);
                return Some(ResolvedBiliInput::Bvid {
                    bvid,
                    page: url_page,
                });
            }
        }
        if let Some((_, q_aid)) = u.query_pairs().find(|(k, _)| k.eq_ignore_ascii_case("aid")) {
            if let Ok(aid) = q_aid.trim().parse::<i64>() {
                if aid > 0 {
                    return Some(ResolvedBiliInput::Aid {
                        aid,
                        page: url_page,
                    });
                }
            }
        }
    }

    // 2. Fallback inline page syntax (e.g. `BV1xx411c7mD?p=3`, `av170001 p=2`, `BV1xx411c7mD P3`).
    let page_inline_re =
        PAGE_INLINE_RE.get_or_init(|| Regex::new(r"(?i)(?:[?&]p=|\bp=|\bp)(\-?\d+)\b").unwrap());
    let page = url_page.or_else(|| {
        page_inline_re
            .captures(trimmed)
            .and_then(|cap| parse_page_value(&cap[1]))
    });

    let bv_re = BV_RE.get_or_init(|| Regex::new(r"(?i)\b(BV[0-9A-Za-z]{10})\b").unwrap());
    if let Some(cap) = bv_re.captures(trimmed) {
        return Some(ResolvedBiliInput::Bvid {
            bvid: normalize_bvid(&cap[1]),
            page,
        });
    }

    let av_re = AV_RE.get_or_init(|| Regex::new(r"(?i)\bav(\d+)\b").unwrap());
    if let Some(cap) = av_re.captures(trimmed) {
        if let Ok(aid) = cap[1].parse::<i64>() {
            if aid > 0 {
                return Some(ResolvedBiliInput::Aid { aid, page });
            }
        }
    }

    None
}

fn normalize_bvid(raw: &str) -> String {
    let mut bvid = raw.to_string();
    if bvid.len() >= 2 && !bvid.starts_with("BV") {
        bvid.replace_range(0..2, "BV");
    }
    bvid
}

fn strip_html_tags(input: &str) -> String {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
    let stripped = re.replace_all(input, "");
    stripped
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn parse_duration_str(s: &str) -> i64 {
    let mut total = 0i64;
    for part in s.split(':') {
        if let Ok(v) = part.trim().parse::<i64>() {
            total = total * 60 + v;
        }
    }
    total
}

fn normalize_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bv_av_and_urls_with_page() {
        assert_eq!(
            parse_bili_input("BV1xx411c7mD"),
            Some(ResolvedBiliInput::Bvid {
                bvid: "BV1xx411c7mD".into(),
                page: None,
            })
        );
        assert_eq!(
            parse_bili_input("av170001"),
            Some(ResolvedBiliInput::Aid {
                aid: 170001,
                page: None,
            })
        );
        assert_eq!(
            parse_bili_input("https://www.bilibili.com/video/BV1GJ411x7h7/?p=3&vd_source=abc"),
            Some(ResolvedBiliInput::Bvid {
                bvid: "BV1GJ411x7h7".into(),
                page: Some(3),
            })
        );
        assert_eq!(parse_bili_input("not a bili link"), None);
    }

    #[test]
    fn strips_search_highlight_tags() {
        assert_eq!(
            strip_html_tags(r#"<em class="keyword">Hi-Res</em> &amp; FLAC"#),
            "Hi-Res & FLAC"
        );
    }

    #[test]
    fn parses_mm_ss_duration() {
        assert_eq!(parse_duration_str("4:12"), 252);
        assert_eq!(parse_duration_str("1:02:03"), 3723);
    }

    #[test]
    fn null_pages_and_int_duration_deserialize_safely() {
        let view: ViewData = serde_json::from_str(
            r#"{"bvid":"BV1xx411c7mD","aid":1,"title":"t","pic":null,"duration":null,"videos":null,"owner":{"mid":1,"name":null},"pages":null}"#,
        )
        .unwrap();
        assert!(view.pages.is_empty());

        let search: SearchData = serde_json::from_str(
            r#"{"result":[{"bvid":"BV1xx411c7mD","duration":185,"title":null}]}"#,
        )
        .unwrap();
        assert_eq!(search.result[0].duration, "185");
    }

    #[test]
    fn l02_unified_parser_handles_bv_av_urls_share_text_b23_and_out_of_range_parts() {
        // Lowercase bv, av, inline page, URL without scheme, mobile URL, watchlater query, share text.
        assert_eq!(
            parse_bili_input("bv1GJ411x7h7?p=2"),
            Some(ResolvedBiliInput::Bvid {
                bvid: "BV1GJ411x7h7".into(),
                page: Some(2),
            })
        );
        assert_eq!(
            parse_bili_input("AV170001 p=4"),
            Some(ResolvedBiliInput::Aid {
                aid: 170001,
                page: Some(4),
            })
        );
        assert_eq!(
            parse_bili_input("m.bilibili.com/video/av170001?p=3&spm_id_from=333"),
            Some(ResolvedBiliInput::Aid {
                aid: 170001,
                page: Some(3),
            })
        );
        assert_eq!(
            parse_bili_input(
                "【神曲现场】https://www.bilibili.com/video/BV1GJ411x7h7?p=5 快来听！"
            ),
            Some(ResolvedBiliInput::Bvid {
                bvid: "BV1GJ411x7h7".into(),
                page: Some(5),
            })
        );
        assert_eq!(
            parse_bili_input("https://www.bilibili.com/list/watchlater?bvid=BV1xx411c7mD&p=2"),
            Some(ResolvedBiliInput::Bvid {
                bvid: "BV1xx411c7mD".into(),
                page: Some(2),
            })
        );
        // p=0 is preserved as Some(0) so select_video_part emits a clear 1-based out-of-range warning.
        assert_eq!(
            parse_bili_input("https://www.bilibili.com/video/BV1GJ411x7h7?p=0"),
            Some(ResolvedBiliInput::Bvid {
                bvid: "BV1GJ411x7h7".into(),
                page: Some(0),
            })
        );

        // Short link extraction from share text preserves fallback `?p=N`.
        assert_eq!(
            extract_b23_short_url("【分享】https://b23.tv/abcXYZ1?p=2 推荐给你"),
            Some(("https://b23.tv/abcXYZ1?p=2".into(), Some(2)))
        );
        assert_eq!(
            extract_b23_short_url("b23.tv/BV1xx411c7mD"),
            Some(("https://b23.tv/BV1xx411c7mD".into(), None))
        );
        // Reject non-b23 domains.
        assert_eq!(extract_b23_short_url("https://evil-b23.tv/abc"), None);

        // Part selection & out-of-range handling (1-based).
        let parts = vec![
            TrackPart {
                bvid: "BV1TEST00001".into(),
                cid: 101,
                page_num: 1,
                part_title: "第一首".into(),
                duration_sec: 180,
            },
            TrackPart {
                bvid: "BV1TEST00001".into(),
                cid: 102,
                page_num: 2,
                part_title: "第二首".into(),
                duration_sec: 200,
            },
        ];

        let (sel_none, oor_none, warn_none) = select_video_part(&parts, None);
        assert_eq!(sel_none.unwrap().cid, 101);
        assert!(!oor_none);
        assert!(warn_none.is_none());

        let (sel_p2, oor_p2, warn_p2) = select_video_part(&parts, Some(2));
        assert_eq!(sel_p2.unwrap().cid, 102);
        assert!(!oor_p2);
        assert!(warn_p2.is_none());

        let (sel_p0, oor_p0, warn_p0) = select_video_part(&parts, Some(0));
        assert!(sel_p0.is_none());
        assert!(oor_p0);
        assert!(warn_p0.unwrap().contains("从 1 开始"));

        let (sel_p5, oor_p5, warn_p5) = select_video_part(&parts, Some(5));
        assert!(sel_p5.is_none());
        assert!(oor_p5);
        assert!(warn_p5.unwrap().contains("超出范围"));
    }

    #[tokio::test]
    async fn l02_short_url_redirect_preserves_target_or_fallback_page() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 1024];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /s1 ") {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{addr}/video/BV1GJ411x7h7?p=3\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else if req.starts_with("GET /s2 ") {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{addr}/video/av170001\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else {
                    let resp =
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK";
                    let _ = socket.write_all(resp.as_bytes()).await;
                }
            }
        });

        let client = BiliClient::new().unwrap();
        let r1 = client
            .resolve_short_url(&format!("http://{addr}/s1"), None)
            .await
            .unwrap();
        assert_eq!(
            r1,
            ResolvedBiliInput::Bvid {
                bvid: "BV1GJ411x7h7".into(),
                page: Some(3),
            }
        );

        let r2 = client
            .resolve_short_url(&format!("http://{addr}/s2"), Some(2))
            .await
            .unwrap();
        assert_eq!(
            r2,
            ResolvedBiliInput::Aid {
                aid: 170001,
                page: Some(2),
            }
        );
        let _ = server.await;
    }
}
