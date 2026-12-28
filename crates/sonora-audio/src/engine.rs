use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sonora_shared::{
    normalize_clip_segments, AppSettings, AudioDeviceInfo, AudioDeviceStatus, AudioQualityInfo,
    AudioQualityPref, EqSettings, LoudnessMode, PersistedPlaybackSession, PlayMode, PlayableTrack,
    PlaybackErrorKind, PlaybackSnapshot, PlaybackState, QueueSnapshot, ResolvedAudioStream,
    SonoraError, TrackClipSegment, TrackLoudnessInfo, TrackPart,
};
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::decoder::{DecodeStatus, DecoderBackend, SymphoniaDecoder};
use crate::dsp::{CrossfadeMixer, LoudnessConfig, MasterOutputDsp, TrackDsp};
use crate::fft::{SpectrumAnalyzer, FFT_BAND_COUNT};
use crate::loudness::DEFAULT_TRUE_PEAK_CEILING_DBTP;
use crate::output::{AudioOutputFactory, CpalOutputFactory, OpenedAudioOutput, TaggedStereoFrame};
use crate::queue::PlaybackQueue;
use crate::source::{
    AudioCacheIndex, ChunkedHttpSource, ChunkedHttpSourceConfig, UrlRefreshCallback,
};

type ResolveFuture<T> = Pin<Box<dyn Future<Output = Result<T, SonoraError>> + Send>>;
/// Decouples `sonora-audio` from `sonora-bili` so the audio engine remains independently testable.
pub trait StreamResolver: Send + Sync + 'static {
    fn listen(&self, _track: PlayableTrack, _timestamp: i64, _us: i64) {}
    fn local_file(
        &self,
        _id: String,
        _cid: i64,
    ) -> Pin<Box<dyn Future<Output = Option<std::fs::File>> + Send>> {
        Box::pin(async { None })
    }
    /// Resolve a parent once, after the worker has committed the new target.
    fn resolve_parts(&self, _bvid: String) -> ResolveFuture<Vec<TrackPart>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn resolve(
        &self,
        bvid: String,
        cid: i64,
        pref: AudioQualityPref,
    ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>;

    fn load_clip(&self, _bvid: String, _cid: i64) -> ResolveFuture<Option<Vec<TrackClipSegment>>> {
        Box::pin(async { Ok(None) })
    }

    /// Loads cached BS.1770 / EBU R128 loudness `(integrated_lufs, true_peak_linear)` for Track or Album mode (A04).
    fn load_loudness(
        &self,
        _track_key: String,
        _album_key: String,
        _mode: LoudnessMode,
    ) -> ResolveFuture<Option<(Option<f32>, f32)>> {
        Box::pin(async { Ok(None) })
    }

    /// Persists measured BS.1770 / EBU R128 loudness & block histogram into SQLite cache (A04).
    fn save_loudness(
        &self,
        _info: TrackLoudnessInfo,
    ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClipBypassTarget {
    bvid: String,
    cid: i64,
}

fn is_clip_bypassed_for(target: Option<&ClipBypassTarget>, track: &PlayableTrack) -> bool {
    let Some(t) = target else {
        return false;
    };
    if t.bvid != track.bvid {
        return false;
    }
    t.cid == 0 || track.cid == 0 || t.cid == track.cid
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipAction {
    Continue,
    JumpTo(u64),
    EndTrack,
}

fn evaluate_clip_position(pos_ms: u64, segments: &[TrackClipSegment]) -> ClipAction {
    if segments.is_empty() {
        return ClipAction::Continue;
    }
    for seg in segments {
        if pos_ms >= seg.start_ms && pos_ms < seg.end_ms {
            return ClipAction::Continue;
        }
        if pos_ms < seg.start_ms {
            return ClipAction::JumpTo(seg.start_ms);
        }
    }
    ClipAction::EndTrack
}

#[derive(Debug, Clone)]
pub enum AudioCommand {
    LoadAndPlay {
        track: PlayableTrack,
        start_ms: u64,
        quality_pref: AudioQualityPref,
    },
    PlayQueue {
        tracks: Vec<PlayableTrack>,
        start_index: usize,
        quality_pref: AudioQualityPref,
    },
    JumpQueue(usize),
    ReorderQueue {
        from_index: usize,
        to_index: usize,
    },
    RemoveQueueItem(usize),
    InsertNext(PlayableTrack),
    ClearQueue,
    RestoreSession(PersistedPlaybackSession),
    Next,
    Prev,
    TogglePause,
    Pause,
    Resume,
    Seek(u64),
    PracticeLoop {
        bvid: String,
        cid: i64,
        bounds: Option<(u64, u64)>,
    },
    SleepTimer(Option<Duration>),
    SetVolume(f32),
    SetMute(bool),
    SetMode(PlayMode),
    SetQualityPref(AudioQualityPref),
    SetEq(EqSettings),
    SetLoudnessNorm(bool),
    SetLoudnessConfig {
        enabled: bool,
        target_lufs: f32,
        mode: LoudnessMode,
    },
    SetOutputDevice(Option<String>),
    SetCrossfadeSecs(f32),
    SetSpectrumSubscribed(bool),
    SetActiveClip {
        bvid: String,
        cid: i64,
        segments: Vec<TrackClipSegment>,
        reload_effective: bool,
    },
    SetClipBypass {
        bypass: bool,
        target_bvid: Option<String>,
        target_cid: Option<i64>,
    },
    Retry,
    SetSkipOnError(bool),
    Stop,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    SnapshotChanged(PlaybackSnapshot),
    QueueChanged(QueueSnapshot),
    DeviceStatusChanged(AudioDeviceStatus),
    TrackStarted(PlayableTrack),
    QualityFallback {
        track_key: String,
        codec_label: String,
    },
    Error(String),
}

struct PreparedTrack {
    requested_cid: i64,
    parts: Vec<TrackPart>,
    track: PlayableTrack,
    decoder: Box<dyn DecoderBackend>,
    quality: AudioQualityInfo,
    quality_pref: AudioQualityPref,
    stream_duration_ms: u64,
    buffered_bytes: Arc<AtomicU64>,
    total_bytes: u64,
    cached_loudness: Option<(Option<f32>, f32)>,
    cancel_token: CancellationToken,
}

impl PreparedTrack {
    fn matches_selection(&self, target: &PlayableTrack, pref: AudioQualityPref) -> bool {
        self.track.bvid == target.bvid
            && self.requested_cid == target.cid
            && self.quality_pref == pref
    }
}

impl Drop for PreparedTrack {
    fn drop(&mut self) {
        self.cancel_token.cancel();
    }
}

struct ActiveCrossfade {
    next: PreparedTrack,
    next_dsp: TrackDsp,
    next_start_ms: u64,
    mixer: CrossfadeMixer,
    outgoing_eof: bool,
    incoming_eof: bool,
    next_raw_buf: Vec<f32>,
    next_proc_buf: Vec<f32>,
}

struct PendingLoad {
    expand_parent: bool,
    started: Instant,
    seq: u64,
    track: PlayableTrack,
    start_ms: u64,
    pause_after_load: bool,
    is_recovery: bool,
    cancel: CancellationToken,
    rx: mpsc::UnboundedReceiver<(u64, Result<PreparedTrack, SonoraError>)>,
}

/// Ordered quality downgrade sequence for weak-network / unavailable-quality recovery (A02).
fn quality_downgrade_chain(pref: AudioQualityPref) -> Vec<AudioQualityPref> {
    match pref {
        AudioQualityPref::AutoMax => vec![
            AudioQualityPref::AutoMax,
            AudioQualityPref::HighAac,
            AudioQualityPref::DataSaver,
        ],
        AudioQualityPref::LosslessOnlyFallbackHQ => vec![
            AudioQualityPref::LosslessOnlyFallbackHQ,
            AudioQualityPref::HighAac,
            AudioQualityPref::DataSaver,
        ],
        AudioQualityPref::HighAac => vec![AudioQualityPref::HighAac, AudioQualityPref::DataSaver],
        AudioQualityPref::DataSaver => vec![AudioQualityPref::DataSaver],
    }
}

fn downgrade_one_tier(pref: AudioQualityPref) -> AudioQualityPref {
    match pref {
        AudioQualityPref::AutoMax | AudioQualityPref::LosslessOnlyFallbackHQ => {
            AudioQualityPref::HighAac
        }
        AudioQualityPref::HighAac | AudioQualityPref::DataSaver => AudioQualityPref::DataSaver,
    }
}

struct PrewarmJob {
    key: String,
    quality_pref: AudioQualityPref,
    cancel: CancellationToken,
    rx: mpsc::UnboundedReceiver<Result<PreparedTrack, SonoraError>>,
}

fn resolve_track_duration_ms(p: &PreparedTrack) -> u64 {
    p.decoder
        .duration_ms()
        .filter(|&d| d > 0)
        .or_else(|| (p.stream_duration_ms > 0).then_some(p.stream_duration_ms))
        .unwrap_or_else(|| (p.track.duration_sec.max(0) as u64) * 1000)
}

fn seek_target(track: &PlayableTrack, ms: u64, duration: u64, bypass: bool) -> u64 {
    // The interval is half-open. Seeking exactly to EOF is rejected by some demuxers.
    let ms = if duration == 0 {
        ms
    } else {
        ms.min(duration - 1)
    };
    if bypass || track.clip_segments.is_empty() {
        return ms;
    }
    match evaluate_clip_position(ms, &track.clip_segments) {
        ClipAction::Continue => ms,
        ClipAction::JumpTo(start) => start,
        ClipAction::EndTrack => track.clip_segments.last().unwrap().end_ms.saturating_sub(1),
    }
}

fn first_clip_start_ms(track: &PlayableTrack, dur_ms: u64, bypass: bool) -> u64 {
    if bypass || track.clip_segments.is_empty() {
        return 0;
    }
    if dur_ms > 500 {
        track.clip_segments[0]
            .start_ms
            .min(dur_ms.saturating_sub(500))
    } else {
        track.clip_segments[0].start_ms
    }
}

struct CommandEnvelope {
    command: AudioCommand,
    request_id: Option<u64>,
    expected: Option<(String, i64)>,
}

#[derive(Clone)]
pub struct AudioEngine {
    ui_visible: Arc<AtomicBool>,
    protected_cache_keys: Arc<Mutex<HashMap<String, usize>>>,
    transport: Arc<tokio::sync::Notify>,
    cmd_tx: mpsc::UnboundedSender<CommandEnvelope>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    queue: Arc<RwLock<QueueSnapshot>>,
    queue_order_meta: Arc<RwLock<(Vec<usize>, Option<usize>)>>,
    device_status: Arc<RwLock<AudioDeviceStatus>>,
    output_factory: Arc<dyn AudioOutputFactory>,
    events_tx: broadcast::Sender<EngineEvent>,
    position_ms: Arc<AtomicU64>,
    buffered_ms: Arc<AtomicU64>,
    duration_ms: Arc<AtomicU64>,
    underrun_count: Arc<AtomicU64>,
    underrun_ms: Arc<AtomicU64>,
    state_code: Arc<AtomicU8>,
    spectrum_subscribed: Arc<AtomicBool>,
    spectrum: Arc<Mutex<[f32; FFT_BAND_COUNT]>>,
}

impl AudioEngine {
    /// Creates an `AudioEngine` backed by a real 3-thread pipeline when a `StreamResolver` is provided.
    pub fn new(
        audio_cache_dir: PathBuf,
        resolver: Arc<dyn StreamResolver>,
        initial_settings: AppSettings,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self::new_with_backends(
            audio_cache_dir,
            None,
            Arc::new(CpalOutputFactory),
            resolver,
            initial_settings,
            runtime,
        )
    }

    /// Creates an `AudioEngine` wired with a host-injected persistent `AudioCacheIndex`.
    pub fn new_with_cache(
        audio_cache_dir: PathBuf,
        cache_index: Option<Arc<dyn AudioCacheIndex>>,
        resolver: Arc<dyn StreamResolver>,
        initial_settings: AppSettings,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self::new_with_backends(
            audio_cache_dir,
            cache_index,
            Arc::new(CpalOutputFactory),
            resolver,
            initial_settings,
            runtime,
        )
    }

    /// Creates an `AudioEngine` with injectable cache index & audio output factory (for A03/A04/A05 tests).
    pub fn new_with_backends(
        audio_cache_dir: PathBuf,
        cache_index: Option<Arc<dyn AudioCacheIndex>>,
        output_factory: Arc<dyn AudioOutputFactory>,
        resolver: Arc<dyn StreamResolver>,
        initial_settings: AppSettings,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (events_tx, _) = broadcast::channel(128);
        let init_snap = PlaybackSnapshot {
            state: PlaybackState::Idle,
            volume: initial_settings.volume,
            muted: false,
            ..Default::default()
        };
        let init_dev_status = AudioDeviceStatus {
            selected_device: initial_settings.output_device_name.clone(),
            active_device_name: None,
            sample_rate: None,
            channels: None,
            available: false,
            error_message: None,
        };

        let snapshot = Arc::new(RwLock::new(init_snap));
        let queue = Arc::new(RwLock::new(QueueSnapshot::default()));
        let queue_order_meta = Arc::new(RwLock::new((Vec::new(), None)));
        let device_status = Arc::new(RwLock::new(init_dev_status));
        let position_ms = Arc::new(AtomicU64::new(0));
        let buffered_ms = Arc::new(AtomicU64::new(0));
        let duration_ms = Arc::new(AtomicU64::new(0));
        let underrun_ms = Arc::new(AtomicU64::new(0));
        let underrun_count = Arc::new(AtomicU64::new(0));
        let state_code = Arc::new(AtomicU8::new(PlaybackState::Idle.to_u8()));
        let spectrum_subscribed = Arc::new(AtomicBool::new(false));
        let ui_visible = Arc::new(AtomicBool::new(true));
        let spectrum = Arc::new(Mutex::new([0.0f32; FFT_BAND_COUNT]));

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(8)
            .build()
            .unwrap_or_default();

        let transport = Arc::new(tokio::sync::Notify::new());
        let engine = Self {
            ui_visible: ui_visible.clone(),
            protected_cache_keys: Arc::new(Mutex::new(HashMap::new())),
            transport: transport.clone(),
            cmd_tx,
            snapshot: snapshot.clone(),
            queue: queue.clone(),
            queue_order_meta: queue_order_meta.clone(),
            device_status: device_status.clone(),
            output_factory: output_factory.clone(),
            events_tx: events_tx.clone(),
            position_ms: position_ms.clone(),
            buffered_ms: buffered_ms.clone(),
            duration_ms: duration_ms.clone(),
            underrun_count: underrun_count.clone(),
            underrun_ms: underrun_ms.clone(),
            state_code: state_code.clone(),
            spectrum_subscribed: spectrum_subscribed.clone(),
            spectrum: spectrum.clone(),
        };

        let shared = WorkerShared {
            ui_visible,
            transport,
            audio_cache_dir,
            cache_index,
            cache_limit_bytes: Arc::new(AtomicU64::new(initial_settings.audio_cache_limit_bytes)),
            protected_cache_keys: engine.protected_cache_keys.clone(),
            output_factory,
            resolver,
            http_client,
            runtime,
            snapshot,
            queue,
            queue_order_meta,
            device_status,
            events_tx,
            position_ms,
            buffered_ms,
            duration_ms,
            underrun_count,
            underrun_ms,
            state_code,
            spectrum_subscribed,
            spectrum,
        };

        thread::Builder::new()
            .name("sonora-decode-dsp".into())
            .spawn(move || decode_worker_loop(cmd_rx, shared, initial_settings))
            .expect("failed to spawn sonora decode worker thread");

        engine
    }

    /// Lightweight idle constructor useful in standalone tests.
    pub fn idle_for_test() -> Self {
        let (cmd_tx, _) = mpsc::unbounded_channel();
        let (events_tx, _) = broadcast::channel(16);
        Self {
            ui_visible: Arc::new(AtomicBool::new(true)),
            protected_cache_keys: Arc::new(Mutex::new(HashMap::new())),
            transport: Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            snapshot: Arc::new(RwLock::new(PlaybackSnapshot::default())),
            queue: Arc::new(RwLock::new(QueueSnapshot::default())),
            queue_order_meta: Arc::new(RwLock::new((Vec::new(), None))),
            device_status: Arc::new(RwLock::new(AudioDeviceStatus::default())),
            output_factory: Arc::new(CpalOutputFactory),
            events_tx,
            position_ms: Arc::new(AtomicU64::new(0)),
            buffered_ms: Arc::new(AtomicU64::new(0)),
            duration_ms: Arc::new(AtomicU64::new(0)),
            underrun_count: Arc::new(AtomicU64::new(0)),
            underrun_ms: Arc::new(AtomicU64::new(0)),
            state_code: Arc::new(AtomicU8::new(PlaybackState::Idle.to_u8())),
            spectrum_subscribed: Arc::new(AtomicBool::new(false)),
            spectrum: Arc::new(Mutex::new([0.0; FFT_BAND_COUNT])),
        }
    }

    pub fn protected_cache_keys(&self) -> Result<Vec<String>, SonoraError> {
        self.protected_cache_keys
            .lock()
            .map(|keys| keys.keys().cloned().collect())
            .map_err(|_| SonoraError::Cache("无法确认正在使用的音频缓存".into()))
    }

    pub fn list_output_devices(&self) -> Result<Vec<AudioDeviceInfo>, SonoraError> {
        self.output_factory.list_devices()
    }

    pub async fn device_status(&self) -> AudioDeviceStatus {
        self.device_status.read().await.clone()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<EngineEvent> {
        self.events_tx.subscribe()
    }

    pub async fn snapshot(&self) -> PlaybackSnapshot {
        let guard = self.snapshot.read().await;
        let mut snap = guard.clone();
        snap.position_ms = self.position_ms.load(Ordering::Relaxed);
        snap.buffered_ms = self.buffered_ms.load(Ordering::Relaxed);
        snap.duration_ms = self.duration_ms.load(Ordering::Relaxed);
        snap
    }

    pub async fn queue_snapshot(&self) -> QueueSnapshot {
        self.queue.read().await.clone()
    }

    /// Captures the full persisted playback session (queue items, exact shuffle order, cursor,
    /// mode, live playback/clip position, and duration) for restart recovery (L06).
    pub async fn persisted_session_snapshot(&self) -> PersistedPlaybackSession {
        let queue = self.queue.read().await;
        let q = queue.clone();
        let (play_order, cursor) = self.queue_order_meta.read().await.clone();
        let pos_ms = self.position_ms.load(Ordering::Relaxed);
        let dur_ms = self.duration_ms.load(Ordering::Relaxed);
        let updated_at = unix_now_secs();
        PersistedPlaybackSession {
            items: q.items,
            play_order,
            cursor,
            current_index: q.current_index,
            mode: q.mode,
            position_ms: pos_ms,
            duration_ms: dur_ms,
            updated_at,
        }
    }

    /// Lock-free 20Hz tick read `(position_ms, buffered_ms, state_u8)`.
    #[inline]
    pub fn live_tick(&self) -> (u64, u64, u8) {
        (
            self.position_ms.load(Ordering::Relaxed),
            self.buffered_ms.load(Ordering::Relaxed),
            self.state_code.load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn underrun_ms(&self) -> u64 {
        self.underrun_ms.load(Ordering::Relaxed)
    }

    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Relaxed)
    }

    /// Reads the latest 32-band smoothed FFT frame when subscribed.
    #[inline]
    pub fn latest_spectrum(&self) -> [f32; FFT_BAND_COUNT] {
        self.spectrum
            .lock()
            .map(|g| *g)
            .unwrap_or([0.0; FFT_BAND_COUNT])
    }

    pub fn set_ui_visible(&self, visible: bool) {
        self.ui_visible.store(visible, Ordering::Release);
    }

    pub fn is_ui_visible(&self) -> bool {
        self.ui_visible.load(Ordering::Acquire)
    }

    pub fn set_spectrum_subscribed(&self, subscribed: bool) {
        self.spectrum_subscribed
            .store(subscribed, Ordering::Relaxed);
        if !subscribed {
            if let Ok(mut g) = self.spectrum.lock() {
                g.fill(0.0);
            }
        }
    }

    pub fn is_spectrum_subscribed(&self) -> bool {
        self.is_ui_visible() && self.spectrum_subscribed.load(Ordering::Relaxed)
    }

    pub async fn send_command(&self, cmd: AudioCommand) -> Result<(), SonoraError> {
        self.submit(cmd, None, None)
    }

    pub fn submit(
        &self,
        cmd: AudioCommand,
        request_id: Option<u64>,
        expected: Option<(String, i64)>,
    ) -> Result<(), SonoraError> {
        if let AudioCommand::PlayQueue {
            tracks,
            start_index,
            ..
        } = &cmd
        {
            if *start_index >= tracks.len() {
                return Err(SonoraError::InvalidInput(
                    "播放列表已变化，请重新选择曲目".into(),
                ));
            }
        }
        if let AudioCommand::SetSpectrumSubscribed(sub) = cmd {
            self.set_spectrum_subscribed(sub);
            return Ok(());
        }
        let wake_read = matches!(
            cmd,
            AudioCommand::LoadAndPlay { .. }
                | AudioCommand::PlayQueue { .. }
                | AudioCommand::Next
                | AudioCommand::Prev
                | AudioCommand::JumpQueue(_)
                | AudioCommand::ClearQueue
                | AudioCommand::Stop
                | AudioCommand::Retry
                | AudioCommand::Seek(_)
                | AudioCommand::Pause
                | AudioCommand::TogglePause
        );
        self.cmd_tx
            .send(CommandEnvelope {
                command: cmd,
                request_id,
                expected,
            })
            .map_err(|_| SonoraError::Audio("audio worker thread stopped".into()))?;
        if wake_read {
            self.transport.notify_waiters();
        }
        Ok(())
    }
}

struct WorkerShared {
    ui_visible: Arc<AtomicBool>,
    transport: Arc<tokio::sync::Notify>,
    audio_cache_dir: PathBuf,
    cache_index: Option<Arc<dyn AudioCacheIndex>>,
    cache_limit_bytes: Arc<AtomicU64>,
    protected_cache_keys: Arc<Mutex<HashMap<String, usize>>>,
    output_factory: Arc<dyn AudioOutputFactory>,
    resolver: Arc<dyn StreamResolver>,
    http_client: reqwest::Client,
    runtime: tokio::runtime::Handle,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    queue: Arc<RwLock<QueueSnapshot>>,
    queue_order_meta: Arc<RwLock<(Vec<usize>, Option<usize>)>>,
    device_status: Arc<RwLock<AudioDeviceStatus>>,
    events_tx: broadcast::Sender<EngineEvent>,
    position_ms: Arc<AtomicU64>,
    buffered_ms: Arc<AtomicU64>,
    duration_ms: Arc<AtomicU64>,
    underrun_count: Arc<AtomicU64>,
    underrun_ms: Arc<AtomicU64>,
    state_code: Arc<AtomicU8>,
    spectrum_subscribed: Arc<AtomicBool>,
    spectrum: Arc<Mutex<[f32; FFT_BAND_COUNT]>>,
}

impl WorkerShared {
    fn prepare_context(&self, loudness_mode: LoudnessMode) -> PrepareContext {
        PrepareContext {
            worker_id: thread::current().id(),
            transport: self.transport.clone(),
            cache_dir: self.audio_cache_dir.clone(),
            cache_index: self.cache_index.clone(),
            cache_limit_bytes: self.cache_limit_bytes.load(Ordering::Relaxed),
            protected_keys: self.protected_cache_keys.clone(),
            resolver: self.resolver.clone(),
            http_client: self.http_client.clone(),
            rt: self.runtime.clone(),
            loudness_mode,
        }
    }

    fn publish_state(&self, snap: PlaybackSnapshot) {
        // The decode worker is a dedicated OS thread. Never defer an older
        // write behind a newer snapshot when an IPC reader is active.
        let mut current = self.snapshot.blocking_write();
        self.position_ms.store(snap.position_ms, Ordering::Relaxed);
        self.buffered_ms.store(snap.buffered_ms, Ordering::Relaxed);
        self.duration_ms.store(snap.duration_ms, Ordering::Relaxed);
        self.state_code.store(snap.state.to_u8(), Ordering::Relaxed);
        *current = snap.clone();
        drop(current);
        let _ = self.events_tx.send(EngineEvent::SnapshotChanged(snap));
    }

    fn publish_queue_state(&self, queue: &PlaybackQueue) {
        let q = queue.snapshot();
        let meta = (queue.order().to_vec(), queue.cursor());
        {
            let mut current = self.queue.blocking_write();
            *self.queue_order_meta.blocking_write() = meta;
            *current = q.clone();
        }
        let _ = self.events_tx.send(EngineEvent::QueueChanged(q));
    }

    fn publish_device_status(&self, status: AudioDeviceStatus) {
        if let Ok(mut g) = self.device_status.try_write() {
            if *g == status {
                return;
            }
            *g = status.clone();
        } else {
            let target = self.device_status.clone();
            let st = status.clone();
            self.runtime.spawn(async move {
                *target.write().await = st;
            });
        }
        let _ = self
            .events_tx
            .send(EngineEvent::DeviceStatusChanged(status));
    }
}

/// Unified preparation context shared identically by normal playback loading AND 15s gapless prewarming (A01).
#[derive(Clone)]
struct PrepareContext {
    worker_id: thread::ThreadId,
    transport: Arc<tokio::sync::Notify>,
    cache_dir: PathBuf,
    cache_index: Option<Arc<dyn AudioCacheIndex>>,
    cache_limit_bytes: u64,
    protected_keys: Arc<Mutex<HashMap<String, usize>>>,
    resolver: Arc<dyn StreamResolver>,
    http_client: reqwest::Client,
    rt: tokio::runtime::Handle,
    loudness_mode: LoudnessMode,
}

mod practice;
mod prepare;

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

struct RestoredTrackState {
    track: PlayableTrack,
    position_ms: u64,
    duration_ms: u64,
}

struct WorkerState {
    request_id: u64,
    seek_pause: Option<bool>,
    output: Option<OpenedAudioOutput>,
    last_device_status: AudioDeviceStatus,
    last_device_probe: Instant,
    device_probe: Option<tokio::sync::oneshot::Receiver<Vec<AudioDeviceInfo>>>,
    queue: PlaybackQueue,
    settings: AppSettings,
    muted: bool,
    quality_pref: AudioQualityPref,
    current: Option<PreparedTrack>,
    restored_track: Option<RestoredTrackState>,
    preloaded: Option<PreparedTrack>,
    prewarm_job: Option<PrewarmJob>,
    pending_load: Option<PendingLoad>,
    load_seq: u64,
    track_dsp: Option<TrackDsp>,
    master_dsp: MasterOutputDsp,
    active_crossfade: Option<ActiveCrossfade>,
    fft: SpectrumAnalyzer,
    playback_state: PlaybackState,
    base_pos_ms: u64,
    clip_bypass_target: Option<ClipBypassTarget>,
    practice: Option<practice::LoopRange>,
    current_gen: u64,
    waiting_eof_drain: bool,
    pending_samples: Vec<f32>,
    pending_cursor: usize,
    last_failed: Option<(PlayableTrack, u64)>,
    midstream_recovery_attempts: u8,
    midstream_recovery_pos_ms: u64,
    consecutive_skip_errors: usize,
    /// Ensures `TrackStarted` is emitted ONLY once output device is ready AND valid audio frames
    /// are actually being emitted (A05 / CORE.md §2).
    track_started_emitted: bool,
}

impl WorkerState {
    fn pause(&mut self, shared: &WorkerShared) {
        if let Some(ref mut pl) = self.pending_load {
            pl.pause_after_load = true;
            if self.seek_pause.is_some() {
                self.seek_pause = Some(true);
            }
            return;
        }
        if self.playback_state == PlaybackState::Playing {
            self.playback_state = PlaybackState::Paused;
            if let Some(ref out) = self.output {
                out.flags.is_playing.store(false, Ordering::Release);
            }
            let pos = shared.position_ms.load(Ordering::Relaxed);
            let buf = shared.buffered_ms.load(Ordering::Relaxed);
            let dur = shared.duration_ms.load(Ordering::Relaxed);
            shared.publish_state(self.make_snapshot(
                self.playback_state,
                pos,
                buf,
                dur,
                None,
                None,
            ));
        }
    }

    fn loudness_config(&self) -> LoudnessConfig {
        LoudnessConfig {
            enabled: self.settings.loudness_norm,
            target_lufs: self.settings.loudness_target_lufs,
            mode: self.settings.loudness_mode,
            max_true_peak_dbtp: DEFAULT_TRUE_PEAK_CEILING_DBTP,
        }
    }

    fn update_device_status(&mut self, shared: &WorkerShared, status: AudioDeviceStatus) {
        if self.last_device_status != status {
            self.last_device_status = status.clone();
            shared.publish_device_status(status);
        }
    }

    fn record_consumption(&self, shared: &WorkerShared, force: bool) {
        let Some(out) = &self.output else { return };
        let rate = out.sample_rate.max(1) as u64;
        if !force && out.flags.listen_frames.load(Ordering::Relaxed) < rate {
            return;
        }
        let frames = out.flags.listen_frames.swap(0, Ordering::Relaxed);
        if frames == 0 {
            return;
        }
        if let Some(p) = self.current.as_ref() {
            shared.resolver.listen(
                p.track.clone(),
                unix_now_secs(),
                (frames * 1_000_000 / rate) as i64,
            );
        }
    }

    fn current_live_pos_ms(&self, shared: &WorkerShared) -> u64 {
        if let Some(ref out) = self.output {
            let played = out.flags.track_frames();
            let live =
                self.base_pos_ms + (played as u128 * 1000 / out.sample_rate.max(1) as u128) as u64;
            let dur = shared.duration_ms.load(Ordering::Relaxed);
            if dur > 0 {
                live.min(dur)
            } else {
                live
            }
        } else {
            shared
                .position_ms
                .load(Ordering::Relaxed)
                .max(self.base_pos_ms)
        }
    }

    /// Opens or validates the active output stream. Returns `Err` if no valid output device exists
    /// so playback can NEVER falsely claim `Playing` without a hardware/mock device (A03).
    fn ensure_output(&mut self, shared: &WorkerShared) -> Result<u32, SonoraError> {
        if let Some(ref out) = self.output {
            if let Some(err_msg) = out.take_stream_error() {
                self.output = None;
                let status = AudioDeviceStatus {
                    selected_device: self.settings.output_device_name.clone(),
                    active_device_name: None,
                    sample_rate: None,
                    channels: None,
                    available: false,
                    error_message: Some(err_msg.clone()),
                };
                self.update_device_status(shared, status);
                return Err(SonoraError::Audio(err_msg));
            }
            return Ok(out.sample_rate);
        }

        // Discard device lists captured before a reopen or an explicit device change.
        self.device_probe = None;
        match shared
            .output_factory
            .open(self.settings.output_device_name.as_deref())
        {
            Ok(opened) => {
                let sr = opened.sample_rate;
                let status = AudioDeviceStatus {
                    selected_device: self.settings.output_device_name.clone(),
                    active_device_name: Some(opened.device_name.clone()),
                    sample_rate: Some(opened.sample_rate),
                    channels: Some(opened.channels),
                    available: true,
                    error_message: None,
                };
                self.current_gen = opened.flags.current_generation();
                self.output = Some(opened);
                self.update_device_status(shared, status);
                Ok(sr)
            }
            Err(e) => {
                warn!("audio output unavailable: {e}");
                let status = AudioDeviceStatus {
                    selected_device: self.settings.output_device_name.clone(),
                    active_device_name: None,
                    sample_rate: None,
                    channels: None,
                    available: false,
                    error_message: Some(e.to_string()),
                };
                self.update_device_status(shared, status);
                Err(e)
            }
        }
    }

    /// Rebuilds per-track DSP, master bus, and FFT when output sample rate changes (A03).
    fn rebuild_dsp_for_rate(&mut self, out_sr: u32) {
        self.master_dsp.set_sample_rate(out_sr);
        self.master_dsp.set_volume(self.settings.volume);
        self.master_dsp.set_muted(self.muted);
        self.fft.set_sample_rate(out_sr);
        self.fft.reset();
        self.pending_samples.clear();
        self.pending_cursor = 0;
        self.active_crossfade = None;
        if let Some(ref cur) = self.current {
            let needs_rebuild = self
                .track_dsp
                .as_ref()
                .map(|d| d.dst_rate() != out_sr || d.src_rate() != cur.decoder.sample_rate())
                .unwrap_or(true);
            if needs_rebuild {
                self.track_dsp = Some(TrackDsp::new_with_loudness(
                    cur.decoder.sample_rate(),
                    out_sr,
                    self.settings.eq.clone(),
                    self.loudness_config(),
                    cur.cached_loudness,
                ));
            }
        }
    }

    /// Handles sudden output device disconnect / headphone unplug while playing (A03):
    /// immediately pauses playback to prevent speaker blast, preserves exact source position,
    /// drops the invalidated stream, and publishes updated device status & paused snapshot.
    fn handle_device_disconnected(&mut self, shared: &WorkerShared, reason: String) {
        self.device_probe = None;
        let live_pos = self.current_live_pos_ms(shared);
        self.output = None;
        self.pending_samples.clear();
        self.pending_cursor = 0;
        self.active_crossfade = None;
        self.waiting_eof_drain = false;
        self.base_pos_ms = live_pos;

        // Resume will seek once after reopening the device. A network read
        // here would delay the Paused snapshot on a disconnected device.
        if let Some(ref mut d) = self.track_dsp {
            d.reset_state();
        }
        self.fft.reset();
        if let Ok(mut g) = shared.spectrum.lock() {
            g.fill(0.0);
        }

        let status = AudioDeviceStatus {
            selected_device: self.settings.output_device_name.clone(),
            active_device_name: None,
            sample_rate: None,
            channels: None,
            available: false,
            error_message: Some(reason.clone()),
        };
        self.update_device_status(shared, status);

        if self.playback_state == PlaybackState::Playing {
            warn!("output device disconnected during playback ({reason}); pausing to prevent unintended output");
            self.playback_state = PlaybackState::Paused;
            let buf = shared.buffered_ms.load(Ordering::Relaxed);
            let dur = shared.duration_ms.load(Ordering::Relaxed);
            shared.publish_state(self.make_snapshot(
                PlaybackState::Paused,
                live_pos,
                buf,
                dur,
                None,
                None,
            ));
        }
    }

    /// Periodically monitors output stream errors, hotplug removal, default-device switches
    /// (headphone unplug -> system fallback to speakers), and device recovery (A03).
    fn poll_device_health(&mut self, shared: &WorkerShared) {
        // 1. Immediate lock-free check for OS stream error callback (zero polling lag).
        if let Some(err_msg) = self.output.as_ref().and_then(|o| o.take_stream_error()) {
            self.handle_device_disconnected(shared, err_msg);
            self.last_device_probe = Instant::now();
            return;
        }

        // WASAPI enumeration can take longer than the entire PCM buffer. Never
        // wait for it on the decoder thread, or queue more probes while it runs.
        let Some(probe) = self.device_probe.as_mut() else {
            if self.last_device_probe.elapsed() >= Duration::from_millis(200) {
                self.last_device_probe = Instant::now();
                let (tx, rx) = tokio::sync::oneshot::channel();
                self.device_probe = Some(rx);
                let factory = shared.output_factory.clone();
                shared.runtime.spawn_blocking(move || {
                    if let Ok(devices) = factory.list_devices() {
                        let _ = tx.send(devices);
                    }
                });
            }
            return;
        };
        let result = probe.try_recv();
        if matches!(
            result,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ) {
            return;
        }
        self.device_probe = None;
        self.last_device_probe = Instant::now();
        let Ok(devices) = result else { return };
        let default_name = devices.iter().find(|d| d.is_default).map(|d| &d.name);

        if let Some(ref active) = self.output {
            let active_name = active.device_name.clone();
            let still_present = devices.iter().any(|d| d.name == active_name);
            let default_switched_while_following = self.settings.output_device_name.is_none()
                && default_name.is_some_and(|dn| dn != &active_name);

            if !still_present {
                self.handle_device_disconnected(shared, format!("输出设备已断开: {active_name}"));
                return;
            }
            if default_switched_while_following {
                if self.playback_state == PlaybackState::Playing {
                    self.handle_device_disconnected(
                        shared,
                        format!("系统默认输出设备已变更（原设备: {active_name}），已自动暂停"),
                    );
                } else {
                    // Not currently playing: drop stale stream so next Play opens the new system default.
                    self.output = None;
                    if let Some(dev) = devices.iter().find(|d| d.is_default) {
                        self.update_device_status(
                            shared,
                            AudioDeviceStatus {
                                selected_device: None,
                                active_device_name: Some(dev.name.clone()),
                                sample_rate: dev.sample_rate,
                                channels: dev.channels,
                                available: true,
                                error_message: None,
                            },
                        );
                    }
                }
            }
        } else {
            // No open stream right now: check whether target (or default) device has recovered!
            let candidate = if let Some(ref sel) = self.settings.output_device_name {
                devices.iter().find(|d| &d.name == sel)
            } else {
                devices
                    .iter()
                    .find(|d| d.is_default)
                    .or_else(|| devices.first())
            };
            if let Some(dev) = candidate {
                self.update_device_status(
                    shared,
                    AudioDeviceStatus {
                        selected_device: self.settings.output_device_name.clone(),
                        active_device_name: Some(dev.name.clone()),
                        sample_rate: dev.sample_rate,
                        channels: dev.channels,
                        available: true,
                        error_message: None,
                    },
                );
            } else if self.last_device_status.available {
                self.update_device_status(
                    shared,
                    AudioDeviceStatus {
                        selected_device: self.settings.output_device_name.clone(),
                        active_device_name: None,
                        sample_rate: None,
                        channels: None,
                        available: false,
                        error_message: Some("未检测到可用音频输出设备".into()),
                    },
                );
            }
        }
    }

    fn persist_track_loudness_if_clean(&self, shared: &WorkerShared) {
        if !self.settings.loudness_norm {
            return;
        }
        let (Some(ref cur), Some(ref dsp)) = (&self.current, &self.track_dsp) else {
            return;
        };
        if !dsp.is_measurement_clean() {
            return;
        }
        let meter = dsp.loudness_meter();
        if meter.gated_block_count() == 0 {
            return;
        }
        let info = meter.snapshot_info(
            format!("{}:{}", cur.track.bvid, cur.track.cid),
            cur.track.bvid.clone(),
            unix_now_secs(),
        );
        let resolver = shared.resolver.clone();
        shared.runtime.spawn(async move {
            let _ = resolver.save_loudness(info).await;
        });
    }

    fn make_snapshot(
        &self,
        state: PlaybackState,
        pos_ms: u64,
        buf_ms: u64,
        dur_ms: u64,
        err: Option<String>,
        err_kind: Option<PlaybackErrorKind>,
    ) -> PlaybackSnapshot {
        if let Some(pl) = &self.pending_load {
            return self.make_target_snapshot(
                PlaybackState::Buffering,
                &pl.track,
                pl.start_ms,
                None,
                None,
            );
        }
        let fallback_track = self.restored_track.as_ref().map(|r| &r.track);
        let active_track = self
            .current
            .as_ref()
            .map(|p| &p.track)
            .or(fallback_track)
            .or_else(|| self.last_failed.as_ref().map(|(t, _)| t));
        PlaybackSnapshot {
            request_id: self.request_id,
            state,
            track_key: active_track.map(|t| format!("{}:{}", t.bvid, t.cid)),
            position_ms: pos_ms,
            duration_ms: dur_ms,
            buffered_ms: buf_ms,
            quality: self.current.as_ref().map(|p| p.quality.clone()),
            volume: self.settings.volume,
            muted: self.muted,
            current_track: active_track.cloned(),
            error_message: err,
            error_kind: err_kind,
        }
    }

    fn make_target_snapshot(
        &self,
        state: PlaybackState,
        track: &PlayableTrack,
        pos_ms: u64,
        err: Option<String>,
        err_kind: Option<PlaybackErrorKind>,
    ) -> PlaybackSnapshot {
        PlaybackSnapshot {
            request_id: self.request_id,
            state,
            track_key: Some(format!("{}:{}", track.bvid, track.cid)),
            position_ms: pos_ms,
            duration_ms: (track.duration_sec.max(0) as u64) * 1000,
            buffered_ms: 0,
            quality: None,
            volume: self.settings.volume,
            muted: self.muted,
            current_track: Some(track.clone()),
            error_message: err,
            error_kind: err_kind,
        }
    }

    fn invalidate_prewarm(&mut self) {
        self.preloaded = None;
        // A successful job transfers the token to PreparedTrack. Dropping its
        // receiver must not cancel later HTTP reads on the promoted decoder.
        if let Some(job) = self.prewarm_job.take() {
            job.cancel.cancel();
        }
    }

    fn cancel_pending_load(&mut self) {
        if let Some(old) = self.pending_load.take() {
            old.cancel.cancel();
        }
        self.load_seq = self.load_seq.wrapping_add(1);
    }

    fn start_prepared(
        &mut self,
        shared: &WorkerShared,
        mut p: PreparedTrack,
        start_ms: u64,
        start_paused: bool,
        is_recovery: bool,
    ) {
        if !is_clip_bypassed_for(self.clip_bypass_target.as_ref(), &p.track) {
            self.clip_bypass_target = None;
        }
        let bypass_active = is_clip_bypassed_for(self.clip_bypass_target.as_ref(), &p.track);
        let dur_ms = resolve_track_duration_ms(&p);
        let effective_start_ms = if start_ms == 0 {
            first_clip_start_ms(&p.track, dur_ms, bypass_active)
        } else {
            seek_target(&p.track, start_ms, dur_ms, bypass_active)
        };
        if effective_start_ms > 0 {
            if let Err(e) = p.decoder.seek_ms(effective_start_ms) {
                self.handle_playback_failure(shared, p.track.clone(), effective_start_ms, e);
                return;
            }
        }

        // Strict A03 rule: NEVER enter Playing without an actual ready output device!
        let out_sr = match self.ensure_output(shared) {
            Ok(sr) => sr,
            Err(err) => {
                let track = p.track.clone();
                let msg = err.to_string();
                self.base_pos_ms = effective_start_ms;
                self.queue.sync_current_track_identity(&p.track);
                shared.publish_queue_state(&self.queue);
                self.record_consumption(shared, true);
                self.current = Some(p);
                self.track_dsp = None;
                self.active_crossfade = None;
                self.waiting_eof_drain = false;
                self.pending_samples.clear();
                self.pending_cursor = 0;
                self.track_started_emitted = false;
                self.last_failed = Some((track.clone(), effective_start_ms));
                self.playback_state = PlaybackState::Error;
                let _ = shared.events_tx.send(EngineEvent::Error(msg.clone()));
                shared.publish_state(self.make_snapshot(
                    PlaybackState::Error,
                    effective_start_ms,
                    effective_start_ms,
                    dur_ms,
                    Some(msg),
                    Some(PlaybackErrorKind::DeviceUnavailable),
                ));
                return;
            }
        };

        let mut dsp = TrackDsp::new_with_loudness(
            p.decoder.sample_rate(),
            out_sr,
            self.settings.eq.clone(),
            self.loudness_config(),
            p.cached_loudness,
        );
        if effective_start_ms > 0 || is_recovery {
            dsp.mark_measurement_dirty();
        }
        self.track_dsp = Some(dsp);
        self.master_dsp.set_sample_rate(out_sr);
        self.master_dsp.set_volume(self.settings.volume);
        self.master_dsp.set_muted(self.muted);
        self.active_crossfade = None;
        self.fft.set_sample_rate(out_sr);
        self.fft.reset();

        self.pending_samples.clear();
        self.pending_cursor = 0;
        self.base_pos_ms = effective_start_ms;
        self.invalidate_prewarm();
        self.waiting_eof_drain = false;
        self.last_failed = None;
        self.seek_pause = None;
        self.consecutive_skip_errors = 0;
        self.track_started_emitted = is_recovery;
        if is_recovery {
            self.midstream_recovery_pos_ms = effective_start_ms;
        } else {
            self.midstream_recovery_attempts = 0;
            self.midstream_recovery_pos_ms = 0;
        }

        let target_state = if start_paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        };

        if let Some(ref out) = self.output {
            self.current_gen = out.flags.flush_generation();
            out.flags.is_playing.store(!start_paused, Ordering::Release);
        }
        self.playback_state = target_state;

        if p.quality.is_fallback {
            let _ = shared.events_tx.send(EngineEvent::QualityFallback {
                track_key: format!("{}:{}", p.track.bvid, p.track.cid),
                codec_label: p.quality.codec_label.clone(),
            });
        }
        self.queue.sync_current_track_identity(&p.track);
        shared.publish_queue_state(&self.queue);
        self.record_consumption(shared, true);
        self.current = Some(p);
        let snap = self.make_snapshot(
            target_state,
            effective_start_ms,
            effective_start_ms,
            dur_ms,
            None,
            None,
        );
        shared.publish_state(snap);
    }

    /// Unified non-blocking cancellable load launcher used by LoadAndPlay, PlayQueue,
    /// JumpQueue, Next, Prev, EOF, clip-end, Retry, and mid-stream recovery (A01/A02).
    fn request_load(
        &mut self,
        shared: &WorkerShared,
        track: PlayableTrack,
        start_ms: u64,
        pref: AudioQualityPref,
        allow_preloaded: bool,
    ) {
        self.request_load_internal(shared, track, start_ms, pref, allow_preloaded, false, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn request_load_internal(
        &mut self,
        shared: &WorkerShared,
        track: PlayableTrack,
        start_ms: u64,
        pref: AudioQualityPref,
        allow_preloaded: bool,
        is_recovery: bool,
        ignore_existing_cache: bool,
    ) {
        if !is_recovery {
            self.practice = None;
        }
        self.cancel_pending_load();
        self.seek_pause = None;
        self.restored_track = None;
        self.active_crossfade = None;
        self.waiting_eof_drain = false;
        self.pending_samples.clear();
        self.pending_cursor = 0;
        self.track_started_emitted = false;
        self.fft.reset();
        if let Ok(mut g) = shared.spectrum.lock() {
            g.fill(0.0);
        }

        if allow_preloaded && start_ms == 0 && !ignore_existing_cache {
            if let Some(hit) = self
                .preloaded
                .take()
                .filter(|p| p.matches_selection(&track, pref))
            {
                self.start_prepared(shared, hit, 0, false, false);
                return;
            }
        }

        // Invalidate any stale prewarm from previous queue/track/pref when starting a fresh load (A05).
        self.invalidate_prewarm();

        if let Some(ref out) = self.output {
            out.flags.is_playing.store(false, Ordering::Release);
            self.current_gen = out.flags.flush_generation();
        }
        self.record_consumption(shared, true);
        self.current = None;
        self.playback_state = PlaybackState::Buffering;
        shared.publish_state(self.make_target_snapshot(
            PlaybackState::Buffering,
            &track,
            start_ms,
            None,
            None,
        ));

        let seq = self.load_seq;
        let cancel = CancellationToken::new();
        let cancel_bg = cancel.clone();
        let ctx = shared.prepare_context(self.settings.loudness_mode);
        let track_bg = track.clone();
        let (tx, rx) = mpsc::unbounded_channel();

        thread::spawn(move || {
            let res = ctx.prepare(track_bg, pref, ignore_existing_cache, cancel_bg);
            let _ = tx.send((seq, res));
        });

        self.pending_load = Some(PendingLoad {
            expand_parent: false,
            started: Instant::now(),
            seq,
            track,
            start_ms,
            pause_after_load: false,
            is_recovery,
            cancel,
            rx,
        });
    }

    fn handle_playback_failure(
        &mut self,
        shared: &WorkerShared,
        track: PlayableTrack,
        failed_pos_ms: u64,
        err: SonoraError,
    ) {
        // Superseded loads are discarded by sequence before reaching here.
        // A cancelled read on the active decoder must not leave Playing with
        // no track, which would busy-loop and keep the transport stuck.
        let err = match err.playback_error_kind() {
            PlaybackErrorKind::Cancelled => SonoraError::Network("当前音频读取中断，请重试".into()),
            _ => err,
        };
        let kind = err.playback_error_kind();
        error!("playback failed for {} ({:?}): {err}", track.bvid, kind);
        self.current = None;
        self.active_crossfade = None;
        self.waiting_eof_drain = false;
        self.pending_samples.clear();
        self.pending_cursor = 0;
        self.track_started_emitted = false;
        self.last_failed = Some((track.clone(), failed_pos_ms));
        self.playback_state = PlaybackState::Error;
        if let Some(ref out) = self.output {
            out.flags.is_playing.store(false, Ordering::Release);
            self.current_gen = out.flags.flush_generation();
        }
        let msg = err.to_string();
        let _ = shared.events_tx.send(EngineEvent::Error(msg.clone()));
        shared.publish_state(self.make_target_snapshot(
            PlaybackState::Error,
            &track,
            failed_pos_ms,
            Some(msg),
            Some(kind),
        ));

        // Optional skip-on-error setting with strict infinite-loop guard (A02).
        let can_auto_skip = self.seek_pause.is_none()
            && self.settings.skip_on_error
            && kind != PlaybackErrorKind::DeviceUnavailable
            && self.queue.mode() != PlayMode::RepeatOne
            && self.queue.len() > 1
            && self.consecutive_skip_errors + 1 < self.queue.len();
        if can_auto_skip {
            if let Some(next_track) = self.queue.advance_next(false) {
                self.consecutive_skip_errors += 1;
                self.midstream_recovery_attempts = 0;
                shared.publish_queue_state(&self.queue);
                let pref = self.quality_pref;
                self.request_load_internal(shared, next_track, 0, pref, true, false, false);
            }
        }
    }

    /// Resumes playback on the current loaded track after checking/reopening the output device
    /// and rebuilding DSP if the output sample rate changed (A03).
    fn resume_loaded_track(&mut self, shared: &WorkerShared) {
        let Some(track) = self.current.as_ref().map(|c| c.track.clone()) else {
            return;
        };
        let resume_pos = self
            .base_pos_ms
            .max(shared.position_ms.load(Ordering::Relaxed));
        let had_output = self.output.is_some();
        match self.ensure_output(shared) {
            Ok(out_sr) => {
                if !had_output {
                    self.base_pos_ms = resume_pos;
                    if let Some(ref mut c) = self.current {
                        if let Err(err) = c.decoder.seek_ms(resume_pos) {
                            self.handle_playback_failure(shared, track, resume_pos, err);
                            return;
                        }
                    }
                    self.rebuild_dsp_for_rate(out_sr);
                    if let Some(ref out) = self.output {
                        self.current_gen = out.flags.flush_generation();
                    }
                } else {
                    self.rebuild_dsp_for_rate(out_sr);
                }
                self.playback_state = PlaybackState::Playing;
                if let Some(ref out) = self.output {
                    out.flags.is_playing.store(true, Ordering::Release);
                }
                let buf = shared.buffered_ms.load(Ordering::Relaxed);
                let dur = shared.duration_ms.load(Ordering::Relaxed);
                shared.publish_state(self.make_snapshot(
                    PlaybackState::Playing,
                    resume_pos,
                    buf,
                    dur,
                    None,
                    None,
                ));
            }
            Err(err) => {
                let msg = err.to_string();
                let dur = shared.duration_ms.load(Ordering::Relaxed);
                let buf = shared.buffered_ms.load(Ordering::Relaxed);
                self.last_failed = Some((track, resume_pos));
                self.playback_state = PlaybackState::Error;
                let _ = shared.events_tx.send(EngineEvent::Error(msg.clone()));
                shared.publish_state(self.make_snapshot(
                    PlaybackState::Error,
                    resume_pos,
                    buf,
                    dur,
                    Some(msg),
                    Some(PlaybackErrorKind::DeviceUnavailable),
                ));
            }
        }
    }
}

fn decode_worker_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<CommandEnvelope>,
    shared: WorkerShared,
    initial_settings: AppSettings,
) {
    let (output, init_device_status) = match shared
        .output_factory
        .open(initial_settings.output_device_name.as_deref())
    {
        Ok(opened) => {
            let status = AudioDeviceStatus {
                selected_device: initial_settings.output_device_name.clone(),
                active_device_name: Some(opened.device_name.clone()),
                sample_rate: Some(opened.sample_rate),
                channels: Some(opened.channels),
                available: true,
                error_message: None,
            };
            (Some(opened), status)
        }
        Err(e) => {
            warn!("audio output unavailable at startup: {e}");
            let status = AudioDeviceStatus {
                selected_device: initial_settings.output_device_name.clone(),
                active_device_name: None,
                sample_rate: None,
                channels: None,
                available: false,
                error_message: Some(e.to_string()),
            };
            (None, status)
        }
    };

    shared.publish_device_status(init_device_status.clone());

    let init_sr = output.as_ref().map(|o| o.sample_rate).unwrap_or(48_000);
    let init_gen = output
        .as_ref()
        .map(|o| o.flags.current_generation())
        .unwrap_or(1);
    let init_vol = initial_settings.volume;
    let init_pref = initial_settings.quality_pref;

    let mut st = WorkerState {
        request_id: 0,
        seek_pause: None,
        output,
        last_device_status: init_device_status,
        last_device_probe: Instant::now(),
        device_probe: None,
        queue: PlaybackQueue::default(),
        settings: initial_settings,
        muted: false,
        quality_pref: init_pref,
        current: None,
        restored_track: None,
        preloaded: None,
        prewarm_job: None,
        pending_load: None,
        load_seq: 0,
        track_dsp: None,
        master_dsp: MasterOutputDsp::new(init_sr, init_vol, false),
        active_crossfade: None,
        fft: SpectrumAnalyzer::new(init_sr),
        playback_state: PlaybackState::Idle,
        base_pos_ms: 0,
        clip_bypass_target: None,
        practice: None,
        current_gen: init_gen,
        waiting_eof_drain: false,
        pending_samples: Vec::with_capacity(16384),
        pending_cursor: 0,
        last_failed: None,
        midstream_recovery_attempts: 0,
        midstream_recovery_pos_ms: 0,
        consecutive_skip_errors: 0,
        track_started_emitted: false,
    };

    let mut raw_buf = Vec::<f32>::with_capacity(8192);
    let mut processed_buf = Vec::<f32>::with_capacity(8192);
    let mut mixed_buf = Vec::<f32>::with_capacity(8192);
    let mut last_progress = (0, 0, Instant::now());
    let mut sleep_deadline: Option<Instant> = None;
    let mut last_prewarm_failure: Option<Instant> = None;

    loop {
        st.record_consumption(&shared, cmd_rx.is_closed());
        if cmd_rx.is_closed() && cmd_rx.is_empty() {
            st.cancel_pending_load();
            st.invalidate_prewarm();
            return;
        }
        // 0. Monitor output device hotplug / unplug / OS stream errors / device recovery (A03).
        st.poll_device_health(&shared);

        // 1. Drain pending commands, coalescing rapid Seek drags to the latest target (A01).
        let mut coalesced_seek: Option<u64> = None;
        while let Ok(CommandEnvelope {
            command: cmd,
            request_id,
            expected,
        }) = cmd_rx.try_recv()
        {
            if let Some(id) = request_id {
                st.request_id = id;
            }
            let candidate = match &cmd {
                AudioCommand::Seek(_) => st
                    .pending_load
                    .as_ref()
                    .map(|p| &p.track)
                    .or_else(|| st.current.as_ref().map(|p| &p.track))
                    .or_else(|| st.restored_track.as_ref().map(|p| &p.track)),
                AudioCommand::JumpQueue(idx) => st.queue.items().get(*idx),
                _ => None,
            };
            if matches!(cmd, AudioCommand::Seek(_) | AudioCommand::JumpQueue(_))
                && candidate.is_none_or(|t| {
                    expected
                        .as_ref()
                        .is_some_and(|(bv, cid)| *bv != t.bvid || (*cid > 0 && t.cid != *cid))
                })
            {
                let mut snap = shared.snapshot.blocking_read().clone();
                snap.request_id = st.request_id;
                snap.position_ms = shared.position_ms.load(Ordering::Relaxed);
                snap.buffered_ms = shared.buffered_ms.load(Ordering::Relaxed);
                shared.publish_state(snap);
                let _ = shared.events_tx.send(EngineEvent::Error(
                    "当前曲目或队列已变化，请重新选择后重试".into(),
                ));
                continue;
            }
            st.record_consumption(&shared, true);
            if matches!(
                &cmd,
                AudioCommand::SetClipBypass { bypass: true, .. } | AudioCommand::RestoreSession(_)
            ) {
                st.practice = None;
            }
            match cmd {
                AudioCommand::SleepTimer(delay) => {
                    sleep_deadline = delay.and_then(|d| Instant::now().checked_add(d));
                    st.master_dsp.set_volume(st.settings.volume);
                }
                AudioCommand::PracticeLoop { bvid, cid, bounds } => {
                    let Some(cur) = st.current.as_ref() else {
                        continue;
                    };
                    if cur.track.bvid != bvid || cur.track.cid != cid {
                        continue;
                    }
                    st.practice = bounds.and_then(|(a, b)| {
                        practice::LoopRange::checked(
                            a,
                            b,
                            shared.duration_ms.load(Ordering::Relaxed),
                            &cur.track.clip_segments,
                        )
                    });
                    if let Some(range) = st.practice {
                        st.invalidate_prewarm();
                        coalesced_seek = Some(range.start);
                    }
                }
                AudioCommand::Seek(ms) => {
                    coalesced_seek = Some(ms);
                }
                AudioCommand::LoadAndPlay {
                    track,
                    start_ms,
                    quality_pref: pref,
                } => {
                    coalesced_seek = None;
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    st.quality_pref = pref;
                    st.queue.set_single(track.clone());
                    shared.publish_queue_state(&st.queue);
                    st.request_load(&shared, track, start_ms, pref, false);
                }
                AudioCommand::PlayQueue {
                    tracks,
                    start_index,
                    quality_pref: pref,
                } => {
                    coalesced_seek = None;
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    st.quality_pref = pref;
                    st.queue.replace(tracks, start_index);
                    shared.publish_queue_state(&st.queue);
                    if let Some(track) = st.queue.current().cloned() {
                        let expand = track.cid == 0;
                        st.request_load(&shared, track, 0, pref, false);
                        if let Some(load) = &mut st.pending_load {
                            load.expand_parent = expand;
                        }
                    }
                }
                AudioCommand::JumpQueue(idx) => {
                    coalesced_seek = None;
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    if let Some(track) = st.queue.jump_to_item(idx) {
                        shared.publish_queue_state(&st.queue);
                        let pref = st.quality_pref;
                        st.request_load(&shared, track, 0, pref, false);
                    }
                }
                AudioCommand::ReorderQueue {
                    from_index,
                    to_index,
                } => {
                    let prev_next_key = st
                        .queue
                        .peek_next()
                        .map(|t| format!("{}:{}", t.bvid, t.cid));
                    if st.queue.move_item(from_index, to_index) {
                        let new_next_key = st
                            .queue
                            .peek_next()
                            .map(|t| format!("{}:{}", t.bvid, t.cid));
                        if prev_next_key != new_next_key {
                            st.active_crossfade = None;
                            st.invalidate_prewarm();
                        }
                        shared.publish_queue_state(&st.queue);
                    }
                }
                AudioCommand::InsertNext(track) => {
                    let was_empty = st.queue.is_empty();
                    let _ = st.queue.insert_next(track.clone());
                    st.active_crossfade = None;
                    st.invalidate_prewarm();
                    shared.publish_queue_state(&st.queue);
                    if was_empty {
                        coalesced_seek = None;
                        st.consecutive_skip_errors = 0;
                        st.midstream_recovery_attempts = 0;
                        st.last_failed = None;
                        let pref = st.quality_pref;
                        st.request_load(&shared, track, 0, pref, false);
                    }
                }
                AudioCommand::RemoveQueueItem(idx) => {
                    let outcome = st.queue.remove_item(idx);
                    if !outcome.removed {
                        continue;
                    }
                    st.active_crossfade = None;
                    st.invalidate_prewarm();
                    shared.publish_queue_state(&st.queue);

                    if outcome.removed_was_current {
                        coalesced_seek = None;
                        let was_active_play = matches!(
                            st.playback_state,
                            PlaybackState::Playing | PlaybackState::Buffering
                        );
                        if let Some(next_track) = outcome.next_track {
                            if was_active_play {
                                let pref = st.quality_pref;
                                st.request_load(&shared, next_track, 0, pref, false);
                            } else {
                                st.cancel_pending_load();
                                st.current = None;
                                st.waiting_eof_drain = false;
                                st.pending_samples.clear();
                                st.pending_cursor = 0;
                                st.last_failed = None;
                                if let Some(ref out) = st.output {
                                    out.flags.is_playing.store(false, Ordering::Release);
                                    st.current_gen = out.flags.flush_generation();
                                }
                                let dur_ms = (next_track.duration_sec.max(0) as u64) * 1000;
                                let start_ms = first_clip_start_ms(&next_track, dur_ms, false);
                                st.base_pos_ms = start_ms;
                                st.playback_state = PlaybackState::Paused;
                                st.restored_track = Some(RestoredTrackState {
                                    track: next_track,
                                    position_ms: start_ms,
                                    duration_ms: dur_ms,
                                });
                                shared.publish_state(st.make_snapshot(
                                    PlaybackState::Paused,
                                    start_ms,
                                    0,
                                    dur_ms,
                                    None,
                                    None,
                                ));
                            }
                        } else {
                            st.cancel_pending_load();
                            st.current = None;
                            st.restored_track = None;
                            st.waiting_eof_drain = false;
                            st.pending_samples.clear();
                            st.pending_cursor = 0;
                            st.last_failed = None;
                            st.playback_state = PlaybackState::Idle;
                            if let Some(ref out) = st.output {
                                out.flags.is_playing.store(false, Ordering::Release);
                                st.current_gen = out.flags.flush_generation();
                            }
                            shared.publish_state(st.make_snapshot(
                                PlaybackState::Idle,
                                0,
                                0,
                                0,
                                None,
                                None,
                            ));
                        }
                    }
                }
                AudioCommand::ClearQueue => {
                    st.practice = None;
                    coalesced_seek = None;
                    st.queue.clear();
                    st.cancel_pending_load();
                    st.invalidate_prewarm();
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    st.playback_state = PlaybackState::Idle;
                    st.current = None;
                    st.restored_track = None;
                    st.active_crossfade = None;
                    st.clip_bypass_target = None;
                    st.waiting_eof_drain = false;
                    st.pending_samples.clear();
                    st.pending_cursor = 0;
                    st.track_started_emitted = false;
                    st.fft.reset();
                    if let Ok(mut g) = shared.spectrum.lock() {
                        g.fill(0.0);
                    }
                    if let Some(ref out) = st.output {
                        out.flags.is_playing.store(false, Ordering::Release);
                        st.current_gen = out.flags.flush_generation();
                    }
                    shared.publish_queue_state(&st.queue);
                    shared.publish_state(st.make_snapshot(
                        PlaybackState::Idle,
                        0,
                        0,
                        0,
                        None,
                        None,
                    ));
                }
                AudioCommand::RestoreSession(session) => {
                    coalesced_seek = None;
                    st.cancel_pending_load();
                    st.invalidate_prewarm();
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    st.current = None;
                    st.active_crossfade = None;
                    st.clip_bypass_target = None;
                    st.waiting_eof_drain = false;
                    st.pending_samples.clear();
                    st.pending_cursor = 0;
                    st.track_started_emitted = false;
                    if let Some(ref out) = st.output {
                        out.flags.is_playing.store(false, Ordering::Release);
                        st.current_gen = out.flags.flush_generation();
                    }

                    st.queue.restore(
                        session.items,
                        session.play_order,
                        session.cursor,
                        session.current_index,
                        session.mode,
                    );

                    if let Some(mut cur_track) = st.queue.current().cloned() {
                        if let Ok(Some(db_segs)) = shared.runtime.block_on(
                            shared
                                .resolver
                                .load_clip(cur_track.bvid.clone(), cur_track.cid),
                        ) {
                            let normalized = normalize_clip_segments(db_segs);
                            cur_track.clip_segments = normalized.clone();
                            st.queue.update_track_clips(
                                &cur_track.bvid,
                                cur_track.cid,
                                &normalized,
                            );
                        } else if !cur_track.clip_segments.is_empty() {
                            cur_track.clip_segments =
                                normalize_clip_segments(cur_track.clip_segments);
                        }

                        let dur_ms = if session.duration_ms > 0 {
                            session.duration_ms
                        } else {
                            (cur_track.duration_sec.max(0) as u64) * 1000
                        };
                        let mut restored_pos = if dur_ms > 0 {
                            session.position_ms.min(dur_ms)
                        } else {
                            session.position_ms
                        };
                        if !cur_track.clip_segments.is_empty() {
                            restored_pos = match evaluate_clip_position(
                                restored_pos,
                                &cur_track.clip_segments,
                            ) {
                                ClipAction::Continue => restored_pos,
                                ClipAction::JumpTo(seg_start) => seg_start,
                                ClipAction::EndTrack => {
                                    first_clip_start_ms(&cur_track, dur_ms, false)
                                }
                            };
                        }

                        st.base_pos_ms = restored_pos;
                        st.playback_state = PlaybackState::Paused;
                        st.restored_track = Some(RestoredTrackState {
                            track: cur_track,
                            position_ms: restored_pos,
                            duration_ms: dur_ms,
                        });
                        shared.publish_queue_state(&st.queue);
                        shared.publish_state(st.make_snapshot(
                            PlaybackState::Paused,
                            restored_pos,
                            0,
                            dur_ms,
                            None,
                            None,
                        ));
                    } else {
                        st.restored_track = None;
                        st.base_pos_ms = 0;
                        st.playback_state = PlaybackState::Idle;
                        shared.publish_queue_state(&st.queue);
                        shared.publish_state(st.make_snapshot(
                            PlaybackState::Idle,
                            0,
                            0,
                            0,
                            None,
                            None,
                        ));
                    }
                }
                AudioCommand::Next => {
                    coalesced_seek = None;
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    if let Some(track) = st.queue.advance_next(true) {
                        shared.publish_queue_state(&st.queue);
                        let pref = st.quality_pref;
                        st.request_load(&shared, track, 0, pref, true);
                    }
                }
                AudioCommand::Prev => {
                    coalesced_seek = None;
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    if let Some(track) = st.queue.advance_prev() {
                        shared.publish_queue_state(&st.queue);
                        let pref = st.quality_pref;
                        st.request_load(&shared, track, 0, pref, false);
                    }
                }
                AudioCommand::Retry => {
                    coalesced_seek = None;
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    if st.playback_state == PlaybackState::Error && st.current.is_some() {
                        // Fast device-recovery path: track is already decoded and waiting on output device (A03).
                        st.resume_loaded_track(&shared);
                        continue;
                    }
                    let target = st.last_failed.clone().or_else(|| {
                        st.queue
                            .current()
                            .cloned()
                            .map(|t| (t, shared.position_ms.load(Ordering::Relaxed)))
                    });
                    if let Some((track, pos_ms)) = target {
                        let pref = st.quality_pref;
                        let pause = st.seek_pause;
                        let expand = track.cid == 0;
                        st.request_load_internal(&shared, track, pos_ms, pref, false, false, true);
                        st.seek_pause = pause;
                        if let Some(pl) = &mut st.pending_load {
                            pl.pause_after_load = pause.unwrap_or(false);
                            pl.expand_parent = expand;
                        }
                    }
                }
                AudioCommand::SetSkipOnError(enabled) => {
                    st.settings.skip_on_error = enabled;
                }
                AudioCommand::TogglePause => {
                    if let Some(ref mut pl) = st.pending_load {
                        // Remember pause intent while track is still buffering!
                        pl.pause_after_load = !pl.pause_after_load;
                        if st.seek_pause.is_some() {
                            st.seek_pause = Some(pl.pause_after_load);
                        }
                        continue;
                    }
                    if st.playback_state == PlaybackState::Error {
                        if st.current.is_some() {
                            st.resume_loaded_track(&shared);
                        } else if let Some((track, pos_ms)) = st.last_failed.clone() {
                            st.consecutive_skip_errors = 0;
                            st.midstream_recovery_attempts = 0;
                            let pref = st.quality_pref;
                            st.request_load_internal(
                                &shared, track, pos_ms, pref, false, false, true,
                            );
                        }
                        continue;
                    }
                    if st.playback_state == PlaybackState::Playing {
                        st.playback_state = PlaybackState::Paused;
                        if let Some(ref out) = st.output {
                            out.flags.is_playing.store(false, Ordering::Release);
                        }
                        let pos = shared.position_ms.load(Ordering::Relaxed);
                        let buf = shared.buffered_ms.load(Ordering::Relaxed);
                        let dur = shared.duration_ms.load(Ordering::Relaxed);
                        shared.publish_state(st.make_snapshot(
                            st.playback_state,
                            pos,
                            buf,
                            dur,
                            None,
                            None,
                        ));
                    } else if st.playback_state == PlaybackState::Paused && st.current.is_some() {
                        st.resume_loaded_track(&shared);
                    } else if st.playback_state == PlaybackState::Paused {
                        if let Some(rt) = st.restored_track.take() {
                            let pref = st.quality_pref;
                            st.request_load(&shared, rt.track, rt.position_ms, pref, false);
                        }
                    }
                }
                AudioCommand::Pause => st.pause(&shared),
                AudioCommand::Resume => {
                    if let Some(ref mut pl) = st.pending_load {
                        pl.pause_after_load = false;
                        if st.seek_pause.is_some() {
                            st.seek_pause = Some(false);
                        }
                        continue;
                    }
                    if st.playback_state == PlaybackState::Error {
                        if st.current.is_some() {
                            st.resume_loaded_track(&shared);
                        } else if let Some((track, pos_ms)) = st.last_failed.clone() {
                            st.consecutive_skip_errors = 0;
                            st.midstream_recovery_attempts = 0;
                            let pref = st.quality_pref;
                            st.request_load_internal(
                                &shared, track, pos_ms, pref, false, false, true,
                            );
                        }
                        continue;
                    }
                    if st.playback_state == PlaybackState::Paused && st.current.is_some() {
                        st.resume_loaded_track(&shared);
                    } else if st.playback_state == PlaybackState::Paused {
                        if let Some(rt) = st.restored_track.take() {
                            let pref = st.quality_pref;
                            st.request_load(&shared, rt.track, rt.position_ms, pref, false);
                        }
                    }
                }
                AudioCommand::SetVolume(vol) => {
                    st.settings.volume = vol.clamp(0.0, 1.0);
                    st.master_dsp.set_volume(st.settings.volume);
                    let pos = shared.position_ms.load(Ordering::Relaxed);
                    let buf = shared.buffered_ms.load(Ordering::Relaxed);
                    let dur = shared.duration_ms.load(Ordering::Relaxed);
                    shared.publish_state(st.make_snapshot(
                        st.playback_state,
                        pos,
                        buf,
                        dur,
                        None,
                        None,
                    ));
                }
                AudioCommand::SetMute(m) => {
                    st.muted = m;
                    st.master_dsp.set_muted(st.muted);
                    let pos = shared.position_ms.load(Ordering::Relaxed);
                    let buf = shared.buffered_ms.load(Ordering::Relaxed);
                    let dur = shared.duration_ms.load(Ordering::Relaxed);
                    shared.publish_state(st.make_snapshot(
                        st.playback_state,
                        pos,
                        buf,
                        dur,
                        None,
                        None,
                    ));
                }
                AudioCommand::SetMode(mode) => {
                    st.queue.set_mode(mode);
                    st.active_crossfade = None;
                    st.invalidate_prewarm();
                    shared.publish_queue_state(&st.queue);
                }
                AudioCommand::SetQualityPref(pref) => {
                    if st.quality_pref != pref {
                        st.quality_pref = pref;
                        st.settings.quality_pref = pref;
                        st.active_crossfade = None;
                        st.invalidate_prewarm();
                    }
                }
                AudioCommand::SetEq(eq) => {
                    st.settings.eq = eq.clone();
                    if let Some(ref mut d) = st.track_dsp {
                        d.set_eq(eq.clone());
                    }
                    if let Some(ref mut xf) = st.active_crossfade {
                        xf.next_dsp.set_eq(eq);
                    }
                }
                AudioCommand::SetLoudnessNorm(enabled) => {
                    st.settings.loudness_norm = enabled;
                    let cfg = st.loudness_config();
                    if let Some(ref mut d) = st.track_dsp {
                        d.set_loudness_config(cfg, None);
                    }
                    if let Some(ref mut xf) = st.active_crossfade {
                        xf.next_dsp.set_loudness_config(cfg, None);
                    }
                }
                AudioCommand::SetLoudnessConfig {
                    enabled,
                    target_lufs,
                    mode,
                } => {
                    let mode_changed = st.settings.loudness_mode != mode;
                    st.settings.loudness_norm = enabled;
                    st.settings.loudness_target_lufs = target_lufs.clamp(-30.0, -5.0);
                    st.settings.loudness_mode = mode;
                    let cfg = st.loudness_config();
                    let reloaded_cache = if mode_changed {
                        st.current.as_ref().and_then(|cur| {
                            let tk = format!("{}:{}", cur.track.bvid, cur.track.cid);
                            let ak = cur.track.bvid.clone();
                            shared
                                .runtime
                                .block_on(shared.resolver.load_loudness(tk, ak, mode))
                                .ok()
                                .flatten()
                        })
                    } else {
                        None
                    };
                    if let Some(ref mut cur) = st.current {
                        if mode_changed {
                            cur.cached_loudness = reloaded_cache;
                        }
                    }
                    if let Some(ref mut d) = st.track_dsp {
                        if mode_changed && reloaded_cache.is_none() {
                            d.clear_cached_loudness();
                        }
                        d.set_loudness_config(cfg, reloaded_cache);
                    }
                    if let Some(ref mut xf) = st.active_crossfade {
                        xf.next_dsp.set_loudness_config(cfg, None);
                    }
                }
                AudioCommand::SetOutputDevice(device_name) => {
                    let normalized = device_name
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let was_playing = st.playback_state == PlaybackState::Playing;
                    let live_pos = st.current_live_pos_ms(&shared);
                    st.settings.output_device_name = normalized;
                    st.output = None;
                    st.pending_samples.clear();
                    st.pending_cursor = 0;
                    st.active_crossfade = None;
                    st.waiting_eof_drain = false;
                    st.base_pos_ms = live_pos;
                    if let Some(ref mut cur) = st.current {
                        let _ = cur.decoder.seek_ms(live_pos);
                    }
                    match st.ensure_output(&shared) {
                        Ok(new_sr) => {
                            st.rebuild_dsp_for_rate(new_sr);
                            if let Some(ref out) = st.output {
                                st.current_gen = out.flags.flush_generation();
                                out.flags.is_playing.store(was_playing, Ordering::Release);
                            }
                            if was_playing {
                                st.playback_state = PlaybackState::Playing;
                            } else if st.playback_state == PlaybackState::Error
                                && st.current.is_some()
                            {
                                st.playback_state = PlaybackState::Paused;
                            }
                            if st.current.is_some() {
                                let buf = shared.buffered_ms.load(Ordering::Relaxed);
                                let dur = shared.duration_ms.load(Ordering::Relaxed);
                                shared.publish_state(st.make_snapshot(
                                    st.playback_state,
                                    live_pos,
                                    buf,
                                    dur,
                                    None,
                                    None,
                                ));
                            }
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            if let Some(ref cur) = st.current {
                                let track = cur.track.clone();
                                st.last_failed = Some((track, live_pos));
                                st.playback_state = PlaybackState::Error;
                                let buf = shared.buffered_ms.load(Ordering::Relaxed);
                                let dur = shared.duration_ms.load(Ordering::Relaxed);
                                let _ = shared.events_tx.send(EngineEvent::Error(msg.clone()));
                                shared.publish_state(st.make_snapshot(
                                    PlaybackState::Error,
                                    live_pos,
                                    buf,
                                    dur,
                                    Some(msg),
                                    Some(PlaybackErrorKind::DeviceUnavailable),
                                ));
                            }
                        }
                    }
                }
                AudioCommand::SetCrossfadeSecs(secs) => {
                    st.settings.crossfade_secs = secs.clamp(0.0, 12.0);
                    if st.settings.crossfade_secs < 0.2 {
                        st.active_crossfade = None;
                    }
                }
                AudioCommand::SetSpectrumSubscribed(sub) => {
                    shared.spectrum_subscribed.store(sub, Ordering::Relaxed);
                }
                AudioCommand::SetActiveClip {
                    bvid,
                    cid,
                    segments,
                    reload_effective,
                } => {
                    // Invalidate stale prewarm if clip changed for the prewarmed track (A05).
                    let prewarm_affected =
                        st.preloaded.as_ref().is_some_and(|p| p.track.bvid == bvid)
                            || st
                                .prewarm_job
                                .as_ref()
                                .is_some_and(|j| j.key.starts_with(&format!("{bvid}:")));
                    if prewarm_affected {
                        st.invalidate_prewarm();
                    }
                    if let Some(ref mut cur) = st.current {
                        if cur.track.bvid == bvid {
                            let updated = if reload_effective || cid == 0 {
                                shared
                                    .runtime
                                    .block_on(
                                        shared
                                            .resolver
                                            .load_clip(cur.track.bvid.clone(), cur.track.cid),
                                    )
                                    .ok()
                                    .flatten()
                                    .map(normalize_clip_segments)
                                    .unwrap_or_default()
                            } else if cur.track.cid == cid {
                                normalize_clip_segments(segments)
                            } else {
                                continue;
                            };
                            cur.track.clip_segments = updated.clone();
                            st.queue
                                .update_track_clips(&cur.track.bvid, cur.track.cid, &updated);
                            let pos = shared.position_ms.load(Ordering::Relaxed);
                            let buf = shared.buffered_ms.load(Ordering::Relaxed);
                            let dur = shared.duration_ms.load(Ordering::Relaxed);
                            shared.publish_state(st.make_snapshot(
                                st.playback_state,
                                pos,
                                buf,
                                dur,
                                None,
                                None,
                            ));
                        }
                    } else if let Some(ref mut rt) = st.restored_track {
                        if rt.track.bvid == bvid {
                            let updated = if reload_effective || cid == 0 {
                                shared
                                    .runtime
                                    .block_on(
                                        shared
                                            .resolver
                                            .load_clip(rt.track.bvid.clone(), rt.track.cid),
                                    )
                                    .ok()
                                    .flatten()
                                    .map(normalize_clip_segments)
                                    .unwrap_or_default()
                            } else if rt.track.cid == cid {
                                normalize_clip_segments(segments)
                            } else {
                                continue;
                            };
                            rt.track.clip_segments = updated.clone();
                            st.queue
                                .update_track_clips(&rt.track.bvid, rt.track.cid, &updated);
                            if !updated.is_empty() {
                                rt.position_ms =
                                    match evaluate_clip_position(rt.position_ms, &updated) {
                                        ClipAction::Continue => rt.position_ms,
                                        ClipAction::JumpTo(next_start) => next_start,
                                        ClipAction::EndTrack => {
                                            first_clip_start_ms(&rt.track, rt.duration_ms, false)
                                        }
                                    };
                                st.base_pos_ms = rt.position_ms;
                            }
                            let pos = rt.position_ms;
                            let dur = rt.duration_ms;
                            shared.publish_state(st.make_snapshot(
                                st.playback_state,
                                pos,
                                0,
                                dur,
                                None,
                                None,
                            ));
                        }
                    }
                }
                AudioCommand::SetClipBypass {
                    bypass,
                    target_bvid,
                    target_cid,
                } => {
                    if !bypass {
                        st.clip_bypass_target = None;
                    } else if let Some(bvid) = target_bvid {
                        st.clip_bypass_target = Some(ClipBypassTarget {
                            bvid,
                            cid: target_cid.unwrap_or(0),
                        });
                    } else if let Some(ref cur) = st.current {
                        st.clip_bypass_target = Some(ClipBypassTarget {
                            bvid: cur.track.bvid.clone(),
                            cid: cur.track.cid,
                        });
                    }
                }
                AudioCommand::Stop => {
                    st.practice = None;
                    coalesced_seek = None;
                    st.cancel_pending_load();
                    st.invalidate_prewarm();
                    st.consecutive_skip_errors = 0;
                    st.midstream_recovery_attempts = 0;
                    st.last_failed = None;
                    st.playback_state = PlaybackState::Idle;
                    st.current = None;
                    st.restored_track = None;
                    st.active_crossfade = None;
                    st.clip_bypass_target = None;
                    st.waiting_eof_drain = false;
                    st.pending_samples.clear();
                    st.pending_cursor = 0;
                    st.track_started_emitted = false;
                    st.fft.reset();
                    if let Ok(mut g) = shared.spectrum.lock() {
                        g.fill(0.0);
                    }
                    if let Some(ref out) = st.output {
                        out.flags.is_playing.store(false, Ordering::Release);
                        st.current_gen = out.flags.flush_generation();
                    }
                    shared.publish_state(st.make_snapshot(
                        PlaybackState::Idle,
                        0,
                        0,
                        0,
                        None,
                        None,
                    ));
                }
            }
        }

        if let Some(deadline) = sleep_deadline {
            let gain = practice::fade(deadline, Instant::now());
            if gain == 0.0 {
                sleep_deadline = None;
                st.pause(&shared);
                st.master_dsp.set_volume(st.settings.volume);
            } else if gain < 1.0 {
                st.master_dsp.set_volume(st.settings.volume * gain);
            }
        }
        if let Some(range) = st.practice {
            let pos = coalesced_seek.unwrap_or_else(|| shared.position_ms.load(Ordering::Relaxed));
            if pos < range.start || pos >= range.end {
                coalesced_seek = Some(range.start);
            }
        }

        // 1b. Apply the single coalesced Seek command (A01).
        if let Some(ms) = coalesced_seek {
            if let Some(ref mut pl) = st.pending_load {
                pl.start_ms = ms;
                st.seek_pause = Some(pl.pause_after_load);
                let track = pl.track.clone();
                shared.publish_state(st.make_target_snapshot(
                    PlaybackState::Buffering,
                    &track,
                    ms,
                    None,
                    None,
                ));
            } else if let (None, Some(rt)) = (&st.current, st.restored_track.as_mut()) {
                let dur_ms = rt.duration_ms;
                let target_ms = seek_target(
                    &rt.track,
                    ms,
                    dur_ms,
                    is_clip_bypassed_for(st.clip_bypass_target.as_ref(), &rt.track),
                );
                rt.position_ms = target_ms;
                st.base_pos_ms = target_ms;
                shared.position_ms.store(target_ms, Ordering::Relaxed);
                shared.publish_state(st.make_snapshot(
                    st.playback_state,
                    target_ms,
                    0,
                    dur_ms,
                    None,
                    None,
                ));
            } else if let Some(cur) = &st.current {
                let dur = shared.duration_ms.load(Ordering::Relaxed);
                let buf = shared.buffered_ms.load(Ordering::Relaxed);
                let target_ms = seek_target(
                    &cur.track,
                    ms,
                    dur,
                    is_clip_bypassed_for(st.clip_bypass_target.as_ref(), &cur.track),
                );
                let paused = st.playback_state == PlaybackState::Paused;
                if let Some(out) = &st.output {
                    out.flags.is_playing.store(false, Ordering::Release);
                    st.current_gen = out.flags.flush_generation();
                }
                shared.publish_state(st.make_snapshot(
                    PlaybackState::Buffering,
                    target_ms,
                    buf,
                    dur,
                    None,
                    None,
                ));
                let cur = st.current.as_mut().unwrap();
                if let Err(err) = cur.decoder.seek_ms(target_ms) {
                    // A failed demuxer seek may have consumed bytes or invalidated its reader.
                    // Reopen once on the cancellable loader. Never continue at the old position.
                    warn!("seek to {target_ms} failed; reopening stream: {err}");
                    let track = cur.track.clone();
                    let pref = st.quality_pref;
                    st.request_load_internal(&shared, track, target_ms, pref, false, true, true);
                    st.seek_pause = Some(paused);
                    if let Some(pl) = &mut st.pending_load {
                        pl.pause_after_load = paused;
                    }
                } else {
                    st.base_pos_ms = target_ms;
                    st.pending_samples.clear();
                    st.pending_cursor = 0;
                    st.waiting_eof_drain = false;
                    st.active_crossfade = None;
                    if let Some(ref mut d) = st.track_dsp {
                        d.reset_state();
                    }
                    st.fft.reset();
                    if let Ok(mut g) = shared.spectrum.lock() {
                        g.fill(0.0);
                    }
                    if let Some(out) = &st.output {
                        out.flags.is_playing.store(
                            st.playback_state == PlaybackState::Playing,
                            Ordering::Release,
                        );
                    }
                    shared.publish_state(st.make_snapshot(
                        st.playback_state,
                        target_ms,
                        buf,
                        dur,
                        None,
                        None,
                    ));
                }
            }
        }

        // 2. Collect finished cancellable async track load (verify `load_seq` so only latest wins!).
        if st
            .pending_load
            .as_ref()
            .is_some_and(|pl| pl.started.elapsed() >= Duration::from_secs(25))
        {
            if let Some(pl) = st.pending_load.take() {
                pl.cancel.cancel();
                st.handle_playback_failure(
                    &shared,
                    pl.track,
                    pl.start_ms,
                    SonoraError::Network("音频加载超时，请重试或切换曲目".into()),
                );
            }
        }
        let finished_load = if let Some(ref mut pl) = st.pending_load {
            match pl.rx.try_recv() {
                Ok(msg) => Some(msg),
                Err(mpsc::error::TryRecvError::Empty) => None,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    Some((pl.seq, Err(SonoraError::Audio("load task aborted".into()))))
                }
            }
        } else {
            None
        };

        if let Some((seq, res)) = finished_load {
            if let Some(pl) = st.pending_load.take() {
                if seq != st.load_seq || pl.cancel.is_cancelled() {
                    // Stale/superseded load: drop PreparedTrack (cancels its prefetch) and emit nothing.
                    drop(res);
                } else {
                    match res {
                        Ok(mut prep) => {
                            // Only the winning parent selection may add sibling parts.
                            if pl.expand_parent && prep.parts.len() > 1 {
                                for part in prep.parts.drain(1..).rev() {
                                    st.queue.insert_next(PlayableTrack {
                                        cid: part.cid,
                                        part_title: Some(part.part_title),
                                        duration_sec: part.duration_sec,
                                        clip_segments: Vec::new(),
                                        ..pl.track.clone()
                                    });
                                }
                            }
                            st.start_prepared(
                                &shared,
                                prep,
                                pl.start_ms,
                                pl.pause_after_load,
                                pl.is_recovery,
                            );
                        }
                        Err(e) => {
                            st.handle_playback_failure(&shared, pl.track, pl.start_ms, e);
                        }
                    }
                }
            }
        }

        // 2b. Collect finished background gapless prewarm result, verifying mode & quality still match (A05).
        if let Some(ref mut job) = st.prewarm_job {
            match job.rx.try_recv() {
                Ok(res) => {
                    let expected_next_key = st
                        .queue
                        .peek_next()
                        .map(|t| format!("{}:{}", t.bvid, t.cid));
                    let still_valid = !job.cancel.is_cancelled()
                        && st.playback_state == PlaybackState::Playing
                        && job.quality_pref == st.quality_pref
                        && expected_next_key.as_deref() == Some(job.key.as_str());
                    if still_valid {
                        match res {
                            Ok(p) => {
                                info!("gapless prewarm ready: {}", p.track.bvid);
                                st.preloaded = Some(p);
                            }
                            Err(e) => {
                                last_prewarm_failure = Some(Instant::now());
                                warn!("gapless prewarm failed: {e}");
                            }
                        }
                    } else {
                        drop(res);
                    }
                    st.prewarm_job = None;
                }
                Err(mpsc::error::TryRecvError::Empty) => {}
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    st.prewarm_job = None;
                }
            }
        }

        // 3. When playing, push decoded DSP frames into lock-free ring buffer.
        if st.playback_state != PlaybackState::Playing {
            last_progress.2 = Instant::now();
        }
        if st.playback_state == PlaybackState::Playing {
            let Some(out_sr) = st.output.as_ref().map(|o| o.sample_rate) else {
                // Defensive guard: never remain in Playing without a live output stream (A03).
                st.handle_device_disconnected(&shared, "音频输出设备不可用".into());
                continue;
            };
            if let Some(flags) = st.output.as_ref().map(|o| o.flags.clone()) {
                shared.underrun_count.store(
                    flags.underrun_events.load(Ordering::Relaxed),
                    Ordering::Relaxed,
                );
                let missed = flags.underrun_count.load(Ordering::Relaxed);
                shared.underrun_ms.store(
                    missed.saturating_mul(1000) / u64::from(out_sr.max(1)),
                    Ordering::Relaxed,
                );
                let played = flags.played_frames.load(Ordering::Relaxed);
                if last_progress.0 != st.current_gen || last_progress.1 != played {
                    last_progress = (st.current_gen, played, Instant::now());
                } else if last_progress.2.elapsed() >= Duration::from_secs(3)
                    && st.output.as_ref().is_some_and(|o| o.producer.slots() == 0)
                {
                    // A full PCM ring with no consumption indicates a stalled
                    // output callback, not an empty network buffer.
                    st.handle_device_disconnected(
                        &shared,
                        "音频设备停止响应，已暂停；点击继续以重新打开设备".into(),
                    );
                    continue;
                }
                let live_pos = st.base_pos_ms
                    + (flags.track_frames() as u128 * 1000 / out_sr.max(1) as u128) as u64;
                let dur = shared.duration_ms.load(Ordering::Relaxed);
                if dur > 0 {
                    shared
                        .position_ms
                        .store(live_pos.min(dur), Ordering::Relaxed);
                } else {
                    shared.position_ms.store(live_pos, Ordering::Relaxed);
                    shared.buffered_ms.store(0, Ordering::Relaxed);
                }

                if let Some(ref cur) = st.current {
                    let b_bytes = cur.buffered_bytes.load(Ordering::Relaxed);
                    if cur.total_bytes > 0 && dur > 0 {
                        let b_ms = (b_bytes as u128 * dur as u128 / cur.total_bytes as u128) as u64;
                        shared.buffered_ms.store(b_ms.min(dur), Ordering::Relaxed);
                    }

                    // 15s Gapless prewarm trigger using the EXACT same PrepareContext as normal loads!
                    let bypass_active =
                        is_clip_bypassed_for(st.clip_bypass_target.as_ref(), &cur.track);
                    let effective_end_ms = if !bypass_active {
                        cur.track
                            .clip_segments
                            .last()
                            .map(|s| s.end_ms.min(dur.max(s.end_ms)))
                            .unwrap_or(dur)
                    } else {
                        dur
                    };
                    let remaining_ms = effective_end_ms.saturating_sub(live_pos);
                    if st.practice.is_none() && effective_end_ms > 0 && remaining_ms <= 15_000 {
                        if let Some(next_track) = st.queue.peek_next() {
                            let key = format!("{}:{}", next_track.bvid, next_track.cid);
                            let pref = st.quality_pref;
                            let already_ready = st
                                .preloaded
                                .as_ref()
                                .is_some_and(|p| p.matches_selection(&next_track, pref));
                            let already_running = st
                                .prewarm_job
                                .as_ref()
                                .is_some_and(|j| j.key == key && j.quality_pref == pref);
                            if !already_ready
                                && !already_running
                                && last_prewarm_failure
                                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(3))
                            {
                                let (tx, rx) = mpsc::unbounded_channel();
                                let cancel = CancellationToken::new();
                                let cancel_bg = cancel.clone();
                                let ctx = shared.prepare_context(st.settings.loudness_mode);
                                thread::spawn(move || {
                                    let _ =
                                        tx.send(ctx.prepare(next_track, pref, false, cancel_bg));
                                });
                                st.prewarm_job = Some(PrewarmJob {
                                    key,
                                    quality_pref: pref,
                                    cancel,
                                    rx,
                                });
                            }
                        }
                    }
                }
            }

            // Enforce active clip segments before decoding/flushing next frames.
            let mut clip_triggered_end = false;
            if let Some(ref mut cur) = st.current {
                let bypass_active =
                    is_clip_bypassed_for(st.clip_bypass_target.as_ref(), &cur.track);
                if !bypass_active && !cur.track.clip_segments.is_empty() {
                    let live_pos = shared.position_ms.load(Ordering::Relaxed);
                    if st.practice.is_some_and(|r| live_pos >= r.end) {
                        continue;
                    }
                    match evaluate_clip_position(live_pos, &cur.track.clip_segments) {
                        ClipAction::Continue => {}
                        ClipAction::JumpTo(target_ms) => {
                            if let Err(err) = cur.decoder.seek_ms(target_ms) {
                                let track = cur.track.clone();
                                st.handle_playback_failure(&shared, track, target_ms, err);
                                continue;
                            } else {
                                st.base_pos_ms = target_ms;
                                st.pending_samples.clear();
                                st.pending_cursor = 0;
                                st.waiting_eof_drain = false;
                                st.active_crossfade = None;
                                if let Some(ref mut d) = st.track_dsp {
                                    d.reset_state();
                                }
                                st.fft.reset();
                                if let Some(ref out) = st.output {
                                    st.current_gen = out.flags.flush_generation();
                                }
                                shared.position_ms.store(target_ms, Ordering::Relaxed);
                            }
                        }
                        ClipAction::EndTrack => {
                            if let Some(ref mut xf) = st.active_crossfade {
                                xf.outgoing_eof = true;
                            } else {
                                clip_triggered_end = true;
                            }
                        }
                    }
                }
            }

            if clip_triggered_end {
                if let Some(next_track) = st.queue.advance_next(false) {
                    shared.publish_queue_state(&st.queue);
                    let pref = st.quality_pref;
                    st.request_load(&shared, next_track, 0, pref, true);
                } else {
                    st.playback_state = PlaybackState::Idle;
                    if let Some(ref out) = st.output {
                        out.flags.is_playing.store(false, Ordering::Release);
                    }
                    shared.publish_state(st.make_snapshot(
                        PlaybackState::Idle,
                        0,
                        0,
                        shared.duration_ms.load(Ordering::Relaxed),
                        None,
                        None,
                    ));
                }
                continue;
            }

            // Flush any leftover processed samples into rtrb ring buffer as complete tagged stereo frames.
            let mut pushed_any_frame = false;
            if let Some(ref mut out) = st.output {
                while st.pending_cursor + 1 < st.pending_samples.len() && out.producer.slots() >= 1
                {
                    let _ = out.producer.push(TaggedStereoFrame {
                        l: st.pending_samples[st.pending_cursor],
                        r: st.pending_samples[st.pending_cursor + 1],
                        generation: st.current_gen,
                    });
                    st.pending_cursor += 2;
                    pushed_any_frame = true;
                }
            }
            if pushed_any_frame && !st.track_started_emitted {
                if let Some(ref cur) = st.current {
                    st.track_started_emitted = true;
                    let _ = shared
                        .events_tx
                        .send(EngineEvent::TrackStarted(cur.track.clone()));
                }
            }

            if st.output.is_some() {
                if st.pending_cursor + 1 >= st.pending_samples.len() {
                    st.pending_samples.clear();
                    st.pending_cursor = 0;

                    if st.waiting_eof_drain {
                        if let Some(flags) = st.output.as_ref().map(|o| o.flags.clone()) {
                            flags.draining_eof.store(true, Ordering::Release);
                            if !flags.eof_drained.load(Ordering::Acquire) {
                                thread::sleep(Duration::from_millis(6));
                                continue;
                            }
                        }
                        st.waiting_eof_drain = false;
                        st.persist_track_loudness_if_clean(&shared);
                        if let Some(next_track) = st.queue.advance_next(false) {
                            shared.publish_queue_state(&st.queue);
                            let pref = st.quality_pref;
                            st.request_load(&shared, next_track, 0, pref, true);
                        } else {
                            st.playback_state = PlaybackState::Idle;
                            if let Some(ref out) = st.output {
                                out.flags.is_playing.store(false, Ordering::Release);
                            }
                            shared.publish_state(st.make_snapshot(
                                PlaybackState::Idle,
                                0,
                                0,
                                shared.duration_ms.load(Ordering::Relaxed),
                                None,
                                None,
                            ));
                        }
                        continue;
                    }

                    let mut reached_eof = false;
                    let mut midstream_err: Option<SonoraError> = None;
                    let mut completed_crossfade: Option<ActiveCrossfade> = None;

                    if st.practice.is_none()
                        && st.active_crossfade.is_none()
                        && st.settings.crossfade_secs >= 0.2
                    {
                        if let Some(ref cur) = st.current {
                            let dur = shared.duration_ms.load(Ordering::Relaxed);
                            let pos = shared.position_ms.load(Ordering::Relaxed);
                            let bypass_active =
                                is_clip_bypassed_for(st.clip_bypass_target.as_ref(), &cur.track);
                            let effective_start =
                                first_clip_start_ms(&cur.track, dur, bypass_active);
                            let effective_end = if !bypass_active {
                                cur.track
                                    .clip_segments
                                    .last()
                                    .map(|s| s.end_ms.min(dur.max(s.end_ms)))
                                    .unwrap_or(dur)
                            } else {
                                dur
                            };
                            let effective_len = effective_end.saturating_sub(effective_start);
                            let remaining_ms = effective_end.saturating_sub(pos);
                            let max_xf_ms = effective_len * 2 / 5;
                            let wanted_xf_ms =
                                ((st.settings.crossfade_secs * 1000.0) as u64).min(max_xf_ms);

                            if wanted_xf_ms >= 200
                                && remaining_ms > 0
                                && remaining_ms <= wanted_xf_ms
                            {
                                let matches_next = st
                                    .queue
                                    .peek_next()
                                    .and_then(|nt| {
                                        st.preloaded
                                            .as_ref()
                                            .map(|p| p.matches_selection(&nt, st.quality_pref))
                                    })
                                    .unwrap_or(false);
                                if matches_next {
                                    if let Some(mut next_p) = st.preloaded.take() {
                                        let next_dur = resolve_track_duration_ms(&next_p);
                                        let next_start_ms =
                                            first_clip_start_ms(&next_p.track, next_dur, false);
                                        if next_start_ms > 0 {
                                            if let Err(e) = next_p.decoder.seek_ms(next_start_ms) {
                                                warn!("crossfade incoming seek to {next_start_ms}ms failed: {e}");
                                            }
                                        }
                                        let mut next_dsp = TrackDsp::new_with_loudness(
                                            next_p.decoder.sample_rate(),
                                            out_sr,
                                            st.settings.eq.clone(),
                                            st.loudness_config(),
                                            next_p.cached_loudness,
                                        );
                                        if next_start_ms > 0 {
                                            next_dsp.mark_measurement_dirty();
                                        }
                                        let actual_xf_secs =
                                            (remaining_ms as f32 / 1000.0).max(0.2);
                                        st.active_crossfade = Some(ActiveCrossfade {
                                            next: next_p,
                                            next_dsp,
                                            next_start_ms,
                                            mixer: CrossfadeMixer::new(out_sr, actual_xf_secs),
                                            outgoing_eof: false,
                                            incoming_eof: false,
                                            next_raw_buf: Vec::with_capacity(8192),
                                            next_proc_buf: Vec::with_capacity(8192),
                                        });
                                    }
                                }
                            }
                        }
                    }

                    if let (Some(ref mut cur), Some(ref mut d)) =
                        (&mut st.current, &mut st.track_dsp)
                    {
                        if let Some(ref mut xf) = st.active_crossfade {
                            while xf.mixer.outgoing_queued_frames() < 1024 && !xf.outgoing_eof {
                                match cur.decoder.decode_stereo_f32(&mut raw_buf) {
                                    Ok(DecodeStatus::Frames(_)) => {
                                        d.process_track(&raw_buf, &mut processed_buf);
                                        xf.mixer.push_outgoing(&processed_buf);
                                    }
                                    Ok(DecodeStatus::Eof) => {
                                        d.flush_eof(&mut processed_buf);
                                        xf.mixer.push_outgoing(&processed_buf);
                                        xf.outgoing_eof = true;
                                    }
                                    Err(e) => {
                                        warn!("crossfade outgoing decode error: {e}");
                                        xf.outgoing_eof = true;
                                    }
                                }
                            }
                            while xf.mixer.incoming_queued_frames() < 1024 && !xf.incoming_eof {
                                match xf.next.decoder.decode_stereo_f32(&mut xf.next_raw_buf) {
                                    Ok(DecodeStatus::Frames(_)) => {
                                        xf.next_dsp
                                            .process_track(&xf.next_raw_buf, &mut xf.next_proc_buf);
                                        xf.mixer.push_incoming(&xf.next_proc_buf);
                                    }
                                    Ok(DecodeStatus::Eof) => {
                                        xf.next_dsp.flush_eof(&mut xf.next_proc_buf);
                                        xf.mixer.push_incoming(&xf.next_proc_buf);
                                        xf.incoming_eof = true;
                                    }
                                    Err(e) => {
                                        warn!("crossfade incoming decode error: {e}");
                                        xf.incoming_eof = true;
                                    }
                                }
                            }
                            let done = xf.mixer.drain_mixed(
                                xf.outgoing_eof,
                                xf.incoming_eof,
                                &mut mixed_buf,
                            );
                            if !mixed_buf.is_empty() {
                                st.master_dsp.process_master(&mut mixed_buf);
                                if shared.ui_visible.load(Ordering::Relaxed)
                                    && shared.spectrum_subscribed.load(Ordering::Relaxed)
                                {
                                    let bands = st.fft.push_stereo(&mixed_buf);
                                    if let Ok(mut g) = shared.spectrum.lock() {
                                        *g = bands;
                                    }
                                }
                                st.pending_samples.extend_from_slice(&mixed_buf);
                            }
                            if done {
                                completed_crossfade = st.active_crossfade.take();
                            }
                        } else {
                            match cur.decoder.decode_stereo_f32(&mut raw_buf) {
                                Ok(DecodeStatus::Frames(_)) => {
                                    if st.midstream_recovery_attempts > 0 {
                                        let live_pos = shared.position_ms.load(Ordering::Relaxed);
                                        if live_pos
                                            >= st.midstream_recovery_pos_ms.saturating_add(3_000)
                                        {
                                            st.midstream_recovery_attempts = 0;
                                        }
                                    }
                                    d.process_track(&raw_buf, &mut processed_buf);
                                    st.master_dsp.process_master(&mut processed_buf);
                                    if shared.ui_visible.load(Ordering::Relaxed)
                                        && shared.spectrum_subscribed.load(Ordering::Relaxed)
                                        && !processed_buf.is_empty()
                                    {
                                        let bands = st.fft.push_stereo(&processed_buf);
                                        if let Ok(mut g) = shared.spectrum.lock() {
                                            *g = bands;
                                        }
                                    }
                                    st.pending_samples.extend_from_slice(&processed_buf);
                                }
                                Ok(DecodeStatus::Eof) => {
                                    d.flush_eof(&mut processed_buf);
                                    if !processed_buf.is_empty() {
                                        st.master_dsp.process_master(&mut processed_buf);
                                        st.pending_samples.extend_from_slice(&processed_buf);
                                    }
                                    reached_eof = true;
                                }
                                Err(e) => {
                                    // Distinct from clean EOF: capture for mid-stream resume / downgrade / error (A02).
                                    midstream_err = Some(e);
                                }
                            }
                        }
                    }

                    if let Some(err) = midstream_err {
                        let resume_pos_ms = shared.position_ms.load(Ordering::Relaxed);
                        let kind = err.playback_error_kind();
                        if let Some(cur_track) = st.current.take().map(|p| p.track.clone()) {
                            if st.midstream_recovery_attempts < 2 {
                                st.midstream_recovery_attempts += 1;
                                let recovery_pref = if st.midstream_recovery_attempts >= 2 {
                                    downgrade_one_tier(st.quality_pref)
                                } else {
                                    st.quality_pref
                                };
                                let ignore_cache = st.midstream_recovery_attempts >= 2
                                    || kind == PlaybackErrorKind::DecodeCorrupted;
                                warn!(
                                    "mid-stream {:?} error on {} at {}ms (attempt {}); attempting resume/downgrade with {:?}: {err}",
                                    kind, cur_track.bvid, resume_pos_ms, st.midstream_recovery_attempts, recovery_pref
                                );
                                st.request_load_internal(
                                    &shared,
                                    cur_track,
                                    resume_pos_ms,
                                    recovery_pref,
                                    false,
                                    true,
                                    ignore_cache,
                                );
                            } else {
                                st.handle_playback_failure(&shared, cur_track, resume_pos_ms, err);
                            }
                        }
                        continue;
                    }

                    if let Some(mut xf) = completed_crossfade {
                        st.persist_track_loudness_if_clean(&shared);
                        let _ = st.queue.advance_next(false);
                        shared.publish_queue_state(&st.queue);
                        // The mixer works ahead of the device. Count the ring and the
                        // final mixed block, excluding the incoming-only remainder.
                        if let Some(out) = &st.output {
                            let queued = out.producer.buffer().capacity() - out.producer.slots()
                                + (st.pending_samples.len() - st.pending_cursor) / 2;
                            out.flags.start_mixed_track(
                                queued as u64,
                                xf.mixer.incoming_consumed_frames(),
                            );
                        }
                        let mut rem = xf.mixer.take_incoming_remainder();
                        if !rem.is_empty() {
                            st.master_dsp.process_master(&mut rem);
                            st.pending_samples.extend_from_slice(&rem);
                        }
                        st.base_pos_ms = xf.next_start_ms;
                        let handoff_pos_ms =
                            st.base_pos_ms
                                .saturating_add(st.output.as_ref().map_or(0, |out| {
                                    out.flags.track_frames() * 1000 / u64::from(out_sr.max(1))
                                }));
                        let next_dur_ms = resolve_track_duration_ms(&xf.next);
                        if !is_clip_bypassed_for(st.clip_bypass_target.as_ref(), &xf.next.track) {
                            st.clip_bypass_target = None;
                        }
                        st.track_dsp = Some(xf.next_dsp);
                        st.invalidate_prewarm();
                        if let Some(ref out) = st.output {
                            out.flags.is_playing.store(true, Ordering::Release);
                        }
                        if xf.next.quality.is_fallback {
                            let _ = shared.events_tx.send(EngineEvent::QualityFallback {
                                track_key: format!("{}:{}", xf.next.track.bvid, xf.next.track.cid),
                                codec_label: xf.next.quality.codec_label.clone(),
                            });
                        }
                        let started_track = xf.next.track.clone();
                        st.record_consumption(&shared, true);
                        st.current = Some(xf.next);
                        st.track_started_emitted = true;
                        let snap = st.make_snapshot(
                            PlaybackState::Playing,
                            handoff_pos_ms,
                            handoff_pos_ms,
                            next_dur_ms,
                            None,
                            None,
                        );
                        shared.publish_state(snap);
                        let _ = shared
                            .events_tx
                            .send(EngineEvent::TrackStarted(started_track));
                        continue;
                    }

                    if reached_eof {
                        st.waiting_eof_drain = true;
                        if st.pending_samples.is_empty() {
                            if let Some(ref out) = st.output {
                                out.flags.draining_eof.store(true, Ordering::Release);
                            }
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(6));
                }
            } else {
                thread::sleep(Duration::from_millis(20));
            }
        } else {
            thread::sleep(Duration::from_millis(12));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    #[ignore = "requires FFmpeg to synthesize a frequency-coded DASH stream"]
    fn fragmented_aac_seek_decodes_the_requested_frequency() {
        let generated = std::process::Command::new(
            std::env::var_os("FFMPEG").unwrap_or_else(|| "ffmpeg".into()),
        )
        .args([
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "aevalsrc=0.08*sin(2*PI*(200+100*floor(t/5))*t):s=44100:d=70",
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-movflags",
            "+empty_moov+default_base_moof+dash",
            "-frag_duration",
            "2000000",
            "-f",
            "mp4",
            "pipe:1",
        ])
        .output()
        .unwrap();
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        let rt = tokio::runtime::Runtime::new().unwrap();
        let url = rt.block_on(spawn_static_audio_server(generated.stdout));
        let dir = std::env::temp_dir().join(format!("sonora_dash_seek_{}", std::process::id()));
        let context = stream_fixture(&rt, url, dir.clone());
        for pass in 0..2 {
            let mut stream = context
                .prepare(
                    mk_track("BVfixture", 17),
                    AudioQualityPref::HighAac,
                    false,
                    CancellationToken::new(),
                )
                .unwrap();
            for sec in [1, 61, 7, 41, 27, 0, 66, 16] {
                stream.decoder.seek_ms(sec * 1000).unwrap();
                let mut pcm = Vec::new();
                let mut left = Vec::new();
                while left.len() < 13000 {
                    assert!(matches!(
                        stream.decoder.decode_stereo_f32(&mut pcm).unwrap(),
                        DecodeStatus::Frames(_)
                    ));
                    left.extend(pcm.iter().step_by(2).copied());
                }
                // Ignore AAC priming and count positive crossings over 200 ms.
                let hz = left[4096..12917]
                    .windows(2)
                    .filter(|p| p[0] < 0.0 && p[1] >= 0.0)
                    .count()
                    * 5;
                let expected = 200 + 100 * (sec as usize / 5);
                eprintln!("pass={pass} target={sec}s observed={hz}Hz expected={expected}Hz");
                assert!(hz.abs_diff(expected) <= 10);
            }
        }
        drop(context);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "release microbenchmark: local HTTP and simulated device"]
    fn f04_first_sample() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let url = rt.block_on(spawn_static_audio_server(
            crate::decoder::make_test_flac_stream(3, 1),
        ));
        let dir = std::env::temp_dir().join(format!("sonora_first_{}", std::process::id()));
        let context = stream_fixture(&rt, url, dir.clone());
        run_first_sample(context, dir);
    }

    fn stream_fixture(rt: &tokio::runtime::Runtime, url: String, dir: PathBuf) -> PrepareContext {
        std::fs::create_dir_all(&dir).unwrap();
        PrepareContext {
            worker_id: thread::current().id(),
            transport: Arc::default(),
            cache_dir: dir.clone(),
            cache_index: Some(Arc::new(crate::source::tests::MemCacheIndex::new())),
            cache_limit_bytes: 50000000,
            protected_keys: Arc::default(),
            resolver: Arc::new(ScenarioResolver {
                good_url: url,
                corrupt_url: String::new(),
                fail_bvid_once: Arc::default(),
            }),
            http_client: reqwest::Client::builder().no_proxy().build().unwrap(),
            rt: rt.handle().clone(),
            loudness_mode: LoudnessMode::Track,
        }
    }

    fn run_first_sample(context: PrepareContext, dir: PathBuf) {
        let mut factory = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "test".into(),
            name: "test".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]);
        factory.realtime = true;
        let mut output = factory.open(None).unwrap();
        for cid in 1..=20 {
            for mode in ["cold", "disk", "prewarm"] {
                let begin = Instant::now();
                let mut track = context
                    .prepare(
                        mk_track("BV1_BENCH", cid),
                        AudioQualityPref::HighAac,
                        false,
                        CancellationToken::new(),
                    )
                    .unwrap();
                let ready = Instant::now();
                let mut pcm = Vec::new();
                track.decoder.decode_stereo_f32(&mut pcm).unwrap();
                let sample = pcm.as_chunks::<2>().0.iter().find(|v| v[0] != 0.0).unwrap();
                let decoded = Instant::now();
                let prev = output.flags.played_frames.load(Ordering::Acquire);
                output
                    .producer
                    .push(TaggedStereoFrame {
                        l: sample[0],
                        r: sample[1],
                        generation: 1,
                    })
                    .unwrap();
                output.flags.is_playing.store(true, Ordering::Release);
                while prev == output.flags.played_frames.load(Ordering::Acquire) {
                    assert!(decoded.elapsed() < Duration::from_secs(1));
                    thread::sleep(Duration::from_micros(100));
                }
                output.flags.is_playing.store(false, Ordering::Release);
                let end = Instant::now();
                let start = if mode == "prewarm" { ready } else { begin };
                eprintln!(
                    "{} {} {} {mode}",
                    (decoded - ready).as_micros(),
                    (end - decoded).as_micros(),
                    (end - start).as_micros()
                );
            }
        }
        drop(output);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn f04_large_queue_reorders_keep_identity() {
        let mut queue = PlaybackQueue::default();
        queue.replace((0..10_000).map(|id| mk_track("BV1_TEST", id)).collect(), 0);
        let mut timings = Vec::new();
        for _ in 0..20 {
            let start = Instant::now();
            assert!(queue.move_item(0, 9999));
            let current = queue.jump_to_item(9999).unwrap();
            timings.push(start.elapsed().as_micros());
            assert_eq!(current.cid, 0);
            assert!(queue.move_item(9999, 0));
        }
        timings.sort_unstable();
        eprintln!("10k move+jump us median={} p95={}", timings[9], timings[18]);
    }

    fn mk_track(bvid: &str, cid: i64) -> PlayableTrack {
        PlayableTrack {
            bvid: bvid.into(),
            aid: cid,
            cid,
            title: format!("Track {bvid}"),
            part_title: None,
            owner_name: "UP".into(),
            cover_url: String::new(),
            cover_hash: None,
            duration_sec: 120,
            clip_segments: vec![],
        }
    }

    #[test]
    fn clip_position_state_machine_handles_all_cases() {
        assert_eq!(evaluate_clip_position(5_000, &[]), ClipAction::Continue);

        let segs = vec![
            TrackClipSegment {
                start_ms: 10_000,
                end_ms: 30_000,
            },
            TrackClipSegment {
                start_ms: 50_000,
                end_ms: 80_000,
            },
        ];
        assert_eq!(evaluate_clip_position(0, &segs), ClipAction::JumpTo(10_000));
        assert_eq!(
            evaluate_clip_position(9_999, &segs),
            ClipAction::JumpTo(10_000)
        );
        assert_eq!(evaluate_clip_position(10_000, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(29_999, &segs), ClipAction::Continue);
        assert_eq!(
            evaluate_clip_position(30_000, &segs),
            ClipAction::JumpTo(50_000)
        );
        assert_eq!(
            evaluate_clip_position(45_000, &segs),
            ClipAction::JumpTo(50_000)
        );
        assert_eq!(evaluate_clip_position(50_000, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(79_999, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(80_000, &segs), ClipAction::EndTrack);
        assert_eq!(evaluate_clip_position(120_000, &segs), ClipAction::EndTrack);
    }

    #[test]
    fn clip_bypass_isolates_playing_part_from_other_parts_and_videos() {
        let p1 = mk_track("BV1ISO", 101);
        let p2 = mk_track("BV1ISO", 102);
        let other = mk_track("BV2OTHER", 201);

        let target_p2 = ClipBypassTarget {
            bvid: "BV1ISO".into(),
            cid: 102,
        };
        assert!(!is_clip_bypassed_for(Some(&target_p2), &p1));
        assert!(is_clip_bypassed_for(Some(&target_p2), &p2));
        assert!(!is_clip_bypassed_for(Some(&target_p2), &other));

        let target_default = ClipBypassTarget {
            bvid: "BV1ISO".into(),
            cid: 0,
        };
        assert!(is_clip_bypassed_for(Some(&target_default), &p1));
        assert!(is_clip_bypassed_for(Some(&target_default), &p2));
        assert!(!is_clip_bypassed_for(Some(&target_default), &other));
    }

    struct SlowErrorResolver {
        delay_ms: u64,
        resolved_bvids: Arc<Mutex<Vec<String>>>,
    }

    impl StreamResolver for SlowErrorResolver {
        fn resolve(
            &self,
            bvid: String,
            _cid: i64,
            _pref: AudioQualityPref,
        ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>
        {
            let delay = self.delay_ms;
            let log = self.resolved_bvids.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                log.lock().unwrap().push(bvid.clone());
                Err(SonoraError::Network(format!("simulated error for {bvid}")))
            })
        }
    }

    // Network and resolver scenarios need a consuming output even on headless
    // Windows runners. Exercise the real decoder, DSP and playback state machine.
    fn test_engine(cache: PathBuf, resolver: Arc<dyn StreamResolver>) -> AudioEngine {
        let output = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "test-output".into(),
            name: "test-output".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]);
        AudioEngine::new_with_backends(
            cache,
            None,
            Arc::new(output),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        )
    }

    #[tokio::test]
    async fn a01_rapid_abc_cancels_stale_loads_and_attributes_error_to_final_target() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let resolver = Arc::new(SlowErrorResolver {
            delay_ms: 80,
            resolved_bvids: log.clone(),
        });
        let engine = test_engine(std::env::temp_dir().join("sonora_a01_test"), resolver);
        let mut rx = engine.subscribe_events();

        // Rapidly click A -> B -> C (with rapid Seek drags in between).
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_A", 1),
                start_ms: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_B", 2),
                start_ms: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_C", 3),
                start_ms: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        // Rapid seek drags while loading C -> coalesced to 12_000ms.
        engine
            .send_command(AudioCommand::Seek(3_000))
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::Seek(8_000))
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::Seek(12_000))
            .await
            .unwrap();

        let mut error_snaps = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(600);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(EngineEvent::SnapshotChanged(s))) if s.state == PlaybackState::Error => {
                    error_snaps.push(s);
                    break;
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }

        // Only the final track C should produce an Error snapshot (exiting Buffering, attributed to C, with coalesced seek pos 12_000)!
        assert_eq!(error_snaps.len(), 1);
        assert_eq!(error_snaps[0].track_key.as_deref(), Some("BV1_C:3"));
        assert_eq!(error_snaps[0].position_ms, 12_000);
        assert!(error_snaps[0]
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("BV1_C"));
        assert_eq!(
            error_snaps[0].error_kind,
            Some(PlaybackErrorKind::NetworkOffline)
        );
    }

    async fn spawn_static_audio_server(bytes: Vec<u8>) -> String {
        spawn_range_server(bytes, None).await
    }

    async fn spawn_range_server(bytes: Vec<u8>, stall: Option<Arc<tokio::sync::Notify>>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(bytes);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let d = data.clone();
                let stall = stall.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = match sock.read(&mut buf).await {
                        Ok(n) if n > 0 => n,
                        _ => return,
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut start = 0u64;
                    let mut end = d.len().saturating_sub(1) as u64;
                    for line in req.lines() {
                        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                        {
                            if let Some((a, b)) = rest.trim().split_once('-') {
                                start = a.parse().unwrap_or(0);
                                end = b.parse().unwrap_or(end);
                            }
                        }
                    }
                    if start > 0 {
                        if let Some(signal) = stall {
                            signal.notify_one();
                            let _ = sock.read(&mut buf).await;
                            return;
                        }
                    }
                    let total = d.len() as u64;
                    let actual_end = end.min(total.saturating_sub(1));
                    let body = &d[start as usize..=actual_end as usize];
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nETag: \"a02-test\"\r\nContent-Range: bytes {start}-{actual_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(body).await;
                });
            }
        });
        format!("http://{addr}/stream.m4s")
    }

    struct ScenarioResolver {
        corrupt_url: String,
        good_url: String,
        fail_bvid_once: Arc<Mutex<HashSet<String>>>,
    }

    impl StreamResolver for ScenarioResolver {
        fn resolve_parts(&self, bvid: String) -> ResolveFuture<Vec<TrackPart>> {
            Box::pin(async move {
                if bvid != "local_multi" {
                    return Ok(Vec::new());
                }
                Ok((1..=2)
                    .map(|page_num| TrackPart {
                        bvid: bvid.clone(),
                        cid: 20 + page_num,
                        page_num,
                        part_title: format!("P{page_num}"),
                        duration_sec: 37,
                    })
                    .collect())
            })
        }

        fn local_file(
            &self,
            id: String,
            _cid: i64,
        ) -> Pin<Box<dyn Future<Output = Option<std::fs::File>> + Send>> {
            let path = self.corrupt_url.clone();
            Box::pin(async move {
                if id.starts_with("local_") || id == "BV1_NOQUAL" {
                    std::fs::File::open(path).ok()
                } else {
                    None
                }
            })
        }
        fn resolve(
            &self,
            bvid: String,
            _cid: i64,
            pref: AudioQualityPref,
        ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>
        {
            let corrupt_url = self.corrupt_url.clone();
            let good_url = self.good_url.clone();
            let fail_once = self.fail_bvid_once.clone();
            Box::pin(async move {
                if bvid == "BV1_AUTH" {
                    return Err(SonoraError::AuthRequired);
                }
                if bvid == "BV1_NOQUAL" {
                    return Err(SonoraError::NotFound("no compatible audio stream".into()));
                }
                if bvid == "BV1_CORRUPT_ALL" {
                    return Ok(ResolvedAudioStream {
                        urls: vec![corrupt_url],
                        quality: AudioQualityInfo {
                            codec_id: 30232,
                            codec_label: "Standard AAC".into(),
                            sample_rate: 48_000,
                            bit_depth: None,
                            bitrate_kbps: 132,
                            cdn_host: "127.0.0.1".into(),
                            is_fallback: false,
                        },
                        mime_type: "audio/mp4".into(),
                        codecs: "mp4a.40.2".into(),
                        duration_ms: 10_000,
                    });
                }
                if bvid == "BV1_DOWNGRADE" {
                    return match pref {
                        AudioQualityPref::AutoMax | AudioQualityPref::LosslessOnlyFallbackHQ => {
                            // High tier serves corrupted stream -> engine MUST downgrade to HighAac!
                            Ok(ResolvedAudioStream {
                                urls: vec![corrupt_url],
                                quality: AudioQualityInfo {
                                    codec_id: 30251,
                                    codec_label: "Hi-Res FLAC".into(),
                                    sample_rate: 96_000,
                                    bit_depth: Some(24),
                                    bitrate_kbps: 3000,
                                    cdn_host: "127.0.0.1".into(),
                                    is_fallback: false,
                                },
                                mime_type: "audio/mp4".into(),
                                codecs: "fLaC".into(),
                                duration_ms: 10_000,
                            })
                        }
                        AudioQualityPref::HighAac | AudioQualityPref::DataSaver => {
                            Ok(ResolvedAudioStream {
                                urls: vec![good_url],
                                quality: AudioQualityInfo {
                                    codec_id: 30280,
                                    codec_label: "HQ AAC".into(),
                                    sample_rate: 44_100,
                                    bit_depth: None,
                                    bitrate_kbps: 192,
                                    cdn_host: "127.0.0.1".into(),
                                    is_fallback: false,
                                },
                                mime_type: "audio/mp4".into(),
                                codecs: "mp4a.40.2".into(),
                                duration_ms: 10_000,
                            })
                        }
                    };
                }
                if bvid == "BV1_FLAKY_RETRY" {
                    let should_fail = fail_once.lock().unwrap().remove(&bvid);
                    if should_fail {
                        return Err(SonoraError::Network("temporary offline".into()));
                    }
                    return Ok(ResolvedAudioStream {
                        urls: vec![good_url],
                        quality: AudioQualityInfo {
                            codec_id: 30280,
                            codec_label: "HQ AAC".into(),
                            sample_rate: 44_100,
                            bit_depth: None,
                            bitrate_kbps: 192,
                            cdn_host: "127.0.0.1".into(),
                            is_fallback: false,
                        },
                        mime_type: "audio/mp4".into(),
                        codecs: "mp4a.40.2".into(),
                        duration_ms: 10_000,
                    });
                }
                if bvid.starts_with("BV1_BAD_") {
                    return Err(SonoraError::Network(format!("network down for {bvid}")));
                }
                Ok(ResolvedAudioStream {
                    urls: vec![if bvid == "BV1_LEAD" || bvid == "BV1_END" {
                        corrupt_url
                    } else {
                        good_url
                    }],
                    quality: AudioQualityInfo {
                        codec_id: 30280,
                        codec_label: "HQ AAC".into(),
                        sample_rate: 44_100,
                        bit_depth: None,
                        bitrate_kbps: 192,
                        cdn_host: "127.0.0.1".into(),
                        is_fallback: false,
                    },
                    mime_type: "audio/mp4".into(),
                    codecs: "mp4a.40.2".into(),
                    duration_ms: 10_000,
                })
            })
        }
    }

    async fn wait_for_snapshot(
        rx: &mut broadcast::Receiver<EngineEvent>,
        pred: impl Fn(&PlaybackSnapshot) -> bool,
        timeout_ms: u64,
    ) -> Option<PlaybackSnapshot> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(EngineEvent::SnapshotChanged(s))) if pred(&s) => return Some(s),
                Ok(Ok(_)) => continue,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Err(_) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => break,
            }
        }
        None
    }

    #[tokio::test]
    async fn resolving_parent_expands_only_the_selected_row() {
        let dir = std::env::temp_dir().join(format!("sonora_parent_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fixture.flac");
        std::fs::write(&file, crate::decoder::make_test_flac_stream(400, 0)).unwrap();
        let resolver = Arc::new(ScenarioResolver {
            good_url: String::new(),
            corrupt_url: file.to_string_lossy().into_owned(),
            fail_bvid_once: Arc::default(),
        });
        let engine = test_engine(dir.clone(), resolver);
        let mut rx = engine.subscribe_events();
        let play = |index| AudioCommand::PlayQueue {
            tracks: vec![mk_track("local_multi", 22), mk_track("local_multi", 0)],
            start_index: index,
            quality_pref: AudioQualityPref::AutoMax,
        };
        assert!(engine.submit(play(2), Some(1), None).is_err());
        engine.submit(play(1), Some(2), None).unwrap();
        let s = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Playing, 3000)
            .await
            .unwrap();
        assert_eq!(s.track_key.as_deref(), Some("local_multi:21"));
        let q = engine.queue_snapshot().await;
        assert_eq!(q.current_index, Some(1));
        assert_eq!(
            q.items.iter().map(|t| t.cid).collect::<Vec<_>>(),
            [22, 21, 22]
        );
        assert_eq!(q.items[1].part_title.as_deref(), Some("P1"));
        engine.submit(play(0), Some(3), None).unwrap();
        let s = wait_for_snapshot(
            &mut rx,
            |s| s.state == PlaybackState::Playing && s.request_id == 3,
            3000,
        )
        .await
        .unwrap();
        assert_eq!(s.track_key.as_deref(), Some("local_multi:22"));
        assert_eq!(engine.queue_snapshot().await.items.len(), 2);
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn paused_seek_failure_reopens_once_then_retries_exact_target() {
        let dir = std::env::temp_dir().join(format!("sonora_seek_retry_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fixture.flac");
        // Valid header, readable opening frames, missing seek destination.
        let bytes = crate::decoder::make_test_flac_stream(500, 20);
        std::fs::write(&file, &bytes[..110_000]).unwrap();
        let resolver = Arc::new(ScenarioResolver {
            good_url: String::new(),
            corrupt_url: file.to_string_lossy().into_owned(),
            fail_bvid_once: Arc::default(),
        });
        let engine = test_engine(dir.clone(), resolver);
        let mut rx = engine.subscribe_events();
        engine
            .send_command(AudioCommand::SetSkipOnError(true))
            .await
            .unwrap();
        engine
            .submit(
                AudioCommand::PlayQueue {
                    tracks: vec![mk_track("local_seek", 1), mk_track("local_other", 1)],
                    start_index: 0,
                    quality_pref: AudioQualityPref::AutoMax,
                },
                Some(10),
                None,
            )
            .unwrap();
        engine.send_command(AudioCommand::Pause).await.unwrap();
        wait_for_snapshot(
            &mut rx,
            |s| s.request_id == 10 && s.state == PlaybackState::Paused,
            3000,
        )
        .await
        .unwrap();
        engine
            .submit(
                AudioCommand::Seek(35_000),
                Some(11),
                Some(("local_seek".into(), 1)),
            )
            .unwrap();
        let failed = wait_for_snapshot(
            &mut rx,
            |s| s.request_id == 11 && s.state == PlaybackState::Error,
            3000,
        )
        .await;
        assert!(failed.is_some(), "unexpected {:?}", engine.snapshot().await);
        let failed = failed.unwrap();
        assert_eq!(failed.position_ms, 35_000);
        assert_eq!(failed.track_key.as_deref(), Some("local_seek:1"));
        assert!(failed.error_message.is_some());
        std::fs::write(&file, bytes).unwrap();
        engine.send_command(AudioCommand::Retry).await.unwrap();
        let retried = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Paused, 3000)
            .await
            .unwrap();
        assert_eq!(retried.position_ms, 35_000);
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn selected_part_and_segment_remain_distinct_in_shuffle() {
        let dir = std::env::temp_dir().join(format!("sonora_seek_queue_{}", std::process::id()));
        let resolver = Arc::new(ScenarioResolver {
            good_url: spawn_static_audio_server(crate::decoder::make_test_flac_stream(400, 40))
                .await,
            corrupt_url: String::new(),
            fail_bvid_once: Arc::default(),
        });
        let engine = test_engine(dir.clone(), resolver);
        let mut rx = engine.subscribe_events();
        let segment = |name: &str, start| PlayableTrack {
            clip_segments: vec![TrackClipSegment {
                start_ms: start,
                end_ms: start + 8000,
            }],
            ..mk_track(name, 18)
        };
        engine
            .send_command(AudioCommand::SetMode(PlayMode::Shuffle))
            .await
            .unwrap();
        engine
            .submit(
                AudioCommand::PlayQueue {
                    tracks: vec![
                        mk_track("BVfixture", 17),
                        mk_track("BVfixture", 18),
                        segment("seg_BVfixture_one", 5000),
                        segment("seg_BVfixture_two", 16000),
                    ],
                    start_index: 1,
                    quality_pref: AudioQualityPref::AutoMax,
                },
                Some(1),
                None,
            )
            .unwrap();
        let first = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Playing, 3000)
            .await
            .unwrap();
        assert_eq!(first.track_key.as_deref(), Some("BVfixture:18"));
        engine
            .submit(
                AudioCommand::JumpQueue(2),
                Some(2),
                Some(("seg_BVfixture_one".into(), 18)),
            )
            .unwrap();
        engine
            .submit(
                AudioCommand::JumpQueue(3),
                Some(3),
                Some(("seg_BVfixture_two".into(), 18)),
            )
            .unwrap();
        engine
            .submit(
                AudioCommand::Seek(18500),
                Some(4),
                Some(("seg_BVfixture_two".into(), 18)),
            )
            .unwrap();
        let final_snap = wait_for_snapshot(
            &mut rx,
            |s| s.state == PlaybackState::Playing && s.request_id == 4,
            3000,
        )
        .await
        .unwrap();
        assert_eq!(
            final_snap.track_key.as_deref(),
            Some("seg_BVfixture_two:18")
        );
        assert_eq!(final_snap.position_ms, 18500);
        // A delayed click from an older queue and an old drag must not affect the new track.
        engine
            .submit(
                AudioCommand::JumpQueue(0),
                Some(5),
                Some(("BVfixture".into(), 18)),
            )
            .unwrap();
        engine
            .submit(
                AudioCommand::Seek(0),
                Some(6),
                Some(("seg_BVfixture_one".into(), 18)),
            )
            .unwrap();
        let kept = wait_for_snapshot(&mut rx, |s| s.request_id == 6, 3000)
            .await
            .unwrap();
        assert_eq!(kept.track_key, final_snap.track_key);
        assert!(kept.position_ms >= 18500);
        let queue = engine.queue_snapshot().await;
        assert_eq!(queue.mode, PlayMode::Shuffle);
        assert_eq!(queue.current_index, Some(3));
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn s04_file_remote_and_offline_fallback() {
        let dir = std::env::temp_dir().join(format!("sonora_s04_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.flac");
        let bytes = crate::decoder::make_test_flac_stream(40, 1);
        std::fs::write(&file, &bytes).unwrap();
        let resolver = Arc::new(ScenarioResolver {
            good_url: spawn_static_audio_server(bytes).await,
            corrupt_url: file.to_string_lossy().into_owned(),
            fail_bvid_once: Arc::default(),
        });
        let engine = test_engine(dir.clone(), resolver);
        let mut rx = engine.subscribe_events();
        let ids = ["local_test", "BV1_VALID", "BV1_NOQUAL"];
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: ids.iter().map(|id| mk_track(id, 1)).collect(),
                start_index: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        for (index, id) in ids.into_iter().enumerate() {
            if index > 0 {
                engine.send_command(AudioCommand::Next).await.unwrap()
            }
            wait_for_snapshot(
                &mut rx,
                |s| {
                    s.state == PlaybackState::Playing
                        && s.current_track.as_ref().is_some_and(|t| t.bvid == id)
                },
                3000,
            )
            .await
            .expect(id);
        }
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        let _ = std::fs::remove_file(file);
    }

    #[tokio::test]
    async fn a02_error_classification_downgrade_retry_and_skip_on_error() {
        let corrupt_url =
            spawn_static_audio_server(vec![0xFF, 0x00, 0xDE, 0xAD, 0xBE, 0xEF, 1, 2]).await;
        let good_flac = crate::decoder::make_test_flac_bytes(16);
        let good_url = spawn_static_audio_server(good_flac).await;

        let mut fail_once_set = HashSet::new();
        fail_once_set.insert("BV1_FLAKY_RETRY".to_string());
        let resolver = Arc::new(ScenarioResolver {
            corrupt_url,
            good_url,
            fail_bvid_once: Arc::new(Mutex::new(fail_once_set)),
        });

        let cache_dir = std::env::temp_dir().join(format!("sonora_a02_eng_{}", std::process::id()));
        let engine = test_engine(cache_dir.clone(), resolver);
        let mut rx = engine.subscribe_events();

        // 1. AuthExpired classification
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_AUTH", 10),
                start_ms: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        let auth_snap = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Error, 1500)
            .await
            .expect("expected AuthExpired snapshot");
        assert_eq!(auth_snap.error_kind, Some(PlaybackErrorKind::AuthExpired));

        // 2. QualityUnavailable classification
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_NOQUAL", 11),
                start_ms: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        let noq_snap = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Error, 1500)
            .await
            .expect("expected QualityUnavailable snapshot");
        assert_eq!(
            noq_snap.error_kind,
            Some(PlaybackErrorKind::QualityUnavailable)
        );

        // 3. DecodeCorrupted classification
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_CORRUPT_ALL", 12),
                start_ms: 0,
                quality_pref: AudioQualityPref::DataSaver,
            })
            .await
            .unwrap();
        let cor_snap = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Error, 1500)
            .await
            .expect("expected DecodeCorrupted snapshot");
        assert_eq!(
            cor_snap.error_kind,
            Some(PlaybackErrorKind::DecodeCorrupted)
        );

        // 4. Quality downgrade: AutoMax (corrupt 30251) automatically downgrades to HighAac (good 30280)!
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_DOWNGRADE", 13),
                start_ms: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        let play_snap = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Playing, 2000)
            .await
            .expect("expected Playing after quality downgrade");
        assert_eq!(play_snap.track_key.as_deref(), Some("BV1_DOWNGRADE:13"));
        let q = play_snap.quality.expect("expected quality info");
        assert_eq!(q.codec_id, 30280);
        assert!(
            q.is_fallback,
            "downgraded quality must be marked is_fallback=true"
        );

        // 5. Manual Retry: fail once with skip_on_error=false preserving start_ms=500ms -> Retry succeeds!
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_FLAKY_RETRY", 14),
                start_ms: 500,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        let err_snap = wait_for_snapshot(
            &mut rx,
            |s| {
                s.state == PlaybackState::Error
                    && s.track_key.as_deref() == Some("BV1_FLAKY_RETRY:14")
            },
            1500,
        )
        .await
        .expect("expected initial failure on flaky track");
        assert_eq!(err_snap.error_kind, Some(PlaybackErrorKind::NetworkOffline));
        assert_eq!(err_snap.position_ms, 500);

        engine.send_command(AudioCommand::Retry).await.unwrap();
        let retried = wait_for_snapshot(
            &mut rx,
            |s| {
                s.state == PlaybackState::Playing
                    && s.track_key.as_deref() == Some("BV1_FLAKY_RETRY:14")
            },
            2000,
        )
        .await
        .expect("expected Playing after AudioCommand::Retry");
        assert_eq!(retried.position_ms, 500);

        // 6. Skip-on-error enabled: BadTrack1 -> automatically skips to GoodTrack2!
        engine
            .send_command(AudioCommand::SetSkipOnError(true))
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![mk_track("BV1_BAD_1", 21), mk_track("BV1_GOOD_2", 22)],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        let skipped_to_good = wait_for_snapshot(
            &mut rx,
            |s| {
                s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1_GOOD_2:22")
            },
            2500,
        )
        .await
        .expect("expected auto-skip to BV1_GOOD_2 when skip_on_error=true");
        assert_eq!(skipped_to_good.track_key.as_deref(), Some("BV1_GOOD_2:22"));

        // 7. Skip-on-error infinite-loop guard under RepeatAll when EVERY track fails:
        //    must stop skipping after trying all tracks once and settle in Error!
        engine
            .send_command(AudioCommand::SetMode(PlayMode::RepeatAll))
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![mk_track("BV1_BAD_A", 31), mk_track("BV1_BAD_B", 32)],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        let final_err = wait_for_snapshot(
            &mut rx,
            |s| s.state == PlaybackState::Error && s.track_key.as_deref() == Some("BV1_BAD_B:32"),
            2500,
        )
        .await
        .expect("expected skip-on-error to advance to BV1_BAD_B and stop in Error");
        assert_eq!(
            final_err.error_kind,
            Some(PlaybackErrorKind::NetworkOffline)
        );
        // Confirm no runaway loop back to BV1_BAD_A.
        let runaway = wait_for_snapshot(
            &mut rx,
            |s| s.track_key.as_deref() == Some("BV1_BAD_A:31"),
            350,
        )
        .await;
        assert!(
            runaway.is_none(),
            "skip-on-error must NOT loop infinitely when all tracks fail"
        );

        engine.send_command(AudioCommand::Stop).await.unwrap();
        let _ = std::fs::remove_dir_all(cache_dir);
    }

    #[tokio::test]
    async fn a02_midstream_disconnect_triggers_resume_without_false_eof() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 5000 frames (~80 KiB > 64 KiB chunk size) so chunk 0 loads fine and chunk 1 triggers mid-stream fault.
        let big_flac = Arc::new(crate::decoder::make_test_flac_bytes(5000));
        assert!(big_flac.len() > crate::CHUNK_SIZE_BYTES);

        // Broken mid-stream server: serves chunk 0 cleanly, fails all subsequent chunks with HTTP 500.
        let flac_fail = big_flac.clone();
        let failing_url = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let d = flac_fail.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 2048];
                        let n = match sock.read(&mut buf).await {
                            Ok(n) if n > 0 => n,
                            _ => return,
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let mut start = 0u64;
                        let mut end = d.len().saturating_sub(1) as u64;
                        for line in req.lines() {
                            if let Some(rest) =
                                line.to_ascii_lowercase().strip_prefix("range: bytes=")
                            {
                                if let Some((a, b)) = rest.trim().split_once('-') {
                                    start = a.parse().unwrap_or(0);
                                    end = b.parse().unwrap_or(end);
                                }
                            }
                        }
                        if start >= crate::CHUNK_SIZE_BYTES as u64 {
                            let _ = sock
                                .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                            return;
                        }
                        let total = d.len() as u64;
                        let actual_end = end.min(total.saturating_sub(1));
                        let body = &d[start as usize..=actual_end as usize];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nETag: \"mid-v1\"\r\nContent-Range: bytes {start}-{actual_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    });
                }
            });
            format!("http://{addr}/mid_fail.m4s")
        };

        let healthy_url = spawn_static_audio_server((*big_flac).clone()).await;

        struct MidstreamResolver {
            calls: Arc<std::sync::atomic::AtomicUsize>,
            failing_url: String,
            healthy_url: String,
        }
        impl StreamResolver for MidstreamResolver {
            fn resolve(
                &self,
                _bvid: String,
                _cid: i64,
                _pref: AudioQualityPref,
            ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>
            {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                let url = if n == 0 {
                    self.failing_url.clone()
                } else {
                    self.healthy_url.clone()
                };
                Box::pin(async move {
                    Ok(ResolvedAudioStream {
                        urls: vec![url],
                        quality: AudioQualityInfo {
                            codec_id: 30280,
                            codec_label: "HQ AAC".into(),
                            sample_rate: 44_100,
                            bit_depth: None,
                            bitrate_kbps: 192,
                            cdn_host: "127.0.0.1".into(),
                            is_fallback: false,
                        },
                        mime_type: "audio/mp4".into(),
                        codecs: "fLaC".into(),
                        duration_ms: 460_000,
                    })
                })
            }
        }

        let resolve_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let resolver = Arc::new(MidstreamResolver {
            calls: resolve_calls.clone(),
            failing_url,
            healthy_url,
        });
        let cache_dir =
            std::env::temp_dir().join(format!("sonora_a02_midstream_{}", std::process::id()));
        let engine = test_engine(cache_dir.clone(), resolver);
        let mut rx = engine.subscribe_events();

        // Queue [Track1, Track2]: if Track1 falsely treated mid-stream HTTP 500 as EOF, it would jump to Track2!
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![mk_track("BV1_MID_1", 101), mk_track("BV1_MID_2", 102)],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();

        let first_play = wait_for_snapshot(
            &mut rx,
            |s| {
                s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1_MID_1:101")
            },
            2000,
        )
        .await
        .expect("expected initial Playing on BV1_MID_1");
        assert_eq!(first_play.track_key.as_deref(), Some("BV1_MID_1:101"));

        // Seek near end of file (into chunk 1!) so next decode read hits HTTP 500 on failing_url.
        engine
            .send_command(AudioCommand::Seek(430_000))
            .await
            .unwrap();

        // Engine MUST enter recovery (Buffering -> Playing) on BV1_MID_1 via second resolve, NOT jump to BV1_MID_2!
        let mut saw_recovery_buffering = false;
        let mut saw_recovery_playing = false;
        let mut started_after_recovery = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(250), rx.recv()).await {
                Ok(Ok(EngineEvent::TrackStarted(t))) => {
                    assert_eq!(
                        t.bvid, "BV1_MID_1",
                        "mid-stream error must NOT falsely advance as EOF to BV1_MID_2"
                    );
                    if saw_recovery_buffering {
                        started_after_recovery += 1;
                    }
                }
                Ok(Ok(EngineEvent::SnapshotChanged(s))) => {
                    assert_ne!(
                        s.track_key.as_deref(),
                        Some("BV1_MID_2:102"),
                        "mid-stream error must NOT falsely advance to Track 2"
                    );
                    if s.state == PlaybackState::Buffering
                        && s.quality.is_none()
                        && s.track_key.as_deref() == Some("BV1_MID_1:101")
                    {
                        saw_recovery_buffering = true;
                    }
                    if saw_recovery_buffering
                        && s.state == PlaybackState::Playing
                        && s.track_key.as_deref() == Some("BV1_MID_1:101")
                    {
                        saw_recovery_playing = true;
                        break;
                    }
                }
                Ok(Ok(_)) => continue,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Err(_) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => break,
            }
        }

        assert!(
            saw_recovery_buffering,
            "expected mid-stream recovery Buffering state after chunk 1 failure"
        );
        assert!(
            saw_recovery_playing,
            "mid-stream recovery should resume Playing on healthy mirror"
        );
        assert!(
            resolve_calls.load(Ordering::SeqCst) >= 2,
            "expected re-resolve during mid-stream recovery"
        );
        assert_eq!(
            started_after_recovery, 0,
            "mid-stream recovery must NOT re-emit TrackStarted (avoiding duplicate play history)"
        );

        engine.send_command(AudioCommand::Stop).await.unwrap();
        let _ = std::fs::remove_dir_all(cache_dir);
    }

    struct MockDeviceState {
        devices: Vec<AudioDeviceInfo>,
        active_flags: Option<Arc<crate::output::RealtimeFlags>>,
        active_error: Option<Arc<Mutex<Option<String>>>>,
        open_count: usize,
        stop_consumer: Option<Arc<AtomicBool>>,
    }

    #[derive(Clone)]
    struct MockAudioOutputFactory {
        inner: Arc<Mutex<MockDeviceState>>,
        slow_probe: Option<Arc<AtomicBool>>,
        realtime: bool,
    }

    impl MockAudioOutputFactory {
        fn new(devices: Vec<AudioDeviceInfo>) -> Self {
            Self {
                slow_probe: None,
                realtime: false,
                inner: Arc::new(Mutex::new(MockDeviceState {
                    devices,
                    active_flags: None,
                    active_error: None,
                    open_count: 0,
                    stop_consumer: None,
                })),
            }
        }

        fn set_devices(&self, devices: Vec<AudioDeviceInfo>) {
            self.inner.lock().unwrap().devices = devices;
        }

        fn trigger_stream_disconnect(&self, reason: &str) {
            let g = self.inner.lock().unwrap();
            if let Some(ref err_slot) = g.active_error {
                *err_slot.lock().unwrap() = Some(reason.to_string());
            }
            if let Some(ref flags) = g.active_flags {
                flags.stream_error.store(true, Ordering::Release);
            }
        }

        fn open_count(&self) -> usize {
            self.inner.lock().unwrap().open_count
        }
    }

    struct MockStreamHandle {
        stop: Arc<AtomicBool>,
    }

    impl Drop for MockStreamHandle {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
        }
    }

    impl AudioOutputFactory for MockAudioOutputFactory {
        fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>, SonoraError> {
            if let Some(busy) = &self.slow_probe {
                busy.store(true, Ordering::Release);
                thread::sleep(Duration::from_millis(800));
                busy.store(false, Ordering::Release);
            }
            Ok(self.inner.lock().unwrap().devices.clone())
        }

        fn default_device_name(&self) -> Option<String> {
            let g = self.inner.lock().unwrap();
            g.devices
                .iter()
                .find(|d| d.is_default)
                .or_else(|| g.devices.first())
                .map(|d| d.name.clone())
        }

        fn open(
            &self,
            preferred_device_id: Option<&str>,
        ) -> Result<OpenedAudioOutput, SonoraError> {
            let mut g = self.inner.lock().unwrap();
            let req = preferred_device_id.map(str::trim).filter(|s| !s.is_empty());
            let dev = if let Some(id) = req {
                g.devices
                    .iter()
                    .find(|d| d.id == id || d.name == id)
                    .cloned()
            } else {
                g.devices
                    .iter()
                    .find(|d| d.is_default)
                    .or_else(|| g.devices.first())
                    .cloned()
            }
            .ok_or_else(|| {
                SonoraError::Audio(format!(
                    "audio output device unavailable: {}",
                    req.unwrap_or("default")
                ))
            })?;

            let sr = dev.sample_rate.unwrap_or(48_000);
            let ch = dev.channels.unwrap_or(2);
            let (producer, mut consumer) = rtrb::RingBuffer::<TaggedStereoFrame>::new(8192);
            let flags = Arc::new(crate::output::RealtimeFlags::default());
            let last_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let flags_bg = flags.clone();

            // Lightweight mock audio hardware pull thread advancing played_frames & draining EOF.
            let realtime = self.realtime;
            thread::spawn(move || {
                let mut deadline = Instant::now();
                while !stop_bg.load(Ordering::Acquire) {
                    if flags_bg.is_playing.load(Ordering::Acquire) {
                        let active_gen = flags_bg.active_generation.load(Ordering::Acquire);
                        let mut popped = 0usize;
                        let batch = if realtime { sr as usize / 100 } else { 256 };
                        while popped < batch {
                            match consumer.pop() {
                                Ok(frame) => {
                                    if frame.generation < active_gen {
                                        continue;
                                    }
                                    flags_bg.played_frames.fetch_add(1, Ordering::Relaxed);
                                    popped += 1;
                                }
                                Err(_) => {
                                    if flags_bg.draining_eof.load(Ordering::Acquire) {
                                        flags_bg.eof_drained.store(true, Ordering::Release);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    if realtime {
                        deadline += Duration::from_millis(10);
                        thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    } else {
                        thread::sleep(Duration::from_millis(4));
                    }
                }
            });

            g.open_count += 1;
            g.active_flags = Some(flags.clone());
            g.active_error = Some(last_err.clone());
            g.stop_consumer = Some(stop.clone());

            Ok(OpenedAudioOutput::from_parts(
                Box::new(MockStreamHandle { stop }),
                producer,
                flags,
                last_err,
                dev.name,
                sr,
                ch,
            ))
        }
    }

    #[tokio::test]
    async fn d01_loop_wraps_with_hidden_window_and_sleep_pauses_without_changing_volume() {
        let resolver = Arc::new(ScenarioResolver {
            good_url: spawn_static_audio_server(crate::decoder::make_test_flac_stream(48, 1)).await,
            corrupt_url: String::new(),
            fail_bvid_once: Arc::default(),
        });
        let mut output = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "clock".into(),
            name: "clock".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]);
        output.realtime = true;
        let dir = std::env::temp_dir().join(format!("sonora_d01_{}", std::process::id()));
        let engine = AudioEngine::new_with_backends(
            dir.clone(),
            None,
            Arc::new(output),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        engine.set_ui_visible(false);
        let mut events = engine.subscribe_events();
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![mk_track("BV1_LOOP", 1)],
                start_index: 0,
                quality_pref: AudioQualityPref::AutoMax,
            })
            .await
            .unwrap();
        let initial = wait_for_snapshot(&mut events, |s| s.state == PlaybackState::Playing, 2500)
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::PracticeLoop {
                bvid: "BV1_LOOP".into(),
                cid: 1,
                bounds: Some((200, 900)),
            })
            .await
            .unwrap();
        let mut prev = 0;
        let mut wraps = 0;
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let pos = engine.live_tick().0;
            if prev > 750 && pos < 400 {
                wraps += 1;
            }
            if wraps >= 2 {
                break;
            }
            prev = pos;
        }
        assert!(wraps >= 2, "only {wraps} wraps");
        engine
            .send_command(AudioCommand::SleepTimer(Some(Duration::from_millis(250))))
            .await
            .unwrap();
        let paused = wait_for_snapshot(&mut events, |s| s.state == PlaybackState::Paused, 1500)
            .await
            .unwrap();
        assert_eq!(paused.volume, initial.volume);
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn next_interrupts_stalled_range_and_resume_reopens_stalled_output() {
        let stalled = Arc::new(tokio::sync::Notify::new());
        let resolver = Arc::new(ScenarioResolver {
            good_url: spawn_range_server(
                crate::decoder::make_test_flac_stream(44, 1),
                Some(stalled.clone()),
            )
            .await,
            corrupt_url: spawn_static_audio_server(crate::decoder::make_test_flac_bytes(120)).await,
            fail_bvid_once: Arc::new(Mutex::new(HashSet::new())),
        });
        let output = Arc::new(MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "stall".into(),
            name: "stall".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]));
        let dir = std::env::temp_dir().join(format!("sonora_stall_{}", std::process::id()));
        let engine = AudioEngine::new_with_backends(
            dir.clone(),
            None,
            output.clone(),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut events = engine.subscribe_events();
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![mk_track("BV1_STALL", 1), mk_track("BV1_END", 2)],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        wait_for_snapshot(&mut events, |s| s.state == PlaybackState::Playing, 2500)
            .await
            .expect("first chunk should start playback");
        tokio::time::timeout(Duration::from_secs(2), stalled.notified())
            .await
            .expect("server should hold later requests");
        // Let the decoder exhaust the first 64 KiB and join the blocked prefetch.
        tokio::time::sleep(Duration::from_millis(700)).await;
        let start = Instant::now();
        engine.send_command(AudioCommand::Next).await.unwrap();
        wait_for_snapshot(
            &mut events,
            |s| s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1_END:2"),
            1000,
        )
        .await
        .expect("Next must preempt the six-second range timeout");
        eprintln!("Next after stalled Range took {:?}", start.elapsed());
        let stop = output.inner.lock().unwrap().stop_consumer.clone().unwrap();
        stop.store(true, Ordering::Release);
        wait_for_snapshot(&mut events, |s| s.state == PlaybackState::Paused, 5000)
            .await
            .expect("dead audio callback should pause playback");
        engine.send_command(AudioCommand::Resume).await.unwrap();
        wait_for_snapshot(&mut events, |s| s.state == PlaybackState::Playing, 1500)
            .await
            .expect("resume should recreate the output");
        let pos = engine.live_tick().0;
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(engine.live_tick().0 > pos, "new device must consume audio");
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn promoted_prewarm_keeps_reading_past_cached_ranges() {
        run_prewarm_sequence(false).await;
    }

    #[tokio::test]
    #[ignore = "real-time 4:30 local FLAC playback, no external network or hardware"]
    async fn realtime_long_playback_with_prewarm_and_following_track() {
        run_prewarm_sequence(true).await;
    }

    #[tokio::test]
    #[ignore = "two-hour real-time local playback soak with simulated 44.1kHz output"]
    async fn f04_two_hour_playback_soak() {
        const N: i64 = 27;
        let url = spawn_static_audio_server(crate::decoder::make_test_flac_stream(2908, 8)).await;
        let resolver = Arc::new(ScenarioResolver {
            corrupt_url: spawn_static_audio_server(crate::decoder::make_test_flac_bytes(16)).await,
            good_url: url,
            fail_bvid_once: Arc::new(Mutex::new(HashSet::new())),
        });
        let mut output = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "clock".into(),
            name: "clock".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]);
        output.realtime = true;
        let dir = std::env::temp_dir().join(format!("sonora_soak_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = AudioEngine::new_with_backends(
            dir.clone(),
            None,
            Arc::new(output),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut events = engine.subscribe_events();
        let mut tracks: Vec<_> = (1..=N).map(|cid| mk_track("BV1_SOAK", cid)).collect();
        tracks.push(mk_track("BV1_END", N + 1));
        let start = Instant::now();
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks,
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        let mut last = 0;
        let mut progress = Instant::now();
        let mut current = 0;
        let mut report = 0;
        loop {
            if let Ok(Ok(EngineEvent::SnapshotChanged(s))) =
                tokio::time::timeout(Duration::from_millis(100), events.recv()).await
            {
                assert_ne!(s.state, PlaybackState::Error, "{:?}", s.error_message);
                if s.state == PlaybackState::Playing {
                    let cid = s.current_track.as_ref().unwrap().cid;
                    if cid != current {
                        assert_eq!(cid, current + 1);
                        if current > 0 {
                            assert!(last >= 269_000, "early end {current}: {last}");
                        }
                        current = cid;
                        last = 0;
                        if cid > N {
                            break;
                        }
                    }
                }
            }
            let pos = engine.live_tick().0;
            if pos > last {
                last = pos;
                progress = Instant::now();
            }
            assert!(
                progress.elapsed() < Duration::from_secs(5),
                "stalled {current} at {last}"
            );
            if start.elapsed().as_secs() >= report {
                let space: u64 = std::fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .filter_map(|f| f.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                eprintln!("soak elapsed={} track={current} pos={last} cache={space} subscriptions={} protected={}",
                    start.elapsed().as_secs(), engine.events_tx.receiver_count(), engine.protected_cache_keys().unwrap().len());
                report += 60;
            }
        }
        assert!(start.elapsed().as_secs() >= 7200);
        eprintln!("soak completed {N} tracks in {:?}", start.elapsed());
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    async fn run_prewarm_sequence(realtime: bool) {
        let short = spawn_static_audio_server(crate::decoder::make_test_flac_bytes(16)).await;
        let bytes = if realtime {
            crate::decoder::make_test_flac_stream(2908, 8)
        } else {
            crate::decoder::make_test_flac_stream(44, 1)
        };
        assert!(bytes.len() > 6 * crate::source::CHUNK_SIZE_BYTES);
        let resolver = Arc::new(ScenarioResolver {
            corrupt_url: short,
            good_url: spawn_static_audio_server(bytes).await,
            fail_bvid_once: Arc::new(Mutex::new(HashSet::new())),
        });
        let mut output = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "clock".into(),
            name: "clock".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]);
        output.realtime = realtime;
        let dir = std::env::temp_dir().join(format!(
            "sonora_handoff_{}_{}",
            std::process::id(),
            realtime
        ));
        let engine = AudioEngine::new_with_backends(
            dir.clone(),
            None,
            Arc::new(output),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut events = engine.subscribe_events();
        let start = Instant::now();
        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![
                    mk_track("BV1_LEAD", 1),
                    mk_track("BV1_LONG", 2),
                    mk_track("BV1_END", 3),
                ],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        let mut on_long = false;
        let mut last = 0;
        let mut progress_at = Instant::now();
        let mut next_report = 30_000;
        loop {
            assert!(
                start.elapsed().as_secs() < if realtime { 320 } else { 18 },
                "handoff timeout at {last}"
            );
            if let Ok(Ok(EngineEvent::SnapshotChanged(s))) =
                tokio::time::timeout(Duration::from_millis(100), events.recv()).await
            {
                assert_ne!(s.state, PlaybackState::Error, "{:?}", s.error_message);
                match s.track_key.as_deref() {
                    Some("BV1_LONG:2") => {
                        assert_ne!(
                            s.state,
                            PlaybackState::Buffering,
                            "prewarmed track required a reload"
                        );
                        if s.state == PlaybackState::Playing {
                            on_long = true;
                            progress_at = Instant::now();
                        }
                    }
                    Some("BV1_END:3") if s.state == PlaybackState::Playing => break,
                    _ => {}
                }
            }
            if on_long {
                let pos = engine.live_tick().0;
                if pos > last {
                    last = pos;
                    progress_at = Instant::now();
                }
                assert!(
                    progress_at.elapsed() < Duration::from_secs(3),
                    "stalled at {last}"
                );
                if pos >= next_report {
                    eprintln!("playback {pos}ms at {:?}", start.elapsed());
                    next_report += 30_000;
                }
            }
        }
        eprintln!(
            "advanced to third track after {last}ms, elapsed {:?}",
            start.elapsed()
        );
        assert!(last > if realtime { 269_000 } else { 3500 });
        engine.send_command(AudioCommand::Stop).await.unwrap();
        drop(engine);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn slow_device_probe_does_not_starve_decoded_audio() {
        // This entire FLAC fits in the first HTTP chunk. No network wait during playback.
        let bytes = crate::decoder::make_test_flac_bytes(120);
        assert!(bytes.len() < crate::source::CHUNK_SIZE_BYTES);
        let url = spawn_static_audio_server(bytes).await;
        let resolver = Arc::new(ScenarioResolver {
            corrupt_url: url.clone(),
            good_url: url,
            fail_bvid_once: Arc::new(Mutex::new(HashSet::new())),
        });
        let busy = Arc::new(AtomicBool::new(false));
        let mut factory = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "mock".into(),
            name: "mock".into(),
            is_default: true,
            sample_rate: Some(44_100),
            channels: Some(2),
        }]);
        factory.slow_probe = Some(busy.clone());
        let cache = std::env::temp_dir().join(format!("sonora_probe_{}", std::process::id()));
        let engine = AudioEngine::new_with_backends(
            cache.clone(),
            None,
            Arc::new(factory),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut rx = engine.subscribe_events();
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_PROBE", 1),
                start_ms: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Playing, 2000)
            .await
            .expect("playback started");
        tokio::time::timeout(Duration::from_secs(2), async {
            while !busy.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("device probe started");
        let start = engine.live_tick().0;
        tokio::time::sleep(Duration::from_millis(400)).await;
        let advanced = engine.live_tick().0.saturating_sub(start);
        assert!(busy.load(Ordering::Acquire));
        // Mock ring holds only 8192 frames (186ms), so the decoder had to refill it.
        assert!(
            advanced > 200,
            "playback advanced only {advanced}ms during probe"
        );
        engine.send_command(AudioCommand::Stop).await.unwrap();
        let _ = std::fs::remove_dir_all(cache);
    }

    #[tokio::test]
    async fn a03_device_selection_unplug_pause_recovery_and_no_fake_playing() {
        let good_flac = crate::decoder::make_test_flac_bytes(800);
        let good_url = spawn_static_audio_server(good_flac).await;
        let resolver = Arc::new(ScenarioResolver {
            corrupt_url: good_url.clone(),
            good_url,
            fail_bvid_once: Arc::new(Mutex::new(HashSet::new())),
        });

        // 1. Start with ZERO output devices -> must NEVER falsely report Playing or emit TrackStarted!
        let mock_factory = MockAudioOutputFactory::new(vec![]);
        let cache_dir = std::env::temp_dir().join(format!("sonora_a03_dev_{}", std::process::id()));
        let engine = AudioEngine::new_with_backends(
            cache_dir.clone(),
            None,
            Arc::new(mock_factory.clone()),
            resolver,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut rx = engine.subscribe_events();

        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_NODEV", 1),
                start_ms: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();

        let mut saw_playing = false;
        let mut saw_started = false;
        let mut saw_dev_err = false;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(EngineEvent::TrackStarted(_))) => saw_started = true,
                Ok(Ok(EngineEvent::SnapshotChanged(s))) => {
                    if s.state == PlaybackState::Playing {
                        saw_playing = true;
                    }
                    if s.state == PlaybackState::Error
                        && s.error_kind == Some(PlaybackErrorKind::DeviceUnavailable)
                    {
                        saw_dev_err = true;
                        break;
                    }
                }
                _ => continue,
            }
        }
        assert!(
            !saw_playing,
            "must NEVER report Playing when no output device exists"
        );
        assert!(
            !saw_started,
            "must NEVER emit TrackStarted when no output device exists"
        );
        assert!(
            saw_dev_err,
            "expected Error(DeviceUnavailable) when no output device exists"
        );
        assert!(!engine.device_status().await.available);

        // 2. Plug in Headphones (48 kHz, 2ch, default) + Speakers (44.1 kHz, 2ch) and Resume -> Playing!
        let headphones = AudioDeviceInfo {
            id: "Headphones (USB)".into(),
            name: "Headphones (USB)".into(),
            is_default: true,
            sample_rate: Some(48_000),
            channels: Some(2),
        };
        let speakers = AudioDeviceInfo {
            id: "Speakers".into(),
            name: "Speakers".into(),
            is_default: false,
            sample_rate: Some(44_100),
            channels: Some(2),
        };
        mock_factory.set_devices(vec![headphones.clone(), speakers.clone()]);
        engine.send_command(AudioCommand::Resume).await.unwrap();

        let playing = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Playing, 1500)
            .await
            .expect("expected Playing after device became available");
        assert_eq!(playing.track_key.as_deref(), Some("BV1_NODEV:1"));
        let st_hp = engine.device_status().await;
        assert!(st_hp.available);
        assert_eq!(
            st_hp.active_device_name.as_deref(),
            Some("Headphones (USB)")
        );
        assert_eq!(st_hp.sample_rate, Some(48_000));
        assert_eq!(st_hp.channels, Some(2));

        // Let playback advance slightly, then simulate headphone unplug (Speakers becomes system default)!
        tokio::time::sleep(Duration::from_millis(80)).await;
        mock_factory.set_devices(vec![AudioDeviceInfo {
            is_default: true,
            ..speakers.clone()
        }]);
        mock_factory.trigger_stream_disconnect("Headphones unplugged");

        let paused = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Paused, 1500)
            .await
            .expect(
                "unplugging headphones must immediately pause playback to prevent speaker blast",
            );
        assert_eq!(paused.track_key.as_deref(), Some("BV1_NODEV:1"));

        // 3. Switch to 96 kHz DAC -> verify new sample rate & Resume continues cleanly!
        let dac_96k = AudioDeviceInfo {
            id: "USB DAC 96k".into(),
            name: "USB DAC 96k".into(),
            is_default: false,
            sample_rate: Some(96_000),
            channels: Some(2),
        };
        mock_factory.set_devices(vec![
            AudioDeviceInfo {
                is_default: true,
                ..speakers
            },
            dac_96k,
        ]);
        engine
            .send_command(AudioCommand::SetOutputDevice(Some("USB DAC 96k".into())))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        let st_dac = engine.device_status().await;
        assert!(st_dac.available);
        assert_eq!(st_dac.active_device_name.as_deref(), Some("USB DAC 96k"));
        assert_eq!(st_dac.sample_rate, Some(96_000));
        assert_eq!(st_dac.channels, Some(2));
        assert!(mock_factory.open_count() >= 2);

        engine.send_command(AudioCommand::Resume).await.unwrap();
        let resumed = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Playing, 1500)
            .await
            .expect("expected Playing after resuming on 96 kHz DAC");
        assert_eq!(resumed.track_key.as_deref(), Some("BV1_NODEV:1"));

        engine.send_command(AudioCommand::Stop).await.unwrap();
        let _ = std::fs::remove_dir_all(cache_dir);
    }

    #[tokio::test]
    async fn a04_a05_loudness_cache_persistence_pause_while_buffering_and_prewarm_invalidation() {
        // Short real FLAC (~600ms @ 44.1kHz) so prewarm (<15s remaining) triggers immediately and EOF completes quickly!
        let short_flac = crate::decoder::make_test_flac_bytes(16);
        let good_url = spawn_static_audio_server(short_flac).await;

        struct TrackingResolver {
            url: String,
            delay_ms: Arc<AtomicU64>,
            resolve_log: Arc<Mutex<Vec<(String, AudioQualityPref)>>>,
            saved_loudness: Arc<Mutex<Vec<TrackLoudnessInfo>>>,
            load_modes: Arc<Mutex<Vec<LoudnessMode>>>,
        }

        impl StreamResolver for TrackingResolver {
            fn resolve(
                &self,
                bvid: String,
                _cid: i64,
                pref: AudioQualityPref,
            ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>
            {
                let url = self.url.clone();
                let delay = self.delay_ms.load(Ordering::Relaxed);
                let log = self.resolve_log.clone();
                Box::pin(async move {
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    log.lock().unwrap().push((bvid, pref));
                    Ok(ResolvedAudioStream {
                        urls: vec![url],
                        quality: AudioQualityInfo {
                            codec_id: match pref {
                                AudioQualityPref::DataSaver => 30232,
                                _ => 30280,
                            },
                            codec_label: match pref {
                                AudioQualityPref::DataSaver => "Standard AAC".into(),
                                _ => "HQ AAC".into(),
                            },
                            sample_rate: 44_100,
                            bit_depth: None,
                            bitrate_kbps: 192,
                            cdn_host: "127.0.0.1".into(),
                            is_fallback: false,
                        },
                        mime_type: "audio/mp4".into(),
                        codecs: "fLaC".into(),
                        duration_ms: 2_000,
                    })
                })
            }

            fn load_loudness(
                &self,
                _track_key: String,
                _album_key: String,
                mode: LoudnessMode,
            ) -> Pin<Box<dyn Future<Output = Result<Option<(Option<f32>, f32)>, SonoraError>> + Send>>
            {
                let modes = self.load_modes.clone();
                Box::pin(async move {
                    modes.lock().unwrap().push(mode);
                    Ok(Some((Some(-18.0), 0.7)))
                })
            }

            fn save_loudness(
                &self,
                info: TrackLoudnessInfo,
            ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
                let saved = self.saved_loudness.clone();
                Box::pin(async move {
                    saved.lock().unwrap().push(info);
                    Ok(())
                })
            }
        }

        let delay_ms = Arc::new(AtomicU64::new(120));
        let resolve_log = Arc::new(Mutex::new(Vec::new()));
        let saved_loudness = Arc::new(Mutex::new(Vec::new()));
        let load_modes = Arc::new(Mutex::new(Vec::new()));
        let resolver = Arc::new(TrackingResolver {
            url: good_url,
            delay_ms: delay_ms.clone(),
            resolve_log: resolve_log.clone(),
            saved_loudness: saved_loudness.clone(),
            load_modes: load_modes.clone(),
        });

        let mock_factory = MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "Mock Studio".into(),
            name: "Mock Studio".into(),
            is_default: true,
            sample_rate: Some(48_000),
            channels: Some(2),
        }]);
        let settings = AppSettings {
            loudness_norm: true,
            loudness_target_lufs: -16.0,
            loudness_mode: LoudnessMode::Track,
            ..AppSettings::default()
        };

        let cache_dir =
            std::env::temp_dir().join(format!("sonora_a05_state_{}", std::process::id()));
        let engine = AudioEngine::new_with_backends(
            cache_dir.clone(),
            None,
            Arc::new(mock_factory),
            resolver,
            settings,
            tokio::runtime::Handle::current(),
        );
        let mut rx = engine.subscribe_events();

        // 1. Pause while Buffering -> must finish load in Paused state & NOT emit TrackStarted yet!
        engine
            .send_command(AudioCommand::LoadAndPlay {
                track: mk_track("BV1_PAU_BUF", 1),
                start_ms: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        engine.send_command(AudioCommand::Pause).await.unwrap();

        let mut started_while_paused = false;
        let paused_snap = {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
            let mut found = None;
            while tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                    Ok(Ok(EngineEvent::TrackStarted(_))) => started_while_paused = true,
                    Ok(Ok(EngineEvent::SnapshotChanged(s))) if s.state == PlaybackState::Paused => {
                        found = Some(s);
                        break;
                    }
                    _ => continue,
                }
            }
            found.expect("expected load to finish in Paused state when paused during Buffering")
        };
        assert_eq!(paused_snap.track_key.as_deref(), Some("BV1_PAU_BUF:1"));
        assert!(
            !started_while_paused,
            "TrackStarted must NOT fire while paused"
        );

        // Resume -> transitions to Playing and emits TrackStarted once frames push!
        engine.send_command(AudioCommand::Resume).await.unwrap();
        let mut saw_started_after_resume = false;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(EngineEvent::TrackStarted(t))) if t.bvid == "BV1_PAU_BUF" => {
                    saw_started_after_resume = true;
                    break;
                }
                _ => continue,
            }
        }
        assert!(
            saw_started_after_resume,
            "expected TrackStarted after Resume emits frames"
        );

        // Switch loudness mode to Album -> verify resolver queried with LoudnessMode::Album!
        engine
            .send_command(AudioCommand::SetLoudnessConfig {
                enabled: true,
                target_lufs: -18.0,
                mode: LoudnessMode::Album,
            })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            load_modes.lock().unwrap().contains(&LoudnessMode::Album),
            "switching to Album loudness mode must reload album loudness cache"
        );

        // 2. Prewarm invalidation on QualityPref & PlayMode change (A05):
        delay_ms.store(0, Ordering::Relaxed);
        resolve_log.lock().unwrap().clear();
        let mut t1 = mk_track("BV1_PW_1", 10);
        t1.duration_sec = 10;
        let mut t2 = mk_track("BV1_PW_2", 20);
        t2.duration_sec = 10;
        let mut t3 = mk_track("BV1_PW_3", 30);
        t3.duration_sec = 10;

        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![t1, t2, t3],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();

        // Wait until BV1_PW_2 gets prewarmed under HighAac (duration <= 15s triggers prewarm immediately).
        let pw_deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
        while tokio::time::Instant::now() < pw_deadline {
            if resolve_log
                .lock()
                .unwrap()
                .iter()
                .any(|(b, p)| b == "BV1_PW_2" && *p == AudioQualityPref::HighAac)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            resolve_log
                .lock()
                .unwrap()
                .iter()
                .any(|(b, p)| b == "BV1_PW_2" && *p == AudioQualityPref::HighAac),
            "expected BV1_PW_2 to be prewarmed under HighAac"
        );

        // Now change quality preference to DataSaver -> stale HighAac prewarm MUST be invalidated!
        engine
            .send_command(AudioCommand::SetQualityPref(AudioQualityPref::DataSaver))
            .await
            .unwrap();
        engine.send_command(AudioCommand::Next).await.unwrap();

        let next_playing = wait_for_snapshot(
            &mut rx,
            |s| {
                s.state == PlaybackState::Playing
                    && s.track_key.as_deref() == Some("BV1_PW_2:20")
                    && s.quality.as_ref().map(|q| q.codec_id) == Some(30232)
            },
            1500,
        )
        .await
        .expect("Next after SetQualityPref(DataSaver) must re-resolve with DataSaver instead of stale HighAac prewarm");
        assert_eq!(next_playing.quality.unwrap().codec_id, 30232);

        // Change play mode to RepeatOne -> invalidates prewarm for BV1_PW_3!
        engine
            .send_command(AudioCommand::SetMode(PlayMode::RepeatOne))
            .await
            .unwrap();
        engine.send_command(AudioCommand::Stop).await.unwrap();
        let idle = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Idle, 1000)
            .await
            .expect("Stop must transition cleanly to Idle");
        assert!(idle.error_message.is_none());
        assert!(idle.error_kind.is_none());

        let _ = std::fs::remove_dir_all(cache_dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn l06_engine_queue_ops_and_restart_restore_preserves_order_mode_clip_and_starts_paused()
    {
        // Real FLAC (~3.1s @ 44.1kHz) so clip [600..2400ms] and seek(1500ms) are well within bounds.
        let flac_bytes = crate::decoder::make_test_flac_bytes(120);
        let good_url = spawn_static_audio_server(flac_bytes).await;

        struct L06Resolver {
            url: String,
            resolve_calls: Arc<AtomicU64>,
            clips: Arc<Mutex<std::collections::HashMap<String, Vec<TrackClipSegment>>>>,
        }

        impl StreamResolver for L06Resolver {
            fn resolve(
                &self,
                _bvid: String,
                _cid: i64,
                _pref: AudioQualityPref,
            ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>
            {
                self.resolve_calls.fetch_add(1, Ordering::Relaxed);
                let url = self.url.clone();
                Box::pin(async move {
                    Ok(ResolvedAudioStream {
                        urls: vec![url],
                        quality: AudioQualityInfo {
                            codec_id: 30280,
                            codec_label: "HQ AAC".into(),
                            sample_rate: 44_100,
                            bit_depth: None,
                            bitrate_kbps: 192,
                            cdn_host: "127.0.0.1".into(),
                            is_fallback: false,
                        },
                        mime_type: "audio/wav".into(),
                        codecs: "pcm".into(),
                        duration_ms: 3_000,
                    })
                })
            }

            fn load_clip(
                &self,
                bvid: String,
                cid: i64,
            ) -> Pin<
                Box<dyn Future<Output = Result<Option<Vec<TrackClipSegment>>, SonoraError>> + Send>,
            > {
                let clips = self.clips.clone();
                Box::pin(async move {
                    let key = format!("{bvid}:{cid}");
                    Ok(clips.lock().unwrap().get(&key).cloned())
                })
            }
        }

        let resolve_calls = Arc::new(AtomicU64::new(0));
        let clips = Arc::new(Mutex::new(std::collections::HashMap::new()));
        clips.lock().unwrap().insert(
            "BV1L06_B:20".to_string(),
            vec![TrackClipSegment {
                start_ms: 600,
                end_ms: 2_400,
            }],
        );
        let resolver = Arc::new(L06Resolver {
            url: good_url.clone(),
            resolve_calls: resolve_calls.clone(),
            clips: clips.clone(),
        });

        let mock_factory = Arc::new(MockAudioOutputFactory::new(vec![AudioDeviceInfo {
            id: "Mock L06".into(),
            name: "Mock L06".into(),
            is_default: true,
            sample_rate: Some(48_000),
            channels: Some(2),
        }]));
        let cache_dir =
            std::env::temp_dir().join(format!("sonora_l06_engine_{}", std::process::id()));
        let engine = AudioEngine::new_with_backends(
            cache_dir.clone(),
            None,
            mock_factory.clone(),
            resolver.clone(),
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut rx = engine.subscribe_events();

        let mut ta = mk_track("BV1L06_A", 10);
        ta.duration_sec = 3;
        let mut tb = mk_track("BV1L06_B", 20);
        tb.duration_sec = 3;
        let mut tc = mk_track("BV1L06_C", 30);
        tc.duration_sec = 3;
        let mut td = mk_track("BV1L06_D", 40);
        td.duration_sec = 3;

        engine
            .send_command(AudioCommand::PlayQueue {
                tracks: vec![ta, tb, tc],
                start_index: 0,
                quality_pref: AudioQualityPref::HighAac,
            })
            .await
            .unwrap();
        let _ = wait_for_snapshot(
            &mut rx,
            |s| s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1L06_A:10"),
            1500,
        )
        .await
        .expect("BV1L06_A should play");

        // Switch to Shuffle, then manual JumpQueue to BV1L06_B (clipped [600..2400]) -> must not break Shuffle!
        engine
            .send_command(AudioCommand::SetMode(PlayMode::Shuffle))
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::JumpQueue(1))
            .await
            .unwrap();
        let playing_b = wait_for_snapshot(
            &mut rx,
            |s| s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1L06_B:20"),
            1500,
        )
        .await
        .expect("manual JumpQueue in Shuffle must play BV1L06_B");
        assert_eq!(
            playing_b.current_track.as_ref().unwrap().clip_segments,
            vec![TrackClipSegment {
                start_ms: 600,
                end_ms: 2_400
            }]
        );

        // InsertNext (BV1L06_D) and ReorderQueue without interrupting BV1L06_B.
        engine
            .send_command(AudioCommand::InsertNext(td))
            .await
            .unwrap();
        engine
            .send_command(AudioCommand::ReorderQueue {
                from_index: 0,
                to_index: 3,
            })
            .await
            .unwrap();
        // Pause and seek inside clip segment (1_500ms).
        engine.send_command(AudioCommand::Pause).await.unwrap();
        let _ = wait_for_snapshot(&mut rx, |s| s.state == PlaybackState::Paused, 1000)
            .await
            .expect("should pause");
        engine
            .send_command(AudioCommand::Seek(1_500))
            .await
            .unwrap();
        let _ = wait_for_snapshot(
            &mut rx,
            |s| s.state == PlaybackState::Paused && s.position_ms == 1_500,
            1000,
        )
        .await
        .expect("seek while paused should land on 1500ms");

        let saved_session = engine.persisted_session_snapshot().await;
        assert_eq!(saved_session.mode, PlayMode::Shuffle);
        assert_eq!(saved_session.items.len(), 4);
        assert_eq!(saved_session.position_ms, 1_500);
        let saved_cur_idx = saved_session.current_index.unwrap();
        assert_eq!(saved_session.items[saved_cur_idx].bvid, "BV1L06_B");
        assert!(!saved_session.play_order.is_empty());

        // Simulate app restart with a brand-new AudioEngine!
        let resolve_calls_restarted = Arc::new(AtomicU64::new(0));
        let resolver2 = Arc::new(L06Resolver {
            url: good_url,
            resolve_calls: resolve_calls_restarted.clone(),
            clips: clips.clone(),
        });
        let engine2 = AudioEngine::new_with_backends(
            cache_dir.clone(),
            None,
            mock_factory,
            resolver2,
            AppSettings::default(),
            tokio::runtime::Handle::current(),
        );
        let mut rx2 = engine2.subscribe_events();

        engine2
            .send_command(AudioCommand::RestoreSession(saved_session.clone()))
            .await
            .unwrap();
        let restored_snap = wait_for_snapshot(
            &mut rx2,
            |s| s.state == PlaybackState::Paused && s.track_key.as_deref() == Some("BV1L06_B:20"),
            1000,
        )
        .await
        .expect("RestoreSession must restore track in Paused state by default");
        assert_eq!(restored_snap.position_ms, 1_500);
        assert_eq!(
            restored_snap.current_track.as_ref().unwrap().clip_segments,
            vec![TrackClipSegment {
                start_ms: 600,
                end_ms: 2_400
            }]
        );
        assert_eq!(
            resolve_calls_restarted.load(Ordering::Relaxed),
            0,
            "RestoreSession must NOT trigger network audio fetch until user resumes"
        );
        let restored_session = engine2.persisted_session_snapshot().await;
        assert_eq!(restored_session.mode, PlayMode::Shuffle);
        assert_eq!(restored_session.play_order, saved_session.play_order);
        assert_eq!(restored_session.current_index, saved_session.current_index);

        // Seek out of clip while restored-paused -> aligns to clip start (600ms)!
        engine2.send_command(AudioCommand::Seek(100)).await.unwrap();
        let aligned = wait_for_snapshot(
            &mut rx2,
            |s| s.state == PlaybackState::Paused && s.position_ms == 600,
            1000,
        )
        .await
        .expect("seek before clip start while restored-paused must align to 600ms");
        assert_eq!(aligned.position_ms, 600);

        // Resume -> actually resolves stream and starts Playing from aligned clip progress!
        engine2.send_command(AudioCommand::Resume).await.unwrap();
        let resumed = wait_for_snapshot(
            &mut rx2,
            |s| s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1L06_B:20"),
            1500,
        )
        .await
        .expect("Resume after RestoreSession must load and play");
        assert!(resumed.position_ms >= 600);
        assert!(resolve_calls_restarted.load(Ordering::Relaxed) >= 1);

        // Remove current item -> seamlessly advances to next track in queue!
        let cur_idx_now = engine2.queue_snapshot().await.current_index.unwrap();
        engine2
            .send_command(AudioCommand::RemoveQueueItem(cur_idx_now))
            .await
            .unwrap();
        let after_rem = wait_for_snapshot(
            &mut rx2,
            |s| s.state == PlaybackState::Playing && s.track_key.as_deref() == Some("BV1L06_D:40"),
            1500,
        )
        .await
        .expect("removing current track should advance to inserted play-next track BV1L06_D");
        assert_eq!(after_rem.track_key.as_deref(), Some("BV1L06_D:40"));

        // ClearQueue -> empties queue and transitions cleanly to Idle.
        engine2
            .send_command(AudioCommand::ClearQueue)
            .await
            .unwrap();
        let cleared = wait_for_snapshot(&mut rx2, |s| s.state == PlaybackState::Idle, 1000)
            .await
            .expect("ClearQueue must transition to Idle");
        assert!(cleared.current_track.is_none());
        assert!(engine2.queue_snapshot().await.items.is_empty());

        let _ = std::fs::remove_dir_all(cache_dir);
    }
}
