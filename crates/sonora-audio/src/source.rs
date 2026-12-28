use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moka::sync::Cache;
use reqwest::header::{ETAG, RANGE, REFERER, USER_AGENT};
use sonora_shared::{AudioCacheEntry, SonoraError};
use symphonia::core::io::MediaSource;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

pub const CHUNK_SIZE_BYTES: usize = 64 * 1024;
const PREFETCH_CHUNKS: usize = 3;
const PERSIST_EVERY_N_CHUNKS: usize = 4;
const MAX_RANGE_RETRIES: usize = 3;
const DEFAULT_RETRY_BASE_DELAY_MS: u64 = 150;
const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

pub type UrlRefreshCallback = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Vec<String>, SonoraError>> + Send>>
        + Send
        + Sync,
>;

/// Host-injected persistent audio cache index decoupling `sonora-audio` from SQLite/Tauri.
pub trait AudioCacheIndex: Send + Sync + 'static {
    fn load_entry(
        &self,
        cache_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AudioCacheEntry>, SonoraError>> + Send>>;

    fn save_entry(
        &self,
        entry: AudioCacheEntry,
    ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>>;

    fn delete_entry(
        &self,
        cache_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>>;

    fn evict_lru(
        &self,
        max_bytes: u64,
        protected_keys: Vec<String>,
    ) -> Pin<Box<dyn Future<Output = Result<u64, SonoraError>> + Send>>;
}

#[derive(Clone)]
pub struct ChunkedHttpSourceConfig {
    pub cache_key: String,
    pub cache_dir: PathBuf,
    pub urls: Vec<String>,
    pub refresh_urls: Option<UrlRefreshCallback>,
    /// Optional shared pooled HTTP client reusing TCP/TLS/HTTP2 connections across tracks.
    pub http_client: Option<reqwest::Client>,
    /// Optional persistent cache index for restart reuse & LRU eviction.
    pub cache_index: Option<Arc<dyn AudioCacheIndex>>,
    /// Configured audio cache disk budget in bytes (default 2 GiB).
    pub cache_limit_bytes: u64,
    /// Shared set of currently active/prewarming cache keys protected from LRU eviction.
    pub protected_keys: Option<Arc<Mutex<HashMap<String, usize>>>>,
    /// Optional cancellation token to abort initial open/range fetches when a load is superseded.
    pub cancel_token: Option<CancellationToken>,
    /// When true, bypasses & overwrites any previously persisted cache file (e.g. decode-corruption recovery).
    pub ignore_existing_cache: bool,
    /// Base delay (ms) for exponential retry backoff on transient short-reads / timeouts / disconnects.
    pub retry_base_delay_ms: u64,
}

impl ChunkedHttpSourceConfig {
    pub fn simple(
        cache_key: String,
        cache_dir: PathBuf,
        urls: Vec<String>,
        refresh_urls: Option<UrlRefreshCallback>,
        http_client: Option<reqwest::Client>,
    ) -> Self {
        Self {
            cache_key,
            cache_dir,
            urls,
            refresh_urls,
            http_client,
            cache_index: None,
            cache_limit_bytes: 2 * 1024 * 1024 * 1024,
            protected_keys: None,
            cancel_token: None,
            ignore_existing_cache: false,
            retry_base_delay_ms: DEFAULT_RETRY_BASE_DELAY_MS,
        }
    }
}

type InFlightResult = Result<Arc<Vec<u8>>, SonoraError>;
type InFlightMap = Arc<Mutex<HashMap<usize, watch::Receiver<Option<InFlightResult>>>>>;

fn sonora_to_io_error(err: SonoraError) -> std::io::Error {
    let kind = match &err {
        SonoraError::AuthRequired | SonoraError::QrExpired => std::io::ErrorKind::PermissionDenied,
        SonoraError::Api { code, .. } if matches!(*code, -101 | -111 | -401 | -403 | 401 | 403) => {
            std::io::ErrorKind::PermissionDenied
        }
        SonoraError::Decode(_) | SonoraError::NotFound(_) => std::io::ErrorKind::InvalidData,
        SonoraError::Network(msg) if msg.contains("timeout") => std::io::ErrorKind::TimedOut,
        SonoraError::Network(_) | SonoraError::RateLimited { .. } => {
            std::io::ErrorKind::ConnectionReset
        }
        SonoraError::Audio(msg) if msg.to_ascii_lowercase().contains("cancel") => {
            // read_exact retries Interrupted forever, including after a permanent
            // cancellation. Preserve the typed inner error for the decoder.
            std::io::ErrorKind::Other
        }
        _ => std::io::ErrorKind::Other,
    };
    std::io::Error::new(kind, err)
}

// A prewarm and the active stream can share one file. Each open attempt
// owns one reservation, including failures before the source is constructed.
struct CacheLease {
    keys: Arc<Mutex<HashMap<String, usize>>>,
    key: String,
}

impl CacheLease {
    fn acquire(keys: Arc<Mutex<HashMap<String, usize>>>, key: String) -> Result<Self, SonoraError> {
        let mut counts = keys
            .lock()
            .map_err(|_| SonoraError::Cache("缓存占用状态不可用".into()))?;
        *counts.entry(key.clone()).or_default() += 1;
        drop(counts);
        Ok(Self { keys, key })
    }
}

impl Drop for CacheLease {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.keys.lock() {
            if let Some(n) = counts.get_mut(&self.key) {
                *n -= 1;
                if *n == 0 {
                    counts.remove(&self.key);
                }
            }
        }
    }
}

/// 64 KiB-aligned sparse HTTP Range `MediaSource` for Symphonia fMP4 (`sidx`/`moof`) streaming.
/// Supports restart disk-cache reuse with resource validation, strict HTTP 206 verification,
/// CDN failover, single coalesced 403/410 URL refresh, in-flight chunk deduplication, and LRU.
pub struct ChunkedHttpSource {
    cache_key: String,
    http: reqwest::Client,
    runtime: tokio::runtime::Handle,
    urls: Arc<Mutex<Vec<String>>>,
    refresh_urls: Option<UrlRefreshCallback>,
    refresh_lock: Arc<tokio::sync::Mutex<()>>,
    cache_index: Option<Arc<dyn AudioCacheIndex>>,
    cache_limit_bytes: u64,
    protected_keys: Option<Arc<Mutex<HashMap<String, usize>>>>,
    lease: Option<CacheLease>,
    resource_etag: Option<String>,
    total_len: u64,
    pos: u64,
    chunk_count: usize,
    bitmap: Arc<Mutex<Vec<bool>>>,
    dirty_chunks: Arc<AtomicUsize>,
    cache_file: Arc<Mutex<File>>,
    cache_path: PathBuf,
    hot_chunks: Cache<usize, Arc<Vec<u8>>>,
    buffered_bytes: Arc<AtomicU64>,
    seekable: Arc<AtomicBool>,
    last_prefetch_chunk: usize,
    prefetch_cancel: CancellationToken,
    source_cancel: CancellationToken,
    // Only interrupt reads on the transport worker. Preparation and prefetch
    // have their own cancellation scopes and never hold up command handling.
    transport: Option<(std::thread::ThreadId, Arc<tokio::sync::Notify>)>,
    retry_base_delay_ms: u64,
    in_flight: InFlightMap,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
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
        if config
            .cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(SonoraError::Audio("load cancelled".into()));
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
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let cache_path = config.cache_dir.join(format!("{safe_name}.m4s"));

        let lease = config
            .protected_keys
            .clone()
            .map(|keys| CacheLease::acquire(keys, config.cache_key.clone()))
            .transpose()?;

        let urls = Arc::new(Mutex::new(config.urls));
        let refresh_lock = Arc::new(tokio::sync::Mutex::new(()));
        let source_cancel = config.cancel_token.unwrap_or_default();
        let retry_base_delay_ms = if config.retry_base_delay_ms == 0 {
            1
        } else {
            config.retry_base_delay_ms
        };

        // 1. Check persistent cache index for an existing valid entry to reuse across restarts.
        let saved_entry = if config.ignore_existing_cache {
            None
        } else {
            match &config.cache_index {
                Some(idx) => runtime
                    .block_on(idx.load_entry(&config.cache_key))
                    .ok()
                    .flatten(),
                None => None,
            }
        };

        let mut reused_bitmap: Option<Vec<bool>> = None;
        let mut total_len: u64 = 0;
        let mut resource_etag: Option<String> = None;
        let mut initial_chunk0: Option<Vec<u8>> = None;

        if let Some(ref entry) = saved_entry {
            let saved_total = entry.total_bytes.max(0) as u64;
            let expected_chunks =
                ((saved_total as usize).saturating_add(CHUNK_SIZE_BYTES - 1)) / CHUNK_SIZE_BYTES;
            let expected_bm_bytes = expected_chunks.div_ceil(8);
            let disk_ok = cache_path.exists()
                && std::fs::metadata(&cache_path)
                    .map(|m| m.is_file() && m.len() > 0 && m.len() <= saved_total)
                    .unwrap_or(false);
            let bm_valid = saved_total > 0 && entry.chunk_bitmap.len() == expected_bm_bytes;

            if disk_ok && bm_valid {
                let mut bm = unpack_bitmap(&entry.chunk_bitmap, expected_chunks);
                // Cross-check bitmap against actual disk file length (crash/truncation guard).
                let file_len = std::fs::metadata(&cache_path).map(|m| m.len()).unwrap_or(0);
                for (i, bit) in bm.iter_mut().enumerate() {
                    if *bit {
                        let end_off = (i as u64) * (CHUNK_SIZE_BYTES as u64)
                            + chunk_len_for_index(i, saved_total);
                        if end_off > file_len {
                            *bit = false;
                        }
                    }
                }
                if bm.first().copied().unwrap_or(false) {
                    // Lightweight 1-byte range probe to verify remote resource hasn't changed!
                    if let Ok(probe) = runtime.block_on(fetch_range_with_retry(
                        &http,
                        &urls,
                        config.refresh_urls.as_ref(),
                        &refresh_lock,
                        RangeFetchSpec {
                            start: 0,
                            end: 0,
                            expected_total_len: None,
                            expected_etag: None,
                            cancel_token: Some(&source_cancel),
                            retry_base_delay_ms,
                        },
                    )) {
                        let same_len = probe.total_len == saved_total;
                        let same_etag = match (&entry.resource_etag, &probe.etag) {
                            (Some(a), Some(b)) => a == b,
                            _ => true,
                        };
                        if same_len && same_etag {
                            total_len = probe.total_len;
                            resource_etag = probe.etag.or_else(|| entry.resource_etag.clone());
                            reused_bitmap = Some(bm);
                        } else {
                            debug!(
                                "cached audio resource changed for {}; discarding old bitmap",
                                config.cache_key
                            );
                        }
                    }
                }
            }
        }

        // 2. If not reusable, fetch chunk 0 fresh and truncate any stale cache file (no cross-version splicing).
        let (file, bitmap_vec, chunk_count) = if let Some(bm) = reused_bitmap {
            let chunk_count = bm.len();
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&cache_path)
                .map_err(|e| SonoraError::Cache(format!("failed to reopen cache file: {e}")))?;
            (file, bm, chunk_count)
        } else {
            let resp = runtime.block_on(fetch_range_with_retry(
                &http,
                &urls,
                config.refresh_urls.as_ref(),
                &refresh_lock,
                RangeFetchSpec {
                    start: 0,
                    end: CHUNK_SIZE_BYTES as u64 - 1,
                    expected_total_len: None,
                    expected_etag: None,
                    cancel_token: Some(&source_cancel),
                    retry_base_delay_ms,
                },
            ))?;
            if resp.total_len == 0 {
                return Err(SonoraError::Network(
                    "remote audio resource reported zero length".into(),
                ));
            }
            total_len = resp.total_len;
            resource_etag = resp.etag;
            let chunk_count = (total_len as usize).div_ceil(CHUNK_SIZE_BYTES);
            let file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(true)
                .open(&cache_path)
                .map_err(|e| {
                    SonoraError::Cache(format!("failed to open sparse cache file: {e}"))
                })?;
            initial_chunk0 = Some(resp.bytes);
            (file, vec![false; chunk_count], chunk_count)
        };

        let cache_file = Arc::new(Mutex::new(file));
        let bitmap = Arc::new(Mutex::new(bitmap_vec));
        let hot_chunks = Cache::builder().max_capacity(64).build();
        let buffered_bytes = Arc::new(AtomicU64::new(0));
        let seekable = Arc::new(AtomicBool::new(false));
        let dirty_chunks = Arc::new(AtomicUsize::new(0));

        if let Some(chunk0) = initial_chunk0 {
            write_chunk_to_file(&cache_file, 0, &chunk0)
                .map_err(|e| SonoraError::Cache(format!("failed to write initial chunk: {e}")))?;
            // Commit bitmap ONLY AFTER disk write succeeds!
            hot_chunks.insert(0, Arc::new(chunk0));
            if let Ok(mut bm) = bitmap.lock() {
                if let Some(slot) = bm.get_mut(0) {
                    *slot = true;
                }
            }
            dirty_chunks.fetch_add(1, Ordering::Relaxed);
        }

        update_buffered_frontier(&bitmap, total_len, 0, &buffered_bytes);

        let prefetch_cancel = source_cancel.child_token();

        let src = Self {
            cache_key: config.cache_key,
            http,
            runtime,
            urls,
            refresh_urls: config.refresh_urls,
            refresh_lock,
            cache_index: config.cache_index,
            cache_limit_bytes: config.cache_limit_bytes,
            protected_keys: config.protected_keys,
            lease,
            resource_etag,
            total_len,
            pos: 0,
            chunk_count,
            bitmap,
            dirty_chunks,
            cache_file,
            cache_path,
            hot_chunks,
            buffered_bytes,
            seekable,
            last_prefetch_chunk: 1,
            prefetch_cancel,
            source_cancel,
            transport: None,
            retry_base_delay_ms,
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        };
        // Persist initial metadata (or updated last_access_at on reuse).
        src.persist_index_async(false);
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
        compute_cached_bytes(&self.bitmap, self.total_len)
    }

    pub fn bitmap_bytes(&self) -> Vec<u8> {
        let bm = self.bitmap.lock().ok();
        let Some(bm) = bm else { return Vec::new() };
        pack_bitmap(&bm)
    }

    fn build_cache_entry(&self) -> AudioCacheEntry {
        let actual_disk = std::fs::metadata(&self.cache_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let logical = self.cached_bytes();
        AudioCacheEntry {
            cache_key: self.cache_key.clone(),
            file_path: self.cache_path.to_string_lossy().to_string(),
            total_bytes: self.total_len as i64,
            cached_bytes: actual_disk.max(logical) as i64,
            chunk_bitmap: self.bitmap_bytes(),
            last_access_at: now_unix_secs(),
            resource_etag: self.resource_etag.clone(),
        }
    }

    fn current_protected_keys(&self) -> Vec<String> {
        let mut keys = self
            .protected_keys
            .as_ref()
            .and_then(|p| p.lock().ok().map(|g| g.keys().cloned().collect::<Vec<_>>()))
            .unwrap_or_default();
        if !keys.contains(&self.cache_key) {
            keys.push(self.cache_key.clone());
        }
        keys
    }

    fn persist_index_async(&self, maybe_evict: bool) {
        let Some(ref idx) = self.cache_index else {
            return;
        };
        let idx = idx.clone();
        let entry = self.build_cache_entry();
        let limit = self.cache_limit_bytes;
        let protected = if maybe_evict {
            Some(self.current_protected_keys())
        } else {
            None
        };
        self.runtime.spawn(async move {
            let _ = idx.save_entry(entry).await;
            if let Some(prot) = protected {
                let _ = idx.evict_lru(limit, prot).await;
            }
        });
    }

    fn maybe_flush_batched(&self) {
        let count = self.dirty_chunks.fetch_add(1, Ordering::Relaxed) + 1;
        if count >= PERSIST_EVERY_N_CHUNKS {
            self.dirty_chunks.store(0, Ordering::Relaxed);
            self.persist_index_async(true);
        }
    }

    pub(crate) fn bind_transport(
        &mut self,
        thread: std::thread::ThreadId,
        signal: Arc<tokio::sync::Notify>,
    ) {
        self.transport = Some((thread, signal));
    }

    fn wait_chunk<T>(
        &self,
        fetch: impl Future<Output = Result<T, SonoraError>>,
    ) -> Result<T, SonoraError> {
        self.runtime.block_on(async {
            let interrupt = async {
                if let Some((worker, signal)) = &self.transport {
                    if *worker == std::thread::current().id() {
                        return signal.notified().await;
                    }
                }
                std::future::pending::<()>().await
            };
            tokio::select! {
                biased;
                _ = self.source_cancel.cancelled() => Err(SonoraError::Cancelled),
                _ = interrupt => Err(SonoraError::Cancelled),
                res = tokio::time::timeout(Duration::from_secs(6), fetch) =>
                    res.unwrap_or_else(|_| Err(SonoraError::Network("audio range timeout".into()))),
            }
        })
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
            match read_chunk_from_file(&self.cache_file, chunk_idx, self.total_len) {
                Ok(data) => {
                    let arc = Arc::new(data);
                    self.hot_chunks.insert(chunk_idx, arc.clone());
                    return Ok(arc);
                }
                Err(_) => {
                    // File truncated/corrupted on disk -> clear bitmap bit and re-fetch cleanly!
                    if let Ok(mut bm) = self.bitmap.lock() {
                        if let Some(slot) = bm.get_mut(chunk_idx) {
                            *slot = false;
                        }
                    }
                }
            }
        }

        // Coalesce with any already in-flight request (e.g. background prefetch) for the same chunk!
        let join_or_lead = {
            let mut map = self
                .in_flight
                .lock()
                .map_err(|_| std::io::Error::other("in_flight lock poisoned"))?;
            if let Some(rx) = map.get(&chunk_idx) {
                Err(rx.clone())
            } else {
                let (tx, rx) = watch::channel(None);
                map.insert(chunk_idx, rx);
                Ok(tx)
            }
        };

        let tx = match join_or_lead {
            Ok(tx) => tx,
            Err(mut rx) => {
                let res = self.wait_chunk(async move {
                    loop {
                        if let Some(r) = rx.borrow().clone() {
                            return r;
                        }
                        if rx.changed().await.is_err() {
                            return Err(SonoraError::Audio(
                                "in-flight chunk waiter cancelled".into(),
                            ));
                        }
                    }
                });
                return res.map_err(sonora_to_io_error);
            }
        };

        let start = (chunk_idx as u64) * (CHUNK_SIZE_BYTES as u64);
        let end = (start + CHUNK_SIZE_BYTES as u64 - 1).min(self.total_len.saturating_sub(1));
        let fetch_res = self.wait_chunk(fetch_range_with_retry(
            &self.http,
            &self.urls,
            self.refresh_urls.as_ref(),
            &self.refresh_lock,
            RangeFetchSpec {
                start,
                end,
                expected_total_len: Some(self.total_len),
                expected_etag: self.resource_etag.as_deref(),
                cancel_token: Some(&self.source_cancel),
                retry_base_delay_ms: self.retry_base_delay_ms,
            },
        ));

        let final_res: InFlightResult = match fetch_res {
            Ok(resp) => {
                if let Err(e) = write_chunk_to_file(&self.cache_file, chunk_idx, &resp.bytes) {
                    Err(SonoraError::Cache(format!("cache chunk write failed: {e}")))
                } else {
                    let arc = Arc::new(resp.bytes);
                    self.hot_chunks.insert(chunk_idx, arc.clone());
                    // Commit bitmap ONLY AFTER disk write succeeds!
                    if let Ok(mut bm) = self.bitmap.lock() {
                        if let Some(slot) = bm.get_mut(chunk_idx) {
                            *slot = true;
                        }
                    }
                    update_buffered_frontier(
                        &self.bitmap,
                        self.total_len,
                        self.pos,
                        &self.buffered_bytes,
                    );
                    self.maybe_flush_batched();
                    Ok(arc)
                }
            }
            Err(e) => Err(e),
        };

        if let Ok(mut map) = self.in_flight.lock() {
            map.remove(&chunk_idx);
        }
        let _ = tx.send(Some(final_res.clone()));

        final_res.map_err(sonora_to_io_error)
    }

    fn schedule_prefetch(&self, start_chunk: usize) {
        let cancel = self.prefetch_cancel.clone();
        let http = self.http.clone();
        let urls = self.urls.clone();
        let refresh = self.refresh_urls.clone();
        let refresh_lock = self.refresh_lock.clone();
        let bitmap = self.bitmap.clone();
        let cache_file = self.cache_file.clone();
        let hot = self.hot_chunks.clone();
        let total_len = self.total_len;
        let chunk_count = self.chunk_count;
        let buffered = self.buffered_bytes.clone();
        let in_flight = self.in_flight.clone();
        let read_pos = self.pos;
        let cache_index = self.cache_index.clone();
        let cache_key = self.cache_key.clone();
        let cache_path = self.cache_path.clone();
        let resource_etag = self.resource_etag.clone();
        let dirty_chunks = self.dirty_chunks.clone();
        let limit = self.cache_limit_bytes;
        let protected_keys = self.protected_keys.clone();
        let retry_base_delay_ms = self.retry_base_delay_ms;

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
                let tx = {
                    let Ok(mut map) = in_flight.lock() else {
                        break;
                    };
                    if map.contains_key(&idx) {
                        continue;
                    }
                    let (tx, rx) = watch::channel(None);
                    map.insert(idx, rx);
                    tx
                };

                let start = (idx as u64) * (CHUNK_SIZE_BYTES as u64);
                let end = (start + CHUNK_SIZE_BYTES as u64 - 1).min(total_len.saturating_sub(1));
                let fetched = fetch_range_with_retry(
                    &http,
                    &urls,
                    refresh.as_ref(),
                    &refresh_lock,
                    RangeFetchSpec {
                        start,
                        end,
                        expected_total_len: Some(total_len),
                        expected_etag: resource_etag.as_deref(),
                        cancel_token: Some(&cancel),
                        retry_base_delay_ms,
                    },
                )
                .await;

                if cancel.is_cancelled() {
                    if let Ok(mut map) = in_flight.lock() {
                        map.remove(&idx);
                    }
                    let _ = tx.send(Some(Err(SonoraError::Audio("prefetch cancelled".into()))));
                    break;
                }

                match fetched {
                    Ok(resp) => {
                        if write_chunk_to_file(&cache_file, idx, &resp.bytes).is_ok() {
                            let arc = Arc::new(resp.bytes);
                            hot.insert(idx, arc.clone());
                            if let Ok(mut bm) = bitmap.lock() {
                                if let Some(slot) = bm.get_mut(idx) {
                                    *slot = true;
                                }
                            }
                            update_buffered_frontier(&bitmap, total_len, read_pos, &buffered);
                            if let Ok(mut map) = in_flight.lock() {
                                map.remove(&idx);
                            }
                            let _ = tx.send(Some(Ok(arc)));

                            let dirty = dirty_chunks.fetch_add(1, Ordering::Relaxed) + 1;
                            if dirty >= PERSIST_EVERY_N_CHUNKS {
                                dirty_chunks.store(0, Ordering::Relaxed);
                                if let Some(ref store) = cache_index {
                                    let bm_bytes = bitmap
                                        .lock()
                                        .ok()
                                        .map(|b| pack_bitmap(&b))
                                        .unwrap_or_default();
                                    let disk_len = std::fs::metadata(&cache_path)
                                        .map(|m| m.len())
                                        .unwrap_or(0);
                                    let logical = compute_cached_bytes(&bitmap, total_len);
                                    let entry = AudioCacheEntry {
                                        cache_key: cache_key.clone(),
                                        file_path: cache_path.to_string_lossy().to_string(),
                                        total_bytes: total_len as i64,
                                        cached_bytes: disk_len.max(logical) as i64,
                                        chunk_bitmap: bm_bytes,
                                        last_access_at: now_unix_secs(),
                                        resource_etag: resource_etag.clone(),
                                    };
                                    let _ = store.save_entry(entry).await;
                                    let mut prot = protected_keys
                                        .as_ref()
                                        .and_then(|p| {
                                            p.lock()
                                                .ok()
                                                .map(|g| g.keys().cloned().collect::<Vec<_>>())
                                        })
                                        .unwrap_or_default();
                                    if !prot.contains(&cache_key) {
                                        prot.push(cache_key.clone());
                                    }
                                    let _ = store.evict_lru(limit, prot).await;
                                }
                            }
                        } else {
                            if let Ok(mut map) = in_flight.lock() {
                                map.remove(&idx);
                            }
                            let _ = tx.send(Some(Err(SonoraError::Cache(
                                "cache chunk write failed".into(),
                            ))));
                            break;
                        }
                    }
                    Err(e) => {
                        debug!("prefetch chunk {idx} skipped: {e}");
                        if let Ok(mut map) = in_flight.lock() {
                            map.remove(&idx);
                        }
                        let _ = tx.send(Some(Err(e)));
                        break;
                    }
                }
            }
        });
    }
}

impl Drop for ChunkedHttpSource {
    fn drop(&mut self) {
        self.prefetch_cancel.cancel();
        if let Ok(mut f) = self.cache_file.lock() {
            let _ = f.flush();
        }
        let entry = self.build_cache_entry();
        drop(self.lease.take());
        if let Some(ref idx) = self.cache_index {
            let idx = idx.clone();
            let limit = self.cache_limit_bytes;
            let prot_after = self
                .protected_keys
                .as_ref()
                .and_then(|p| p.lock().ok().map(|g| g.keys().cloned().collect::<Vec<_>>()))
                .unwrap_or_default();
            // Never wait for SQLite or a cache directory scan on the playback worker.
            if self.transport.is_some() || tokio::runtime::Handle::try_current().is_ok() {
                self.runtime.spawn(async move {
                    let _ = idx.save_entry(entry).await;
                    let _ = idx.evict_lru(limit, prot_after).await;
                });
            } else {
                self.runtime.block_on(async move {
                    let _ = idx.save_entry(entry).await;
                    let _ = idx.evict_lru(limit, prot_after).await;
                });
            }
        }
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
            return Err(sonora_to_io_error(SonoraError::Decode(
                "truncated audio chunk encountered before EOF".into(),
            )));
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
            self.prefetch_cancel = self.source_cancel.child_token();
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

struct RangeFetchResult {
    bytes: Vec<u8>,
    total_len: u64,
    etag: Option<String>,
}

struct RangeFetchSpec<'a> {
    start: u64,
    end: u64,
    expected_total_len: Option<u64>,
    expected_etag: Option<&'a str>,
    cancel_token: Option<&'a CancellationToken>,
    retry_base_delay_ms: u64,
}

async fn run_cancellable<F, T>(cancel: Option<&CancellationToken>, fut: F) -> Result<T, SonoraError>
where
    F: Future<Output = T>,
{
    if let Some(tok) = cancel {
        if tok.is_cancelled() {
            return Err(SonoraError::Audio("load cancelled".into()));
        }
        tokio::select! {
            biased;
            _ = tok.cancelled() => Err(SonoraError::Audio("load cancelled".into())),
            res = fut => Ok(res),
        }
    } else {
        Ok(fut.await)
    }
}

/// Reads an HTTP response body incrementally with a strict upper bound to prevent unbounded memory growth.
async fn read_body_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
    cancel: Option<&CancellationToken>,
) -> Result<Option<Vec<u8>>, SonoraError> {
    let mut out = Vec::with_capacity(max_bytes.min(CHUNK_SIZE_BYTES));
    loop {
        let next_chunk = run_cancellable(cancel, resp.chunk()).await?;
        match next_chunk {
            Ok(Some(chunk)) => {
                if out.len().saturating_add(chunk.len()) > max_bytes {
                    return Ok(None); // Exceeded strict bound
                }
                out.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(Some(out)),
            Err(e) => {
                return Err(SonoraError::Network(format!(
                    "CDN body read failed ({})",
                    if e.is_timeout() {
                        "timeout"
                    } else {
                        "disconnect"
                    }
                )));
            }
        }
    }
}

/// Re-checks actual remote resource length after HTTP 416 via `Content-Range: bytes */TOTAL` or a `0-0` probe.
async fn recheck_length_after_416(
    http: &reqwest::Client,
    url: &str,
    header_cr: Option<&str>,
    cancel: Option<&CancellationToken>,
) -> Result<Option<u64>, SonoraError> {
    if let Some(total) = parse_content_range_416_total(header_cr) {
        return Ok(Some(total));
    }
    let req = http
        .get(url)
        .header(USER_AGENT, CHROME_UA)
        .header(REFERER, "https://www.bilibili.com/")
        .header(RANGE, "bytes=0-0")
        .send();
    let resp = match run_cancellable(cancel, req).await? {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };
    let code = resp.status().as_u16();
    if code == 206 {
        let cr = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok());
        return Ok(parse_content_range_total(cr));
    }
    if code == 200 {
        return Ok(resp.content_length().filter(|&n| n > 0));
    }
    Ok(None)
}

async fn fetch_range_with_retry(
    http: &reqwest::Client,
    urls: &Arc<Mutex<Vec<String>>>,
    refresh: Option<&UrlRefreshCallback>,
    refresh_lock: &Arc<tokio::sync::Mutex<()>>,
    spec: RangeFetchSpec<'_>,
) -> Result<RangeFetchResult, SonoraError> {
    let mut refreshed_once = false;
    let mut attempt = 0usize;
    loop {
        if spec
            .cancel_token
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(SonoraError::Audio("load cancelled".into()));
        }

        let candidate_urls = urls
            .lock()
            .map_err(|_| SonoraError::Internal("url lock poisoned".into()))?
            .clone();
        let mut saw_auth_expiry = false;
        let mut saw_not_found = false;
        let mut last_err: Option<SonoraError> = None;

        for (mirror_idx, url) in candidate_urls.iter().enumerate() {
            let range_header = format!("bytes={}-{}", spec.start, spec.end);
            let req = http
                .get(url)
                .header(USER_AGENT, CHROME_UA)
                .header(REFERER, "https://www.bilibili.com/")
                .header(RANGE, range_header)
                .send();
            let resp = run_cancellable(spec.cancel_token, req).await?;

            match resp {
                Ok(r) => {
                    let status = r.status();
                    let code = status.as_u16();
                    if matches!(code, 401 | 403 | 410) {
                        saw_auth_expiry = true;
                        last_err = Some(SonoraError::AuthRequired);
                        continue;
                    }
                    if code == 404 {
                        saw_not_found = true;
                        last_err = Some(SonoraError::NotFound(
                            "audio stream unavailable on CDN (HTTP 404)".into(),
                        ));
                        continue;
                    }
                    if code == 416 {
                        let cr_416 = r
                            .headers()
                            .get("content-range")
                            .and_then(|v| v.to_str().ok())
                            .map(String::from);
                        if let Some(actual_total) = recheck_length_after_416(
                            http,
                            url,
                            cr_416.as_deref(),
                            spec.cancel_token,
                        )
                        .await?
                        {
                            if let Some(exp_total) = spec.expected_total_len {
                                if actual_total != exp_total {
                                    return Err(SonoraError::Network(format!(
                                        "remote audio resource length changed on 416 ({exp_total} -> {actual_total})"
                                    )));
                                }
                            }
                            if spec.start >= actual_total {
                                last_err = Some(SonoraError::Network(format!(
                                    "HTTP 416: requested offset {} past remote length {actual_total}",
                                    spec.start
                                )));
                                continue;
                            }
                        }
                        last_err = Some(SonoraError::Network(
                            "CDN returned HTTP 416 Range Not Satisfiable".into(),
                        ));
                        continue;
                    }
                    if code == 429 {
                        last_err = Some(SonoraError::RateLimited {
                            retry_after_ms: spec.retry_base_delay_ms.saturating_mul(2),
                        });
                        continue;
                    }

                    let etag = r
                        .headers()
                        .get(ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());

                    if code == 206 {
                        let cr_header = r
                            .headers()
                            .get("content-range")
                            .and_then(|v| v.to_str().ok());
                        let Some((cr_start, cr_end, total_len)) = parse_content_range(cr_header)
                        else {
                            last_err = Some(SonoraError::Network(
                                "CDN 206 response missing valid Content-Range".into(),
                            ));
                            continue;
                        };
                        let expected_end = spec.end.min(total_len.saturating_sub(1));
                        if cr_start != spec.start || cr_end != expected_end || cr_end >= total_len {
                            last_err = Some(SonoraError::Network(format!(
                                "CDN 206 Content-Range mismatch: requested {}-{expected_end}, got {cr_start}-{cr_end}/{total_len}",
                                spec.start
                            )));
                            continue;
                        }
                        if let Some(exp_total) = spec.expected_total_len {
                            if total_len != exp_total {
                                return Err(SonoraError::Network(format!(
                                    "remote audio resource length changed during streaming ({exp_total} -> {total_len})"
                                )));
                            }
                        }
                        if let (Some(exp_etag), Some(got_etag)) =
                            (spec.expected_etag, etag.as_deref())
                        {
                            if exp_etag != got_etag {
                                return Err(SonoraError::Network(
                                    "remote audio resource ETag changed during streaming".into(),
                                ));
                            }
                        }
                        let expected_len = (cr_end - cr_start + 1) as usize;
                        let bytes =
                            match read_body_bounded(r, expected_len, spec.cancel_token).await {
                                Ok(Some(b)) => b,
                                Ok(None) => {
                                    last_err = Some(SonoraError::Network(format!(
                                    "CDN 206 body exceeded declared range length {expected_len}"
                                )));
                                    continue;
                                }
                                Err(e) => {
                                    if matches!(e, SonoraError::Audio(_)) {
                                        return Err(e);
                                    }
                                    last_err = Some(e);
                                    continue;
                                }
                            };
                        if bytes.len() != expected_len {
                            last_err = Some(SonoraError::Network(format!(
                                "CDN 206 short read: expected {expected_len} bytes, got {}",
                                bytes.len()
                            )));
                            continue;
                        }
                        if mirror_idx > 0 {
                            if let Ok(mut guard) = urls.lock() {
                                if *guard == candidate_urls {
                                    guard.rotate_left(mirror_idx);
                                }
                            }
                        }
                        sonora_shared::record_net_rx_bytes(bytes.len() as u64);
                        return Ok(RangeFetchResult {
                            bytes,
                            total_len,
                            etag,
                        });
                    }

                    if code == 200 {
                        // Bounded 200 OK path: only accept when reading from 0 and full body fits within 1 chunk;
                        // otherwise abort immediately and fail over to the next CDN mirror.
                        let cl_ok = r
                            .content_length()
                            .is_none_or(|cl| cl > 0 && cl <= CHUNK_SIZE_BYTES as u64);
                        if spec.start == 0 && cl_ok {
                            let declared_cl = r.content_length();
                            match read_body_bounded(r, CHUNK_SIZE_BYTES, spec.cancel_token).await {
                                Ok(Some(bytes)) if !bytes.is_empty() => {
                                    let actual_len = bytes.len() as u64;
                                    let cl_matches = declared_cl.is_none_or(|cl| cl == actual_len);
                                    if cl_matches {
                                        if let Some(exp_total) = spec.expected_total_len {
                                            if actual_len != exp_total {
                                                return Err(SonoraError::Network(format!(
                                                    "remote audio resource length changed on 200 ({exp_total} -> {actual_len})"
                                                )));
                                            }
                                        }
                                        if let (Some(exp_etag), Some(got_etag)) =
                                            (spec.expected_etag, etag.as_deref())
                                        {
                                            if exp_etag != got_etag {
                                                return Err(SonoraError::Network(
                                                    "remote audio resource ETag changed on 200"
                                                        .into(),
                                                ));
                                            }
                                        }
                                        if mirror_idx > 0 {
                                            if let Ok(mut guard) = urls.lock() {
                                                if *guard == candidate_urls {
                                                    guard.rotate_left(mirror_idx);
                                                }
                                            }
                                        }
                                        sonora_shared::record_net_rx_bytes(actual_len);
                                        return Ok(RangeFetchResult {
                                            bytes,
                                            total_len: actual_len,
                                            etag,
                                        });
                                    }
                                }
                                Err(e) if matches!(e, SonoraError::Audio(_)) => return Err(e),
                                _ => {}
                            }
                        }
                        last_err = Some(SonoraError::Network(
                            "CDN ignored Range header with unbounded HTTP 200".into(),
                        ));
                        continue;
                    }

                    last_err = Some(SonoraError::Network(format!("CDN returned HTTP {code}")));
                }
                Err(e) => {
                    // Never log raw signed URLs in error strings.
                    last_err = Some(SonoraError::Network(format!(
                        "CDN request failed ({})",
                        if e.is_timeout() { "timeout" } else { "network" }
                    )));
                }
            }
        }

        if (saw_auth_expiry || saw_not_found) && !refreshed_once {
            if let Some(cb) = refresh {
                refreshed_once = true;
                // Coalesce concurrent 401/403/410 refreshes under a single mutex so only one playurl call fires.
                let _guard = run_cancellable(spec.cancel_token, refresh_lock.lock()).await?;
                let changed_by_peer = urls.lock().map(|g| *g != candidate_urls).unwrap_or(false);
                if changed_by_peer {
                    continue;
                }
                warn!("CDN URL expired/unavailable, transparently refreshing playurl");
                match run_cancellable(spec.cancel_token, cb()).await? {
                    Ok(fresh) if !fresh.is_empty() => {
                        if let Ok(mut guard) = urls.lock() {
                            *guard = fresh;
                        }
                        continue;
                    }
                    Ok(_) => {
                        if saw_auth_expiry {
                            return Err(SonoraError::AuthRequired);
                        }
                    }
                    Err(e) => {
                        if matches!(
                            e.playback_error_kind(),
                            sonora_shared::PlaybackErrorKind::AuthExpired
                                | sonora_shared::PlaybackErrorKind::Cancelled
                        ) {
                            return Err(e);
                        }
                        last_err = Some(e);
                    }
                }
            } else if saw_auth_expiry {
                return Err(SonoraError::AuthRequired);
            }
        } else if saw_auth_expiry {
            // Refreshed URLs still rejected with 401/403/410 -> surface AuthRequired immediately.
            return Err(SonoraError::AuthRequired);
        }

        if saw_not_found && refreshed_once {
            return Err(last_err.unwrap_or_else(|| {
                SonoraError::NotFound("audio stream unavailable on CDN (HTTP 404)".into())
            }));
        }

        if attempt < MAX_RANGE_RETRIES {
            attempt += 1;
            let delay_ms = spec
                .retry_base_delay_ms
                .saturating_mul(1u64 << (attempt - 1));
            run_cancellable(
                spec.cancel_token,
                tokio::time::sleep(Duration::from_millis(delay_ms)),
            )
            .await?;
            continue;
        }

        return Err(
            last_err.unwrap_or_else(|| SonoraError::Network("all CDN mirrors failed".into()))
        );
    }
}

/// Parses `Content-Range: bytes */TOTAL` returned on HTTP 416 responses.
pub fn parse_content_range_416_total(header: Option<&str>) -> Option<u64> {
    let val = header?.trim();
    let rest = val.strip_prefix("bytes ")?.trim();
    let (range_part, total_str) = rest.split_once('/')?;
    if range_part.trim() != "*" {
        return None;
    }
    let total = total_str.trim().parse::<u64>().ok()?;
    (total > 0).then_some(total)
}

/// Parses `bytes START-END/TOTAL` strictly into `(start, end, total)`.
pub fn parse_content_range(header: Option<&str>) -> Option<(u64, u64, u64)> {
    let val = header?.trim();
    let rest = val.strip_prefix("bytes ")?.trim();
    let (range_part, total_str) = rest.split_once('/')?;
    if total_str.trim() == "*" {
        return None;
    }
    let total = total_str.trim().parse::<u64>().ok()?;
    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if total == 0 || start > end || end >= total {
        return None;
    }
    Some((start, end, total))
}

pub fn parse_content_range_total(header: Option<&str>) -> Option<u64> {
    parse_content_range(header).map(|(_, _, total)| total)
}

pub fn chunk_len_for_index(idx: usize, total_len: u64) -> u64 {
    let start = (idx as u64).saturating_mul(CHUNK_SIZE_BYTES as u64);
    if start >= total_len {
        return 0;
    }
    (total_len - start).min(CHUNK_SIZE_BYTES as u64)
}

fn compute_cached_bytes(bitmap: &Arc<Mutex<Vec<bool>>>, total_len: u64) -> u64 {
    let Ok(bm) = bitmap.lock() else { return 0 };
    let mut total = 0u64;
    for (idx, &done) in bm.iter().enumerate() {
        if done {
            total += chunk_len_for_index(idx, total_len);
        }
    }
    total
}

pub fn pack_bitmap(bits: &[bool]) -> Vec<u8> {
    let len = bits.len().div_ceil(8);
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
        .map_err(|_| std::io::Error::other("cache file lock poisoned"))?;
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
        .map_err(|_| std::io::Error::other("cache file lock poisoned"))?;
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
pub(crate) mod tests {
    use super::*;
    use std::collections::HashSet;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn overlapping_cache_leases_protect_until_the_last_reader_leaves() {
        let keys = Arc::new(Mutex::new(HashMap::new()));
        let playing = CacheLease::acquire(keys.clone(), "same".into()).unwrap();
        let preparing = CacheLease::acquire(keys.clone(), "same".into()).unwrap();
        drop(preparing);
        assert_eq!(keys.lock().unwrap().get("same"), Some(&1));
        drop(playing);
        assert!(keys.lock().unwrap().is_empty());
    }

    #[test]
    fn parses_content_range_total_correctly() {
        assert_eq!(
            parse_content_range(Some("bytes 0-262143/5242880")),
            Some((0, 262_143, 5_242_880))
        );
        assert_eq!(
            parse_content_range_total(Some("bytes 0-262143/5242880")),
            Some(5_242_880)
        );
        assert_eq!(parse_content_range_total(Some("bytes 0-10/*")), None);
        assert_eq!(parse_content_range(Some("bytes 20-10/100")), None);
        assert_eq!(parse_content_range(Some("bytes 0-100/100")), None);
        assert_eq!(parse_content_range_total(None), None);
    }

    #[test]
    fn bitmap_pack_unpack_roundtrip() {
        let bits = vec![
            true, false, true, true, false, false, false, true, true, false,
        ];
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

    pub(crate) struct MemCacheIndex {
        entries: Mutex<HashMap<String, AudioCacheEntry>>,
        evictions: AtomicUsize,
    }

    impl MemCacheIndex {
        pub(crate) fn new() -> Self {
            Self {
                entries: Mutex::new(HashMap::new()),
                evictions: AtomicUsize::new(0),
            }
        }
    }

    impl AudioCacheIndex for MemCacheIndex {
        fn load_entry(
            &self,
            cache_key: &str,
        ) -> Pin<Box<dyn Future<Output = Result<Option<AudioCacheEntry>, SonoraError>> + Send>>
        {
            let res = self.entries.lock().unwrap().get(cache_key).cloned();
            Box::pin(async move { Ok(res) })
        }
        fn save_entry(
            &self,
            entry: AudioCacheEntry,
        ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
            self.entries
                .lock()
                .unwrap()
                .insert(entry.cache_key.clone(), entry);
            Box::pin(async { Ok(()) })
        }
        fn delete_entry(
            &self,
            cache_key: &str,
        ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
            self.entries.lock().unwrap().remove(cache_key);
            Box::pin(async { Ok(()) })
        }
        fn evict_lru(
            &self,
            max_bytes: u64,
            protected_keys: Vec<String>,
        ) -> Pin<Box<dyn Future<Output = Result<u64, SonoraError>> + Send>> {
            let prot: HashSet<String> = protected_keys.into_iter().collect();
            let mut map = self.entries.lock().unwrap();
            let mut list: Vec<(String, String, u64, i64)> = map
                .values()
                .map(|e| {
                    (
                        e.cache_key.clone(),
                        e.file_path.clone(),
                        e.cached_bytes.max(0) as u64,
                        e.last_access_at,
                    )
                })
                .collect();
            list.sort_by_key(|(_, _, _, ts)| *ts);
            let mut total: u64 = list.iter().map(|(_, _, b, _)| *b).sum();
            let mut evicted = 0u64;
            for (k, path, b, _) in list {
                if total <= max_bytes {
                    break;
                }
                if prot.contains(&k) {
                    continue;
                }
                let _ = std::fs::remove_file(&path);
                map.remove(&k);
                total = total.saturating_sub(b);
                evicted += 1;
            }
            self.evictions.fetch_add(evicted as usize, Ordering::SeqCst);
            Box::pin(async move { Ok(evicted) })
        }
    }

    struct MockRangeServerState {
        payload: Vec<u8>,
        etag: String,
        requests: Vec<(u64, u64)>,
    }

    async fn spawn_range_server(state: Arc<Mutex<MockRangeServerState>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let st = state.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = match sock.read(&mut buf).await {
                        Ok(n) if n > 0 => n,
                        _ => return,
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut start = 0u64;
                    let mut end = 0u64;
                    for line in req.lines() {
                        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                        {
                            if let Some((a, b)) = rest.trim().split_once('-') {
                                start = a.parse().unwrap_or(0);
                                end = b.parse().unwrap_or(0);
                            }
                        }
                    }
                    let (body, total, etag, actual_end) = {
                        let mut g = st.lock().unwrap();
                        let total = g.payload.len() as u64;
                        let actual_end = end.min(total.saturating_sub(1));
                        g.requests.push((start, actual_end));
                        (
                            g.payload[start as usize..=actual_end as usize].to_vec(),
                            total,
                            g.etag.clone(),
                            actual_end,
                        )
                    };
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nETag: {etag}\r\nContent-Range: bytes {start}-{actual_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}/audio.m4s")
    }

    #[test]
    fn p06_persistent_chunk_reuse_resource_change_truncation_and_protected_lru() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let unique = format!("sonora_p06_test_{}_{}", std::process::id(), now_unix_secs());
        let cache_dir = std::env::temp_dir().join(unique);
        let index = Arc::new(MemCacheIndex::new());
        let protected = Arc::new(Mutex::new(HashMap::new()));

        // 5 full chunks + 1234-byte tail chunk = 328,914 bytes
        let payload_v1: Vec<u8> = (0..(CHUNK_SIZE_BYTES * 5 + 1234))
            .map(|i| ((i * 31) % 251) as u8)
            .collect();
        let server_state = Arc::new(Mutex::new(MockRangeServerState {
            payload: payload_v1.clone(),
            etag: "\"v1-etag\"".into(),
            requests: Vec::new(),
        }));
        let url = rt.block_on(spawn_range_server(server_state.clone()));

        // 1. First session: open, read middle chunk (chunk 3) and tail chunk (chunk 5), then drop.
        {
            let mut src = ChunkedHttpSource::open(
                rt.handle().clone(),
                ChunkedHttpSourceConfig {
                    cache_key: "BV1P06_101_30280".into(),
                    cache_dir: cache_dir.clone(),
                    urls: vec![url.clone()],
                    refresh_urls: None,
                    http_client: None,
                    cache_index: Some(index.clone()),
                    cache_limit_bytes: 50 * 1024 * 1024,
                    protected_keys: Some(protected.clone()),
                    cancel_token: None,
                    ignore_existing_cache: false,
                    retry_base_delay_ms: 10,
                },
            )
            .unwrap();

            // Verify key is protected while open.
            assert!(protected.lock().unwrap().contains_key("BV1P06_101_30280"));

            // Seek to middle chunk (chunk 3) and read 1024 bytes.
            let mid_off = (CHUNK_SIZE_BYTES * 3 + 100) as u64;
            src.seek(SeekFrom::Start(mid_off)).unwrap();
            let mut mid_buf = vec![0u8; 1024];
            src.read_exact(&mut mid_buf).unwrap();
            assert_eq!(
                &mid_buf[..],
                &payload_v1[mid_off as usize..mid_off as usize + 1024]
            );

            // Seek to tail chunk (chunk 5) and read exact tail 1234 bytes.
            let tail_off = (CHUNK_SIZE_BYTES * 5) as u64;
            src.seek(SeekFrom::Start(tail_off)).unwrap();
            let mut tail_buf = vec![0u8; 1234];
            src.read_exact(&mut tail_buf).unwrap();
            assert_eq!(&tail_buf[..], &payload_v1[tail_off as usize..]);
        }

        // Wait briefly for any async drop/prefetch tasks to settle, then clear server request log.
        std::thread::sleep(Duration::from_millis(60));
        server_state.lock().unwrap().requests.clear();

        // 2. Simulated restart: reopen same cache key -> ONLY 1-byte validation probe (0..0) hits server;
        //    reading middle chunk 3 & tail chunk 5 comes 100% from disk!
        {
            let mut src2 = ChunkedHttpSource::open(
                rt.handle().clone(),
                ChunkedHttpSourceConfig {
                    cache_key: "BV1P06_101_30280".into(),
                    cache_dir: cache_dir.clone(),
                    urls: vec![url.clone()],
                    refresh_urls: None,
                    http_client: None,
                    cache_index: Some(index.clone()),
                    cache_limit_bytes: 50 * 1024 * 1024,
                    protected_keys: Some(protected.clone()),
                    cancel_token: None,
                    ignore_existing_cache: false,
                    retry_base_delay_ms: 10,
                },
            )
            .unwrap();

            let mid_off = (CHUNK_SIZE_BYTES * 3 + 100) as u64;
            src2.seek(SeekFrom::Start(mid_off)).unwrap();
            let mut mid_buf = vec![0u8; 1024];
            src2.read_exact(&mut mid_buf).unwrap();
            assert_eq!(
                &mid_buf[..],
                &payload_v1[mid_off as usize..mid_off as usize + 1024]
            );

            let tail_off = (CHUNK_SIZE_BYTES * 5) as u64;
            src2.seek(SeekFrom::Start(tail_off)).unwrap();
            let mut tail_buf = vec![0u8; 1234];
            src2.read_exact(&mut tail_buf).unwrap();
            assert_eq!(&tail_buf[..], &payload_v1[tail_off as usize..]);

            // A repeated read within the same source must reuse the hot Arc.
            for idx in [3, 5] {
                let before = src2
                    .hot_chunks
                    .get(&idx)
                    .expect("read should populate memory");
                assert!(Arc::ptr_eq(&before, &src2.ensure_chunk(idx).unwrap()));
            }
            let reqs = server_state.lock().unwrap().requests.clone();
            assert!(
                reqs.iter().any(|&(s, e)| s == 0 && e == 0),
                "expected 1-byte validation probe, got {reqs:?}"
            );
            assert!(
                !reqs
                    .iter()
                    .any(|&(s, _)| s == (CHUNK_SIZE_BYTES * 3) as u64),
                "middle chunk 3 should have been served from disk, not network: {reqs:?}"
            );
            assert!(
                !reqs
                    .iter()
                    .any(|&(s, _)| s == (CHUNK_SIZE_BYTES * 5) as u64),
                "tail chunk 5 should have been served from disk, not network: {reqs:?}"
            );
        }

        // 3. Resource changes on server (new ETag + new content) -> old bitmap MUST be discarded,
        //    zero cross-version splicing!
        let payload_v2: Vec<u8> = (0..(CHUNK_SIZE_BYTES * 5 + 1234))
            .map(|i| ((i * 17 + 7) % 251) as u8)
            .collect();
        {
            let mut g = server_state.lock().unwrap();
            g.payload = payload_v2.clone();
            g.etag = "\"v2-etag\"".into();
            g.requests.clear();
        }
        {
            let mut src3 = ChunkedHttpSource::open(
                rt.handle().clone(),
                ChunkedHttpSourceConfig {
                    cache_key: "BV1P06_101_30280".into(),
                    cache_dir: cache_dir.clone(),
                    urls: vec![url.clone()],
                    refresh_urls: None,
                    http_client: None,
                    cache_index: Some(index.clone()),
                    cache_limit_bytes: 50 * 1024 * 1024,
                    protected_keys: Some(protected.clone()),
                    cancel_token: None,
                    ignore_existing_cache: false,
                    retry_base_delay_ms: 10,
                },
            )
            .unwrap();
            let mid_off = (CHUNK_SIZE_BYTES * 3 + 100) as u64;
            src3.seek(SeekFrom::Start(mid_off)).unwrap();
            let mut mid_buf = vec![0u8; 512];
            src3.read_exact(&mut mid_buf).unwrap();
            assert_eq!(
                &mid_buf[..],
                &payload_v2[mid_off as usize..mid_off as usize + 512],
                "must serve v2 bytes after ETag change (no v1 splice!)"
            );
        }

        // 4. Truncated file recovery: truncate cache file to 100 bytes externally -> must detect and re-fetch!
        let cache_file_path = cache_dir.join("BV1P06_101_30280.m4s");
        std::fs::write(&cache_file_path, vec![0u8; 100]).unwrap();
        {
            let mut src4 = ChunkedHttpSource::open(
                rt.handle().clone(),
                ChunkedHttpSourceConfig {
                    cache_key: "BV1P06_101_30280".into(),
                    cache_dir: cache_dir.clone(),
                    urls: vec![url.clone()],
                    refresh_urls: None,
                    http_client: None,
                    cache_index: Some(index.clone()),
                    cache_limit_bytes: 50 * 1024 * 1024,
                    protected_keys: Some(protected.clone()),
                    cancel_token: None,
                    ignore_existing_cache: false,
                    retry_base_delay_ms: 10,
                },
            )
            .unwrap();
            let mut head_buf = vec![0u8; 256];
            src4.read_exact(&mut head_buf).unwrap();
            assert_eq!(&head_buf[..], &payload_v2[..256]);
        }

        // 5. Tight cache limit evicts older entry while protecting currently playing track!
        let old_path = cache_dir.join("OLD_TRACK.m4s");
        std::fs::write(&old_path, vec![9u8; 1024]).unwrap();
        rt.block_on(index.save_entry(AudioCacheEntry {
            cache_key: "OLD_TRACK".into(),
            file_path: old_path.to_string_lossy().to_string(),
            total_bytes: 1024,
            cached_bytes: 1024,
            chunk_bitmap: vec![1],
            last_access_at: 1,
            resource_etag: None,
        }))
        .unwrap();
        {
            let _active = ChunkedHttpSource::open(
                rt.handle().clone(),
                ChunkedHttpSourceConfig {
                    cache_key: "BV1P06_101_30280".into(),
                    cache_dir: cache_dir.clone(),
                    urls: vec![url],
                    refresh_urls: None,
                    http_client: None,
                    cache_index: Some(index.clone()),
                    cache_limit_bytes: 1024, // tiny budget
                    protected_keys: Some(protected.clone()),
                    cancel_token: None,
                    ignore_existing_cache: false,
                    retry_base_delay_ms: 10,
                },
            )
            .unwrap();
            let prot_list: Vec<String> = protected.lock().unwrap().keys().cloned().collect();
            let evicted = rt.block_on(index.evict_lru(1024, prot_list)).unwrap();
            assert_eq!(evicted, 1);
            assert!(!old_path.exists());
            assert!(
                cache_file_path.exists(),
                "active playing track must be protected from LRU"
            );
        }

        let _ = std::fs::remove_dir_all(cache_dir);
    }

    #[test]
    fn a02_range_validation_cdn_failover_bounded_200_416_recheck_and_short_read() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let unique = format!(
            "sonora_a02_range_test_{}_{}",
            std::process::id(),
            now_unix_secs()
        );
        let cache_dir = std::env::temp_dir().join(unique);
        let payload: Vec<u8> = (0..(CHUNK_SIZE_BYTES * 2 + 512))
            .map(|i| ((i * 29 + 3) % 251) as u8)
            .collect();
        let total = payload.len() as u64;

        let hits = Arc::new(Mutex::new(Vec::<String>::new()));

        // Mirror 1: returns 206 with truncated Content-Range (0-1023 instead of 0-65535)
        let hits1 = hits.clone();
        let m1_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    let h = hits1.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        h.lock().unwrap().push("m1_bad_cr".into());
                        let body = vec![1u8; 1024];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1023/{total}\r\nContent-Length: 1024\r\nConnection: close\r\n\r\n"
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    });
                }
            });
            format!("http://{addr}/m1.m4s")
        });

        // Mirror 2: ignores Range and sends unbounded HTTP 200 (Content-Length > CHUNK_SIZE_BYTES)
        let hits2 = hits.clone();
        let m2_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    let h = hits2.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        h.lock().unwrap().push("m2_unbounded_200".into());
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&vec![2u8; 2048]).await;
                    });
                }
            });
            format!("http://{addr}/m2.m4s")
        });

        // Mirror 3: returns valid 206 header but disconnects after 128 bytes (short read)
        let hits3 = hits.clone();
        let m3_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    let h = hits3.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        h.lock().unwrap().push("m3_short_read".into());
                        let end = CHUNK_SIZE_BYTES as u64 - 1;
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{end}/{total}\r\nContent-Length: {CHUNK_SIZE_BYTES}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&[3u8; 128]).await;
                        let _ = sock.shutdown().await;
                    });
                }
            });
            format!("http://{addr}/m3.m4s")
        });

        // Mirror 4: healthy Range server; can also switch to returning HTTP 416 with shrunk length
        let shrink_416 = Arc::new(AtomicBool::new(false));
        let hits4 = hits.clone();
        let payload4 = payload.clone();
        let shrink4 = shrink_416.clone();
        let m4_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    let h = hits4.clone();
                    let p = payload4.clone();
                    let sh = shrink4.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 2048];
                        let n = match sock.read(&mut buf).await {
                            Ok(n) if n > 0 => n,
                            _ => return,
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let mut start = 0u64;
                        let mut end = 0u64;
                        for line in req.lines() {
                            if let Some(rest) =
                                line.to_ascii_lowercase().strip_prefix("range: bytes=")
                            {
                                if let Some((a, b)) = rest.trim().split_once('-') {
                                    start = a.parse().unwrap_or(0);
                                    end = b.parse().unwrap_or(0);
                                }
                            }
                        }
                        h.lock().unwrap().push(format!("m4_ok_{start}"));
                        if sh.load(Ordering::Acquire) && start >= CHUNK_SIZE_BYTES as u64 {
                            let hdr = format!(
                                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{CHUNK_SIZE_BYTES}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                            return;
                        }
                        let actual_end = end.min(p.len() as u64 - 1);
                        let body = &p[start as usize..=actual_end as usize];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nETag: \"m4-v1\"\r\nContent-Range: bytes {start}-{actual_end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            p.len(),
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    });
                }
            });
            format!("http://{addr}/m4.m4s")
        });

        let mut src = ChunkedHttpSource::open(
            rt.handle().clone(),
            ChunkedHttpSourceConfig {
                cache_key: "A02_FAILOVER".into(),
                cache_dir: cache_dir.clone(),
                urls: vec![m1_url, m2_url, m3_url, m4_url],
                refresh_urls: None,
                http_client: None,
                cache_index: None,
                cache_limit_bytes: 10 * 1024 * 1024,
                protected_keys: None,
                cancel_token: None,
                ignore_existing_cache: true,
                retry_base_delay_ms: 5,
            },
        )
        .unwrap();

        // Confirm strict sequential failover order m1 -> m2 -> m3 -> m4 on chunk 0.
        {
            let log = hits.lock().unwrap();
            assert_eq!(log[0], "m1_bad_cr");
            assert_eq!(log[1], "m2_unbounded_200");
            assert_eq!(log[2], "m3_short_read");
            assert_eq!(log[3], "m4_ok_0");
        }

        // Read chunk 0 + chunk 1 -> healthy m4 was promoted, so chunk 1 works cleanly.
        let mut head = vec![0u8; 256];
        src.read_exact(&mut head).unwrap();
        assert_eq!(&head[..], &payload[..256]);

        // Now trigger HTTP 416 with shrunk length on chunk 2 (never prefetched yet if we jump or wait?);
        // open a fresh source pointing only at m4 with shrink enabled after chunk 0 to verify 416 length re-check!
        drop(src);
        shrink_416.store(false, Ordering::Release);
        let src_416 = ChunkedHttpSource::open(
            rt.handle().clone(),
            ChunkedHttpSourceConfig {
                cache_key: "A02_416_CHECK".into(),
                cache_dir: cache_dir.clone(),
                urls: vec![format!(
                    "http://{}/m4.m4s",
                    hits.lock().unwrap().first().map(|_| "").unwrap_or("")
                )],
                refresh_urls: None,
                http_client: None,
                cache_index: None,
                cache_limit_bytes: 10 * 1024 * 1024,
                protected_keys: None,
                cancel_token: None,
                ignore_existing_cache: true,
                retry_base_delay_ms: 5,
            },
        );
        // Invalid host above fails with Network; let's test bounded 200 OK on a small 4 KiB file!
        assert!(src_416.is_err());

        let small_payload = vec![0xABu8; 4096];
        let small_clone = small_payload.clone();
        let small_200_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        small_clone.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&small_clone).await;
                }
            });
            format!("http://{addr}/small.m4s")
        });
        let mut small_src = ChunkedHttpSource::open(
            rt.handle().clone(),
            ChunkedHttpSourceConfig::simple(
                "A02_SMALL_200".into(),
                cache_dir.clone(),
                vec![small_200_url],
                None,
                None,
            ),
        )
        .unwrap();
        let mut out = Vec::new();
        small_src.read_to_end(&mut out).unwrap();
        assert_eq!(out, small_payload);

        // Verify HTTP 416 length-change detection directly via fetch_range_with_retry.
        let srv_416_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let hdr = "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */65536\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(hdr.as_bytes()).await;
                    });
                }
            });
            format!("http://{addr}/shrunk.m4s")
        });
        let http = reqwest::Client::new();
        let urls_416 = Arc::new(Mutex::new(vec![srv_416_url]));
        let lock_416 = Arc::new(tokio::sync::Mutex::new(()));
        let err_416 = rt
            .block_on(fetch_range_with_retry(
                &http,
                &urls_416,
                None,
                &lock_416,
                RangeFetchSpec {
                    start: 65536,
                    end: 131071,
                    expected_total_len: Some(200_000),
                    expected_etag: None,
                    cancel_token: None,
                    retry_base_delay_ms: 5,
                },
            ))
            .err()
            .expect("expected 416 length change error");
        assert!(
            err_416.to_string().contains("length changed on 416"),
            "unexpected 416 error: {err_416}"
        );

        let _ = std::fs::remove_dir_all(cache_dir);
    }

    #[test]
    fn a02_coalesced_403_refresh_resource_identity_and_auth_expiry() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let payload: Vec<u8> = (0..(CHUNK_SIZE_BYTES * 2))
            .map(|i| ((i * 13) % 251) as u8)
            .collect();

        // Expired CDN always returns 403
        let expired_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let _ = sock
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    });
                }
            });
            format!("http://{addr}/expired.m4s")
        });

        // Fresh CDN serving v1 ETag
        let server_state = Arc::new(Mutex::new(MockRangeServerState {
            payload: payload.clone(),
            etag: "\"same-etag\"".into(),
            requests: Vec::new(),
        }));
        let fresh_url = rt.block_on(spawn_range_server(server_state.clone()));

        // 1. Two concurrent chunk fetches hit 403 -> coalesced into strictly ONE refresh callback!
        let refresh_count = Arc::new(AtomicUsize::new(0));
        let rc = refresh_count.clone();
        let fu = fresh_url.clone();
        let refresh_cb: UrlRefreshCallback = Arc::new(move || {
            let rc = rc.clone();
            let fu = fu.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                rc.fetch_add(1, Ordering::SeqCst);
                Ok(vec![fu])
            })
        });

        let http = reqwest::Client::new();
        let shared_urls = Arc::new(Mutex::new(vec![expired_url.clone()]));
        let refresh_lock = Arc::new(tokio::sync::Mutex::new(()));

        let (r1, r2) = rt.block_on(async {
            let f1 = fetch_range_with_retry(
                &http,
                &shared_urls,
                Some(&refresh_cb),
                &refresh_lock,
                RangeFetchSpec {
                    start: 0,
                    end: CHUNK_SIZE_BYTES as u64 - 1,
                    expected_total_len: Some(payload.len() as u64),
                    expected_etag: Some("\"same-etag\""),
                    cancel_token: None,
                    retry_base_delay_ms: 5,
                },
            );
            let f2 = fetch_range_with_retry(
                &http,
                &shared_urls,
                Some(&refresh_cb),
                &refresh_lock,
                RangeFetchSpec {
                    start: CHUNK_SIZE_BYTES as u64,
                    end: (CHUNK_SIZE_BYTES * 2 - 1) as u64,
                    expected_total_len: Some(payload.len() as u64),
                    expected_etag: Some("\"same-etag\""),
                    cancel_token: None,
                    retry_base_delay_ms: 5,
                },
            );
            tokio::join!(f1, f2)
        });
        assert!(r1.is_ok(), "r1 failed: {:?}", r1.err());
        assert!(r2.is_ok(), "r2 failed: {:?}", r2.err());
        assert_eq!(
            refresh_count.load(Ordering::SeqCst),
            1,
            "concurrent 403 refreshes MUST coalesce into a single playurl call"
        );

        // 2. Resource ETag changes after 403 refresh -> MUST reject to prohibit cross-version splicing!
        server_state.lock().unwrap().etag = "\"different-etag\"".into();
        let urls_mismatch = Arc::new(Mutex::new(vec![expired_url.clone()]));
        let lock_mismatch = Arc::new(tokio::sync::Mutex::new(()));
        let err_mismatch = rt
            .block_on(fetch_range_with_retry(
                &http,
                &urls_mismatch,
                Some(&refresh_cb),
                &lock_mismatch,
                RangeFetchSpec {
                    start: CHUNK_SIZE_BYTES as u64,
                    end: (CHUNK_SIZE_BYTES * 2 - 1) as u64,
                    expected_total_len: Some(payload.len() as u64),
                    expected_etag: Some("\"same-etag\""),
                    cancel_token: None,
                    retry_base_delay_ms: 5,
                },
            ))
            .err()
            .expect("expected ETag mismatch rejection");
        assert!(
            err_mismatch.to_string().contains("ETag changed"),
            "unexpected error: {err_mismatch}"
        );

        // 3. Refreshed URLs still return 403 -> surfaces AuthRequired (PlaybackErrorKind::AuthExpired)!
        let eu = expired_url.clone();
        let still_expired_cb: UrlRefreshCallback = Arc::new(move || {
            let eu = eu.clone();
            Box::pin(async move { Ok(vec![eu]) })
        });
        let urls_auth = Arc::new(Mutex::new(vec![expired_url]));
        let lock_auth = Arc::new(tokio::sync::Mutex::new(()));
        let err_auth = rt
            .block_on(fetch_range_with_retry(
                &http,
                &urls_auth,
                Some(&still_expired_cb),
                &lock_auth,
                RangeFetchSpec {
                    start: 0,
                    end: 1023,
                    expected_total_len: None,
                    expected_etag: None,
                    cancel_token: None,
                    retry_base_delay_ms: 5,
                },
            ))
            .err()
            .expect("expected AuthRequired");
        assert_eq!(
            err_auth.playback_error_kind(),
            sonora_shared::PlaybackErrorKind::AuthExpired
        );
    }
}
