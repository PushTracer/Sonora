//! Candidate providers receive a query and return data. Only the host may persist a choice.
use super::*;
use crate::SearchCancelRegistry;
use std::time::Duration;

pub const SOURCES: [&str; 3] = ["bili_cc", "lrclib", "netease"];
pub struct Query<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub video: Option<(&'a str, i64)>,
    pub duration: i64,
}
trait Provider {
    fn name(&self) -> &'static str;
    async fn candidates(&self, q: &Query<'_>) -> Result<Vec<LyricsCandidate>, SonoraError>;
}
struct PublicProvider(&'static str);
impl Provider for PublicProvider {
    fn name(&self) -> &'static str {
        self.0
    }
    async fn candidates(&self, q: &Query<'_>) -> Result<Vec<LyricsCandidate>, SonoraError> {
        // No AppState, login client, credentials or writable store crosses the boundary.
        let client = sonora_bili::BiliClient::new()?;
        match self.0 {
            "bili_cc" => {
                let Some((bv, cid)) = q.video else {
                    return Ok(vec![]);
                };
                Ok(client
                    .fetch_bili_cc_subtitle(bv, cid)
                    .await?
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| LyricsCandidate {
                        confidence: 0,
                        id: format!("bili_cc:{bv}:{cid}"),
                        source: "bili_cc".into(),
                        title: q.title.into(),
                        artist: q.artist.into(),
                        duration_sec: None,
                        synced_lyrics: Some(s),
                        plain_lyrics: None,
                    })
                    .into_iter()
                    .collect())
            }
            "lrclib" => client.search_lrclib(q.title, q.artist).await,
            "netease" => {
                client
                    .search_netease_lyrics(&format!("{} {}", q.artist, q.title))
                    .await
            }
            _ => Ok(vec![]),
        }
    }
}

fn score(q: &Query<'_>, c: &LyricsCandidate) -> i32 {
    if c.source == "bili_cc" && q.video.is_some() {
        return 101;
    }
    let similarity = |a: &str, b: &str, weight: i32| {
        let x = a.trim().to_lowercase();
        let y = b.trim().to_lowercase();
        if x.is_empty() || y.is_empty() {
            0
        } else if x == y {
            weight
        } else if x.contains(&y) || y.contains(&x) {
            weight * 2 / 3
        } else {
            0
        }
    };
    let duration = match c.duration_sec {
        Some(d) if q.duration > 0 && d > 0 => match q.duration.abs_diff(d) {
            0..=2 => 20,
            3..=7 => 12,
            8..=15 => 4,
            _ => -15,
        },
        _ => 0,
    };
    similarity(q.title, &c.title, 55)
        + similarity(q.artist, &c.artist, 20)
        + duration
        + if c.synced_lyrics.is_some() { 5 } else { 0 }
}

async fn fetch(
    p: &impl Provider,
    q: &Query<'_>,
    order: &[String],
    limit: Duration,
) -> Vec<LyricsCandidate> {
    if !order.iter().any(|s| s == p.name()) {
        return vec![];
    }
    tokio::time::timeout(limit, p.candidates(q))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}
async fn cancellable<T>(
    reg: &SearchCancelRegistry,
    scope: &str,
    task: impl std::future::Future<Output = T>,
) -> Result<T, SonoraError> {
    let (id, mut stop) = reg.begin(scope);
    let result = tokio::select! {biased; _=stop.changed()=>Err(SonoraError::Cancelled),value=task=>Ok(value)};
    reg.finish(scope, id);
    result
}
pub async fn search(
    state: &AppState,
    q: Query<'_>,
    scope: &str,
) -> Result<Vec<LyricsCandidate>, SonoraError> {
    let prefs = state.db.get_settings().await?;
    let mut order = prefs.lyric_sources;
    if let Some((bv, cid)) = q.video {
        if let Some(lock) = prefs.lyric_locks.get(&format!("{bv}:{cid}")) {
            order.retain(|s| s == lock);
        }
    }
    cancellable(&state.search_cancel, scope, async {
        let limit = Duration::from_secs(7);
        let (mut results, lr, ne) = tokio::join!(
            fetch(&PublicProvider("bili_cc"), &q, &order, limit),
            fetch(&PublicProvider("lrclib"), &q, &order, limit),
            fetch(&PublicProvider("netease"), &q, &order, limit)
        );
        results.extend(lr);
        results.extend(ne);
        results.retain(|c| {
            [&c.synced_lyrics, &c.plain_lyrics]
                .iter()
                .any(|s| s.as_ref().is_some_and(|v| !v.trim().is_empty()))
        });
        for candidate in &mut results {
            candidate.confidence = score(&q, candidate).clamp(0, 100) as u8;
        }
        results.sort_by_key(|c| {
            (
                -score(&q, c),
                order
                    .iter()
                    .position(|s| s == &c.source)
                    .unwrap_or(usize::MAX),
            )
        });
        results
    })
    .await
}

#[tauri::command]
pub async fn lyrics_preferences(
    state: State<'_, AppState>,
    order: Option<Vec<String>>,
    lock: Option<(String, String)>,
) -> Result<(), SonoraError> {
    let mut settings = state.db.get_settings().await?;
    if let Some(list) = order {
        if list.len() > 3
            || list
                .iter()
                .enumerate()
                .any(|(i, s)| !SOURCES.contains(&s.as_str()) || list[..i].contains(s))
        {
            return Err(SonoraError::InvalidInput("歌词来源无效".into()));
        }
        settings.lyric_sources = list;
    }
    if let Some((key, name)) = lock {
        if name.is_empty() {
            settings.lyric_locks.remove(&key);
        } else if SOURCES.contains(&name.as_str()) && key.len() < 128 {
            settings.lyric_locks.insert(key, name);
        } else {
            return Err(SonoraError::InvalidInput("无法锁定该来源".into()));
        }
    }
    state.db.save_settings(&settings, now_secs()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Slow;
    impl Provider for Slow {
        fn name(&self) -> &'static str {
            "slow"
        }
        async fn candidates(&self, _: &Query<'_>) -> Result<Vec<LyricsCandidate>, SonoraError> {
            std::future::pending().await
        }
    }
    #[tokio::test]
    async fn d08_disable_timeout_and_cancel() {
        let q = Query {
            title: "track",
            artist: "artist",
            video: None,
            duration: 100,
        };
        let order = vec!["slow".into()];
        let reg = SearchCancelRegistry::default();
        assert!(fetch(&Slow, &q, &[], Duration::from_secs(60))
            .await
            .is_empty());
        assert!(fetch(&Slow, &q, &order, Duration::from_millis(1))
            .await
            .is_empty());
        let (result, _) = tokio::join!(
            cancellable(
                &reg,
                "lyrics",
                fetch(&Slow, &q, &order, Duration::from_secs(30))
            ),
            async {
                tokio::task::yield_now().await;
                reg.cancel("lyrics")
            }
        );
        assert!(matches!(result, Err(SonoraError::Cancelled)));
    }
    #[test]
    fn d04_confidence() {
        let q = Query {
            title: "track",
            artist: "artist",
            video: None,
            duration: 100,
        };
        let mut c = LyricsCandidate {
            confidence: 0,
            id: "a".into(),
            title: "Track".into(),
            artist: "artist".into(),
            duration_sec: Some(101),
            source: "lrclib".into(),
            synced_lyrics: Some("line".into()),
            plain_lyrics: None,
        };
        assert_eq!(score(&q, &c), 100);
        c.duration_sec = Some(145);
        assert_eq!(score(&q, &c), 65);
        c.artist = "other".into();
        assert_eq!(score(&q, &c), 45);
    }
}
