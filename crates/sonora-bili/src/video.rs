use std::sync::OnceLock;

use regex::Regex;
use serde::Deserialize;
use sonora_shared::{ResolvedBiliInput, SearchResultPage, SonoraError, Track, TrackPart};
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

impl BiliClient {
    pub async fn get_video_view(&self, bvid: &str) -> Result<(Track, Vec<TrackPart>), SonoraError> {
        let url = format!(
            "https://api.bilibili.com/x/web-interface/view?bvid={}",
            urlencoding::encode(bvid)
        );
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

    pub async fn get_video_view_by_aid(&self, aid: i64) -> Result<(Track, Vec<TrackPart>), SonoraError> {
        let url = format!("https://api.bilibili.com/x/web-interface/view?aid={aid}");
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
            .get_wbi_json("https://api.bilibili.com/x/web-interface/wbi/search/type", params)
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
        Ok(SearchResultPage {
            items,
            page: cur_page,
            page_size: data.pagesize.max(20),
            total: data.num_results,
            has_more: cur_page < data.num_pages,
        })
    }

    /// Resolves direct BV/av identifiers, full bilibili video URLs, or `b23.tv` short links.
    pub async fn resolve_bili_input(&self, input: &str) -> Result<ResolvedBiliInput, SonoraError> {
        let trimmed = input.trim();
        if let Some(parsed) = parse_bili_input(trimmed) {
            return Ok(parsed);
        }

        if trimmed.contains("b23.tv") {
            let candidate = if trimmed.starts_with("http") {
                trimmed.to_string()
            } else {
                format!("https://{trimmed}")
            };
            let resp = self.send_get_raw(&candidate).await?;
            let final_url = resp.url().as_str().to_string();
            if let Some(parsed) = parse_bili_input(&final_url) {
                return Ok(parsed);
            }
        }

        Err(SonoraError::InvalidInput(format!(
            "cannot resolve Bilibili link or ID: {trimmed}"
        )))
    }
}

/// Pure parser for BV IDs, av IDs, and full Bilibili video URLs.
pub fn parse_bili_input(input: &str) -> Option<ResolvedBiliInput> {
    static BV_RE: OnceLock<Regex> = OnceLock::new();
    static AV_RE: OnceLock<Regex> = OnceLock::new();

    let trimmed = input.trim();
    let page = Url::parse(trimmed).ok().and_then(|u| {
        u.query_pairs()
            .find(|(k, _)| k == "p")
            .and_then(|(_, v)| v.parse::<u32>().ok())
    });

    let bv_re = BV_RE.get_or_init(|| Regex::new(r"(?i)\b(BV[0-9A-Za-z]{10})\b").unwrap());
    if let Some(cap) = bv_re.captures(trimmed) {
        let mut bvid = cap[1].to_string();
        if bvid.starts_with("bv") || bvid.starts_with("Bv") || bvid.starts_with("bV") {
            bvid.replace_range(0..2, "BV");
        }
        return Some(ResolvedBiliInput::Bvid { bvid, page });
    }

    let av_re = AV_RE.get_or_init(|| Regex::new(r"(?i)\bav(\d+)\b").unwrap());
    if let Some(cap) = av_re.captures(trimmed) {
        if let Ok(aid) = cap[1].parse::<i64>() {
            return Some(ResolvedBiliInput::Aid { aid, page });
        }
    }

    None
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
}
