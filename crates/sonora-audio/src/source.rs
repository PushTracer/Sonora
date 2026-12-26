use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moka::sync::Cache;
use reqwest::header::{RANGE, REFERER, USER_AGENT};
use sonora_shared::SonoraError;
use symphonia::core::io::MediaSource;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

pub const CHUNK_SIZE_BYTES: usize = 64 * 1024;
const PREFETCH_CHUNKS: usize = 3;
const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

pub type UrlRefreshCallback = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Vec<String>, SonoraError>> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct ChunkedHttpSourceConfig {
    pub cache_key: String,
    pub cache_dir: PathBuf,
    pub urls: Vec<String>,
    pub refresh_urls: Option<UrlRefreshCallback>,
    /// Optional shared pooled HTTP client reusing TCP/TLS/HTTP2 connections across tracks.
    pub http_client: Option<reqwest::Client>,
}

/// 256KB-aligned sparse HTTP Range `MediaSource` for Symphonia fMP4 (`sidx`/`moof`) streaming.
/// Supports CDN failover, transparent 403/410 URL refresh, disk caching, and seek-cancelled prefetch.
pub struct ChunkedHttpSource {
    http: reqwest::Client,
    runtime: tokio::runtime::Handle,
    urls: Arc<Mutex<Vec<String>>>,
    refresh_urls: Option<UrlRefreshCallback>,
    total_len: u64,
    pos: u64,
    chunk_count: usize,
    bitmap: Arc<Mutex<Vec<bool>>>,
    cache_file: Arc<Mutex<File>>,
    cache_path: PathBuf,
    hot_chunks: Cache<usize, Arc<Vec<u8>>>,
    buffered_bytes: Arc<AtomicU64>,
    seekable: Arc<AtomicBool>,
    last_prefetch_chunk: usize,
    prefetch_cancel: CancellationToken,
    in_flight: Arc<Mutex<HashSet<usize>>>,
}

impl ChunkedHttpSource {
    pub fn open(
        runtime: tokio::runtime::Handle,
        config: ChunkedHttpSourceConfig,
    ) -> Result<Self, SonoraError> {
        if config.urls.is_empty() {
            return Err(SonoraError::InvalidInput(
                "audio source requires at least one URL".into(),
            ));
        }

        let http = match config.http_client {
            Some(c) => c,
            None => reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .pool_max_idle_per_host(8)
                .build()
                .map_err(|e| SonoraError::Network(format!("audio http client error: {e}")))?,
        };

        std::fs::create_dir_all(&config.cache_dir)
            .map_err(|e| SonoraError::Cache(format!("failed to create audio cache dir: {e}")))?;
        let safe_name: String = config
            .cache_key
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let cache_path = config.cache_dir.join(format!("{safe_name}.m4s"));

        let urls = Arc::new(Mutex::new(config.urls));
        // Fetch chunk 0 synchronously on the decode thread to learn exact total byte length
        // from Content-Range so Symphonia's `isomp4` probe can seek reliably.
        let (chunk0, total_len) = runtime.block_on(fetch_range_with_retry(
            &http,
            &urls,
            config.refresh_urls.as_ref(),
            0,
            CHUNK_SIZE_BYTES as u64 - 1,
        ))?;

        if total_len == 0 {
            return Err(SonoraError::Network(
                "remote audio resource reported zero length".into(),
            ));
        }

        let chunk_count = ((total_len as usize) + CHUNK_SIZE_BYTES - 1) / CHUNK_SIZE_BYTES;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&cache_path)
            .map_err(|e| SonoraError::Cache(format!("failed to open sparse cache file: {e}")))?;

        let cache_file = Arc::new(Mutex::new(file));
        let bitmap = Arc::new(Mutex::new(vec![false; chunk_count]));
        let hot_chunks = Cache::builder().max_capacity(64).build();
        let buffered_bytes = Arc::new(AtomicU64::new(0));
        let seekable = Arc::new(AtomicBool::new(false));

        write_chunk_to_file(&cache_file, 0, &chunk0)
            .map_err(|e| SonoraError::Cache(format!("failed to write initial chunk: {e}")))?;
        hot_chunks.insert(0, Arc::new(chunk0));
        if let Ok(mut bm) = bitmap.lock() {
            bm[0] = true;
        }
        update_buffered_frontier(&bitmap, total_len, 0, &buffered_bytes);

        let src = Self {
            http,
            runtime,
            urls,
            refresh_urls: config.refresh_urls,
            total_len,
            pos: 0,
            chunk_count,
            bitmap,
            cache_file,
            cache_path,
            hot_chunks,
            buffered_bytes,
            seekable,
            last_prefetch_chunk: 1,
            prefetch_cancel: CancellationToken::new(),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        };
        src.schedule_prefetch(1);
        Ok(src)
    }

    pub fn seekable_handle(&self) -> Arc<AtomicBool> {
        self.seekable.clone()
    }

    pub fn total_len(&self) -> u64 {
        self.total_len
    }

    pub fn cache_path(&self) -> &PathBuf {
        &self.cache_path
    }

    pub fn buffered_bytes_handle(&self) -> Arc<AtomicU64> {
        self.buffered_bytes.clone()
    }

    pub fn cached_bytes(&self) -> u64 {
        let bm = self.bitmap.lock().ok();
        let Some(bm) = bm else { return 0 };
        let mut total = 0u64;
        for (idx, &done) in bm.iter().enumerate() {
            if done {
                total += chunk_len_for_index(idx, self.total_len);
            }
        }
        total
    }

    pub fn bitmap_bytes(&self) -> Vec<u8> {
        let bm = self.bitmap.lock().ok();
        let Some(bm) = bm else { return Vec::new() };
        pack_bitmap(&bm)
    }

    fn ensure_chunk(&self, chunk_idx: usize) -> Result<Arc<Vec<u8>>, std::io::Error> {
        if let Some(cached) = self.hot_chunks.get(&chunk_idx) {
            return Ok(cached);
        }

        let is_on_disk = self
            .bitmap
            .lock()
            .ok()
            .and_then(|bm| bm.get(chunk_idx).copied())
            .unwrap_or(false);
        if is_on_disk {
            let data = read_chunk_from_file(&self.cache_file, chunk_idx, self.total_len)?;
            let arc = Arc::new(data);
            self.hot_chunks.insert(chunk_idx, arc.clone());
            return Ok(arc);
        }

        let start = (chunk_idx as u64) * (CHUNK_SIZE_BYTES as u64);
        let end = (start + CHUNK_SIZE_BYTES as u64 - 1).min(self.total_len.saturating_sub(1));
        let (bytes, _) = self
            .runtime
            .block_on(fetch_range_with_retry(
                &self.http,
                &self.urls,
                self.refresh_urls.as_ref(),
                start,
                end,
            ))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;

        write_chunk_to_file(&self.cache_file, chunk_idx, &bytes)?;
        let arc = Arc::new(bytes);
        self.hot_chunks.insert(chunk_idx, arc.clone());
        if let Ok(mut bm) = self.bitmap.lock() {
            if let Some(slot) = bm.get_mut(chunk_idx) {
                *slot = true;
            }
        }
        update_buffered_frontier(&self.bitmap, self.total_len, self.pos, &self.buffered_bytes);
        Ok(arc)
    }

    fn schedule_prefetch(&self, start_chunk: usize) {
        let cancel = self.prefetch_cancel.clone();
        let http = self.http.clone();
        let urls = self.urls.clone();
        let refresh = self.refresh_urls.clone();
        let bitmap = self.bitmap.clone();
        let cache_file = self.cache_file.clone();
        let hot = self.hot_chunks.clone();
        let total_len = self.total_len;
        let chunk_count = self.chunk_count;
        let buffered = self.buffered_bytes.clone();
        let in_flight = self.in_flight.clone();
        let read_pos = self.pos;

        self.runtime.spawn(async move {
            for offset in 0..PREFETCH_CHUNKS {
                if cancel.is_cancelled() {
                    break;
                }
                let idx = start_chunk + offset;
                if idx >= chunk_count {
                    break;
                }
                let already = bitmap
                    .lock()
                    .ok()
                    .and_then(|bm| bm.get(idx).copied())
                    .unwrap_or(true);
                if already {
                    continue;
                }
                {
                    let Ok(mut set) = in_flight.lock() else {
                        break;
                    };
                    if !set.insert(idx) {
                        continue;
                    }
                }
                let start = (idx as u64) * (CHUNK_SIZE_BYTES as u64);
                let end = (start + CHUNK_SIZE_BYTES as u64 - 1).min(total_len.saturating_sub(1));
                let fetched = fetch_range_with_retry(&http, &urls, refresh.as_ref(), start, end).await;
                if let Ok(mut set) = in_flight.lock() {
                    set.remove(&idx);
                }
                if cancel.is_cancelled() {
                    break;
                }
                match fetched {
                    Ok((data, _)) => {
                        if write_chunk_to_file(&cache_file, idx, &data).is_ok() {
                            hot.insert(idx, Arc::new(data));
                            if let Ok(mut bm) = bitmap.lock() {
                                if let Some(slot) = bm.get_mut(idx) {
                                    *slot = true;
                                }
                            }
                            update_buffered_frontier(&bitmap, total_len, read_pos, &buffered);
                        }
                    }
                    Err(e) => {
                        debug!("prefetch chunk {idx} skipped: {e}");
                        break;
                    }
                }
            }
        });
    }
}

impl Read for ChunkedHttpSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.total_len || buf.is_empty() {
            return Ok(0);
        }
        let chunk_idx = (self.pos / CHUNK_SIZE_BYTES as u64) as usize;
        let offset_in_chunk = (self.pos % CHUNK_SIZE_BYTES as u64) as usize;
        let chunk = self.ensure_chunk(chunk_idx)?;
        if offset_in_chunk >= chunk.len() {
            return Ok(0);
        }
        let available = &chunk[offset_in_chunk..];
        let to_copy = available.len().min(buf.len());
        buf[..to_copy].copy_from_slice(&available[..to_copy]);
        self.pos += to_copy as u64;

        let next_chunk = (self.pos / CHUNK_SIZE_BYTES as u64) as usize + 1;
        if next_chunk != self.last_prefetch_chunk {
            self.last_prefetch_chunk = next_chunk;
            self.schedule_prefetch(next_chunk);
        }
        Ok(to_copy)
    }
}

impl Seek for ChunkedHttpSource {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        let new_pos = match style {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::Current(n) => self.pos as i128 + n as i128,
            SeekFrom::End(n) => self.total_len as i128 + n as i128,
        };
        if new_pos < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before start of stream",
            ));
        }
        let clamped = (new_pos as u64).min(self.total_len);
        if clamped.abs_diff(self.pos) > CHUNK_SIZE_BYTES as u64 {
            // Cancel obsolete prefetch jobs when jumping far away; resume prefetch on next sequential read().
            self.prefetch_cancel.cancel();
            self.prefetch_cancel = CancellationToken::new();
            self.last_prefetch_chunk = usize::MAX;
        }
        self.pos = clamped;
        update_buffered_frontier(&self.bitmap, self.total_len, self.pos, &self.buffered_bytes);
        Ok(self.pos)
    }
}

impl MediaSource for ChunkedHttpSource {
    fn is_seekable(&self) -> bool {
        self.seekable.load(Ordering::Acquire)
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.total_len)
    }
}

async fn fetch_range_with_retry(
    http: &reqwest::Client,
    urls: &Arc<Mutex<Vec<String>>>,
    refresh: Option<&UrlRefreshCallback>,
    start: u64,
    end: u64,
) -> Result<(Vec<u8>, u64), SonoraError> {
    let mut refreshed_once = false;
    loop {
        let candidate_urls = urls
            .lock()
            .map_err(|_| SonoraError::Internal("url lock poisoned".into()))?
            .clone();
        let mut saw_auth_expiry = false;
        let mut last_err: Option<SonoraError> = None;

        for url in candidate_urls {
            let range_header = format!("bytes={start}-{end}");
            let resp = http
                .get(&url)
                .header(USER_AGENT, CHROME_UA)
                .header(REFERER, "https://www.bilibili.com/")
                .header(RANGE, range_header)
                .send()
                .await;

            match resp {
                Ok(r) => {
                    let code = r.status().as_u16();
                    if code == 403 || code == 410 {
                        saw_auth_expiry = true;
                        last_err = Some(SonoraError::Network(format!("CDN returned HTTP {code}")));
                        continue;
                    }
                    if !r.status().is_success() {
                        last_err = Some(SonoraError::Network(format!("CDN returned HTTP {code}")));
                        continue;
                    }
                    let total_len = parse_content_range_total(
                        r.headers()
                            .get("content-range")
                            .and_then(|v| v.to_str().ok()),
                    )
                    .or_else(|| r.content_length().map(|l| start + l))
                    .unwrap_or(0);
                    let bytes = r
                        .bytes()
                        .await
                        .map_err(|e| SonoraError::Network(format!("CDN body read failed: {e}")))?
                        .to_vec();
                    sonora_shared::record_net_rx_bytes(bytes.len() as u64);
                    return Ok((bytes, total_len));
                }
                Err(e) => {
                    last_err = Some(SonoraError::Network(format!("CDN request failed: {e}")));
                }
            }
        }

        if saw_auth_expiry && !refreshed_once {
            if let Some(cb) = refresh {
                refreshed_once = true;
                warn!("CDN 403/410 expired, transparently refreshing playurl");
                let fresh = cb().await?;
                if !fresh.is_empty() {
                    if let Ok(mut guard) = urls.lock() {
                        *guard = fresh;
                    }
                    continue;
                }
            }
        }

        return Err(last_err.unwrap_or_else(|| SonoraError::Network("all CDN mirrors failed".into())));
    }
}

pub fn parse_content_range_total(header: Option<&str>) -> Option<u64> {
    let val = header?.trim();
    let (_, total_str) = val.rsplit_once('/')?;
    if total_str == "*" {
        return None;
    }
    total_str.trim().parse::<u64>().ok()
}

pub fn chunk_len_for_index(idx: usize, total_len: u64) -> u64 {
    let start = (idx as u64).saturating_mul(CHUNK_SIZE_BYTES as u64);
    if start >= total_len {
        return 0;
    }
    (total_len - start).min(CHUNK_SIZE_BYTES as u64)
}

pub fn pack_bitmap(bits: &[bool]) -> Vec<u8> {
    let len = (bits.len() + 7) / 8;
    let mut out = vec![0u8; len];
    for (i, &b) in bits.iter().enumerate() {
        if b {
            out[i / 8] |= 1 << (i % 8);
        }
    }
    out
}

pub fn unpack_bitmap(bytes: &[u8], chunk_count: usize) -> Vec<bool> {
    let mut out = Vec::with_capacity(chunk_count);
    for i in 0..chunk_count {
        let bit = bytes
            .get(i / 8)
            .map(|byte| (byte & (1 << (i % 8))) != 0)
            .unwrap_or(false);
        out.push(bit);
    }
    out
}

fn write_chunk_to_file(
    file: &Arc<Mutex<File>>,
    chunk_idx: usize,
    data: &[u8],
) -> std::io::Result<()> {
    let mut f = file
        .lock()
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "cache file lock poisoned"))?;
    let offset = (chunk_idx as u64) * (CHUNK_SIZE_BYTES as u64);
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(data)?;
    Ok(())
}

fn read_chunk_from_file(
    file: &Arc<Mutex<File>>,
    chunk_idx: usize,
    total_len: u64,
) -> std::io::Result<Vec<u8>> {
    let mut f = file
        .lock()
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "cache file lock poisoned"))?;
    let offset = (chunk_idx as u64) * (CHUNK_SIZE_BYTES as u64);
    let len = chunk_len_for_index(chunk_idx, total_len) as usize;
    let mut buf = vec![0u8; len];
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn update_buffered_frontier(
    bitmap: &Arc<Mutex<Vec<bool>>>,
    total_len: u64,
    pos: u64,
    out: &Arc<AtomicU64>,
) {
    let Ok(bm) = bitmap.lock() else { return };
    let mut idx = (pos / CHUNK_SIZE_BYTES as u64) as usize;
    let mut frontier = (idx as u64) * (CHUNK_SIZE_BYTES as u64);
    while idx < bm.len() && bm[idx] {
        frontier += chunk_len_for_index(idx, total_len);
        idx += 1;
    }
    out.store(frontier.min(total_len), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_range_total_correctly() {
        assert_eq!(parse_content_range_total(Some("bytes 0-262143/5242880")), Some(5_242_880));
        assert_eq!(parse_content_range_total(Some("bytes 0-10/*")), None);
        assert_eq!(parse_content_range_total(None), None);
    }

    #[test]
    fn bitmap_pack_unpack_roundtrip() {
        let bits = vec![true, false, true, true, false, false, false, true, true, false];
        let packed = pack_bitmap(&bits);
        assert_eq!(packed.len(), 2);
        assert_eq!(unpack_bitmap(&packed, bits.len()), bits);
    }

    #[test]
    fn chunk_length_handles_tail_chunk() {
        let total = (CHUNK_SIZE_BYTES as u64) * 2 + 1234;
        assert_eq!(chunk_len_for_index(0, total), CHUNK_SIZE_BYTES as u64);
        assert_eq!(chunk_len_for_index(1, total), CHUNK_SIZE_BYTES as u64);
        assert_eq!(chunk_len_for_index(2, total), 1234);
        assert_eq!(chunk_len_for_index(3, total), 0);
    }
}
