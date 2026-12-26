use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rtrb::Producer;
use sonora_shared::{
    normalize_clip_segments, AppSettings, AudioQualityInfo, AudioQualityPref, EqSettings, PlayMode,
    PlayableTrack, PlaybackSnapshot, PlaybackState, QueueSnapshot, ResolvedAudioStream,
    SonoraError, TrackClipSegment,
};
use tokio::sync::{broadcast, mpsc, RwLock};
use tracing::{error, info, warn};

use crate::decoder::{DecodeStatus, DecoderBackend, SymphoniaDecoder};
use crate::dsp::{equal_power_gains, DspChain};
use crate::fft::{SpectrumAnalyzer, FFT_BAND_COUNT};
use crate::output::{CpalAudioOutput, RealtimeFlags};
use crate::queue::PlaybackQueue;
use crate::source::{ChunkedHttpSource, ChunkedHttpSourceConfig, UrlRefreshCallback};

/// Decouples `sonora-audio` from `sonora-bili` so the audio engine remains independently testable.
pub trait StreamResolver: Send + Sync + 'static {
    fn resolve(
        &self,
        bvid: String,
        cid: i64,
        pref: AudioQualityPref,
    ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>>;

    fn load_clip(
        &self,
        _bvid: String,
        _cid: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Vec<TrackClipSegment>>, SonoraError>> + Send>> {
        Box::pin(async { Ok(None) })
    }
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
    Next,
    Prev,
    TogglePause,
    Pause,
    Resume,
    Seek(u64),
    SetVolume(f32),
    SetMute(bool),
    SetMode(PlayMode),
    SetQualityPref(AudioQualityPref),
    SetEq(EqSettings),
    SetLoudnessNorm(bool),
    SetCrossfadeSecs(f32),
    SetSpectrumSubscribed(bool),
    SetActiveClip {
        bvid: String,
        cid: i64,
        segments: Vec<TrackClipSegment>,
    },
    SetClipBypass(bool),
    Stop,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    SnapshotChanged(PlaybackSnapshot),
    QueueChanged(QueueSnapshot),
    TrackStarted(PlayableTrack),
    QualityFallback { track_key: String, codec_label: String },
    Error(String),
}

struct PreparedTrack {
    track: PlayableTrack,
    decoder: Box<dyn DecoderBackend>,
    quality: AudioQualityInfo,
    stream_duration_ms: u64,
    buffered_bytes: Arc<AtomicU64>,
    total_bytes: u64,
}

#[derive(Clone)]
pub struct AudioEngine {
    cmd_tx: mpsc::UnboundedSender<AudioCommand>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    queue: Arc<RwLock<QueueSnapshot>>,
    events_tx: broadcast::Sender<EngineEvent>,
    position_ms: Arc<AtomicU64>,
    buffered_ms: Arc<AtomicU64>,
    duration_ms: Arc<AtomicU64>,
    underrun_count: Arc<AtomicU64>,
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
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (events_tx, _) = broadcast::channel(128);
        let init_snap = PlaybackSnapshot {
            state: PlaybackState::Idle,
            volume: initial_settings.volume,
            muted: false,
            ..Default::default()
        };

        let snapshot = Arc::new(RwLock::new(init_snap));
        let queue = Arc::new(RwLock::new(QueueSnapshot::default()));
        let position_ms = Arc::new(AtomicU64::new(0));
        let buffered_ms = Arc::new(AtomicU64::new(0));
        let duration_ms = Arc::new(AtomicU64::new(0));
        let underrun_count = Arc::new(AtomicU64::new(0));
        let state_code = Arc::new(AtomicU8::new(PlaybackState::Idle.to_u8()));
        let spectrum_subscribed = Arc::new(AtomicBool::new(true));
        let spectrum = Arc::new(Mutex::new([0.0f32; FFT_BAND_COUNT]));

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(8)
            .build()
            .unwrap_or_default();

        let engine = Self {
            cmd_tx,
            snapshot: snapshot.clone(),
            queue: queue.clone(),
            events_tx: events_tx.clone(),
            position_ms: position_ms.clone(),
            buffered_ms: buffered_ms.clone(),
            duration_ms: duration_ms.clone(),
            underrun_count: underrun_count.clone(),
            state_code: state_code.clone(),
            spectrum_subscribed: spectrum_subscribed.clone(),
            spectrum: spectrum.clone(),
        };

        let shared = WorkerShared {
            audio_cache_dir,
            resolver,
            http_client,
            runtime,
            snapshot,
            queue,
            events_tx,
            position_ms,
            buffered_ms,
            duration_ms,
            underrun_count,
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
            cmd_tx,
            snapshot: Arc::new(RwLock::new(PlaybackSnapshot::default())),
            queue: Arc::new(RwLock::new(QueueSnapshot::default())),
            events_tx,
            position_ms: Arc::new(AtomicU64::new(0)),
            buffered_ms: Arc::new(AtomicU64::new(0)),
            duration_ms: Arc::new(AtomicU64::new(0)),
            underrun_count: Arc::new(AtomicU64::new(0)),
            state_code: Arc::new(AtomicU8::new(PlaybackState::Idle.to_u8())),
            spectrum_subscribed: Arc::new(AtomicBool::new(false)),
            spectrum: Arc::new(Mutex::new([0.0; FFT_BAND_COUNT])),
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<EngineEvent> {
        self.events_tx.subscribe()
    }

    pub async fn snapshot(&self) -> PlaybackSnapshot {
        let mut snap = self.snapshot.read().await.clone();
        snap.position_ms = self.position_ms.load(Ordering::Relaxed);
        snap.buffered_ms = self.buffered_ms.load(Ordering::Relaxed);
        snap.duration_ms = self.duration_ms.load(Ordering::Relaxed);
        snap
    }

    pub async fn queue_snapshot(&self) -> QueueSnapshot {
        self.queue.read().await.clone()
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
    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Relaxed)
    }

    /// Reads the latest 32-band smoothed FFT frame when subscribed.
    #[inline]
    pub fn latest_spectrum(&self) -> [f32; FFT_BAND_COUNT] {
        self.spectrum.lock().map(|g| *g).unwrap_or([0.0; FFT_BAND_COUNT])
    }

    pub fn set_spectrum_subscribed(&self, subscribed: bool) {
        self.spectrum_subscribed.store(subscribed, Ordering::Relaxed);
        if !subscribed {
            if let Ok(mut g) = self.spectrum.lock() {
                g.fill(0.0);
            }
        }
    }

    pub fn is_spectrum_subscribed(&self) -> bool {
        self.spectrum_subscribed.load(Ordering::Relaxed)
    }

    pub async fn send_command(&self, cmd: AudioCommand) -> Result<(), SonoraError> {
        if let AudioCommand::SetSpectrumSubscribed(sub) = cmd {
            self.set_spectrum_subscribed(sub);
            return Ok(());
        }
        self.cmd_tx
            .send(cmd)
            .map_err(|_| SonoraError::Audio("audio worker thread stopped".into()))
    }
}

struct WorkerShared {
    audio_cache_dir: PathBuf,
    resolver: Arc<dyn StreamResolver>,
    http_client: reqwest::Client,
    runtime: tokio::runtime::Handle,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    queue: Arc<RwLock<QueueSnapshot>>,
    events_tx: broadcast::Sender<EngineEvent>,
    position_ms: Arc<AtomicU64>,
    buffered_ms: Arc<AtomicU64>,
    duration_ms: Arc<AtomicU64>,
    underrun_count: Arc<AtomicU64>,
    state_code: Arc<AtomicU8>,
    spectrum_subscribed: Arc<AtomicBool>,
    spectrum: Arc<Mutex<[f32; FFT_BAND_COUNT]>>,
}

impl WorkerShared {
    fn publish_state(&self, snap: PlaybackSnapshot) {
        self.position_ms.store(snap.position_ms, Ordering::Relaxed);
        self.buffered_ms.store(snap.buffered_ms, Ordering::Relaxed);
        self.duration_ms.store(snap.duration_ms, Ordering::Relaxed);
        self.state_code.store(snap.state.to_u8(), Ordering::Relaxed);
        if let Ok(mut g) = self.snapshot.try_write() {
            *g = snap.clone();
        } else {
            let target = self.snapshot.clone();
            let s = snap.clone();
            self.runtime.spawn(async move {
                *target.write().await = s;
            });
        }
        let _ = self.events_tx.send(EngineEvent::SnapshotChanged(snap));
    }

    fn publish_queue(&self, q: QueueSnapshot) {
        if let Ok(mut g) = self.queue.try_write() {
            *g = q.clone();
        } else {
            let target = self.queue.clone();
            let qc = q.clone();
            self.runtime.spawn(async move {
                *target.write().await = qc;
            });
        }
        let _ = self.events_tx.send(EngineEvent::QueueChanged(q));
    }
}

fn prepare_track(
    shared: &WorkerShared,
    mut track: PlayableTrack,
    pref: AudioQualityPref,
) -> Result<PreparedTrack, SonoraError> {
    if let Ok(Some(segs)) = shared
        .runtime
        .block_on(shared.resolver.load_clip(track.bvid.clone(), track.cid))
    {
        track.clip_segments = normalize_clip_segments(segs);
    } else if !track.clip_segments.is_empty() {
        track.clip_segments = normalize_clip_segments(track.clip_segments);
    }

    let stream = shared
        .runtime
        .block_on(shared.resolver.resolve(track.bvid.clone(), track.cid, pref))?;

    let resolver_cb = shared.resolver.clone();
    let bvid_cb = track.bvid.clone();
    let cid_cb = track.cid;
    let refresh_urls: UrlRefreshCallback = Arc::new(move || {
        let r = resolver_cb.clone();
        let b = bvid_cb.clone();
        Box::pin(async move {
            let res = r.resolve(b, cid_cb, pref).await?;
            Ok(res.urls)
        })
    });

    let cache_key = format!("{}_{}_{}", track.bvid, track.cid, stream.quality.codec_id);
    let source = ChunkedHttpSource::open(
        shared.runtime.clone(),
        ChunkedHttpSourceConfig {
            cache_key,
            cache_dir: shared.audio_cache_dir.clone(),
            urls: stream.urls,
            refresh_urls: Some(refresh_urls),
            http_client: Some(shared.http_client.clone()),
        },
    )?;

    let buffered_bytes = source.buffered_bytes_handle();
    let seekable = source.seekable_handle();
    let total_bytes = source.total_len();
    let decoder = SymphoniaDecoder::open_with_seekable_flag(
        Box::new(source),
        Some("m4s"),
        Some(seekable),
    )?;

    let mut quality = stream.quality;
    quality.sample_rate = decoder.sample_rate();
    if decoder.bit_depth().is_some() {
        quality.bit_depth = decoder.bit_depth();
    }

    Ok(PreparedTrack {
        track,
        decoder: Box::new(decoder),
        quality,
        stream_duration_ms: stream.duration_ms,
        buffered_bytes,
        total_bytes,
    })
}

fn decode_worker_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<AudioCommand>,
    shared: WorkerShared,
    initial_settings: AppSettings,
) {
    // Pre-open audio device once at startup so first click has zero WASAPI init latency.
    let (mut output, mut producer, mut rt_flags) = match CpalAudioOutput::open_default() {
        Ok((out, prod, flags)) => (Some(out), Some(prod), Some(flags)),
        Err(e) => {
            warn!("audio output unavailable at startup: {e}");
            (None, None, None)
        }
    };

    let mut queue = PlaybackQueue::default();
    let mut settings = initial_settings;
    let mut muted = false;
    let mut quality_pref = settings.quality_pref;

    let mut current: Option<PreparedTrack> = None;
    let mut preloaded: Option<PreparedTrack> = None;
    let mut preload_rx: Option<mpsc::UnboundedReceiver<Result<PreparedTrack, SonoraError>>> = None;
    let mut prewarm_started_for: Option<String> = None;

    let mut dsp: Option<DspChain> = None;
    let mut fft = SpectrumAnalyzer::new(48_000);
    let mut playback_state = PlaybackState::Idle;
    let mut base_pos_ms: u64 = 0;
    let mut clip_bypass = false;

    let mut raw_buf = Vec::<f32>::with_capacity(8192);
    let mut processed_buf = Vec::<f32>::with_capacity(8192);
    let mut next_raw_buf = Vec::<f32>::with_capacity(8192);
    let mut pending_samples = Vec::<f32>::with_capacity(16384);
    let mut pending_cursor: usize = 0;

    let ensure_output = |output: &mut Option<CpalAudioOutput>,
                         producer: &mut Option<Producer<f32>>,
                         rt_flags: &mut Option<Arc<RealtimeFlags>>|
     -> u32 {
        if output.is_none() {
            match CpalAudioOutput::open_default() {
                Ok((out, prod, flags)) => {
                    let sr = out.sample_rate;
                    *output = Some(out);
                    *producer = Some(prod);
                    *rt_flags = Some(flags);
                    return sr;
                }
                Err(e) => {
                    warn!("audio output unavailable: {e}");
                    return 48_000;
                }
            }
        }
        output.as_ref().map(|o| o.sample_rate).unwrap_or(48_000)
    };

    let make_snapshot = |state: PlaybackState,
                         cur: &Option<PreparedTrack>,
                         pos_ms: u64,
                         buf_ms: u64,
                         dur_ms: u64,
                         vol: f32,
                         is_muted: bool,
                         err: Option<String>| PlaybackSnapshot {
        state,
        track_key: cur.as_ref().map(|p| format!("{}:{}", p.track.bvid, p.track.cid)),
        position_ms: pos_ms,
        duration_ms: dur_ms,
        buffered_ms: buf_ms,
        quality: cur.as_ref().map(|p| p.quality.clone()),
        volume: vol,
        muted: is_muted,
        current_track: cur.as_ref().map(|p| p.track.clone()),
        error_message: err,
    };

    let make_buffering_snapshot = |track: &PlayableTrack, start_ms: u64, vol: f32, is_muted: bool| PlaybackSnapshot {
        state: PlaybackState::Buffering,
        track_key: Some(format!("{}:{}", track.bvid, track.cid)),
        position_ms: start_ms,
        duration_ms: (track.duration_sec.max(0) as u64) * 1000,
        buffered_ms: 0,
        quality: None,
        volume: vol,
        muted: is_muted,
        current_track: Some(track.clone()),
        error_message: None,
    };

    let start_prepared = |prepared: PreparedTrack,
                          start_ms: u64,
                          clip_bypass: bool,
                          settings: &AppSettings,
                          muted: bool,
                          output: &mut Option<CpalAudioOutput>,
                          producer: &mut Option<Producer<f32>>,
                          rt_flags: &mut Option<Arc<RealtimeFlags>>,
                          dsp: &mut Option<DspChain>,
                          fft: &mut SpectrumAnalyzer,
                          base_pos_ms: &mut u64,
                          pending_samples: &mut Vec<f32>,
                          pending_cursor: &mut usize,
                          playback_state: &mut PlaybackState,
                          prewarm_started_for: &mut Option<String>,
                          preloaded: &mut Option<PreparedTrack>,
                          preload_rx: &mut Option<mpsc::UnboundedReceiver<Result<PreparedTrack, SonoraError>>>| {
        let mut p = prepared;
        let out_sr = ensure_output(output, producer, rt_flags);
        let dur_ms = p
            .decoder
            .duration_ms()
            .filter(|&d| d > 0)
            .or_else(|| (p.stream_duration_ms > 0).then_some(p.stream_duration_ms))
            .unwrap_or_else(|| (p.track.duration_sec.max(0) as u64) * 1000);
        let effective_start_ms = if start_ms == 0 && !clip_bypass && !p.track.clip_segments.is_empty() {
            if dur_ms > 500 {
                p.track.clip_segments[0].start_ms.min(dur_ms.saturating_sub(500))
            } else {
                p.track.clip_segments[0].start_ms
            }
        } else {
            start_ms
        };
        if effective_start_ms > 0 {
            if let Err(e) = p.decoder.seek_ms(effective_start_ms) {
                warn!("initial seek to {effective_start_ms}ms failed: {e}");
            }
        }
        *dsp = Some(DspChain::new(
            p.decoder.sample_rate(),
            out_sr,
            settings.eq.clone(),
            settings.loudness_norm,
            settings.volume,
        ));
        if let Some(ref mut d) = dsp {
            d.set_muted(muted);
        }
        fft.set_sample_rate(out_sr);
        fft.reset();

        pending_samples.clear();
        *pending_cursor = 0;
        *base_pos_ms = effective_start_ms;
        *prewarm_started_for = None;
        *preloaded = None;
        *preload_rx = None;

        if let Some(ref flags) = rt_flags {
            flags.played_frames.store(0, Ordering::Relaxed);
            flags.is_playing.store(true, Ordering::Relaxed);
        }
        *playback_state = PlaybackState::Playing;

        if p.quality.is_fallback {
            let _ = shared.events_tx.send(EngineEvent::QualityFallback {
                track_key: format!("{}:{}", p.track.bvid, p.track.cid),
                codec_label: p.quality.codec_label.clone(),
            });
        }
        let started_track = p.track.clone();
        let cur_opt = Some(p);
        let snap = make_snapshot(
            PlaybackState::Playing,
            &cur_opt,
            effective_start_ms,
            effective_start_ms,
            dur_ms,
            settings.volume,
            muted,
            None,
        );
        // Publish Playing snapshot BEFORE TrackStarted so UI exits buffering immediately.
        shared.publish_state(snap);
        let _ = shared.events_tx.send(EngineEvent::TrackStarted(started_track));
        cur_opt
    };

    loop {
        // 1. Drain pending commands.
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                AudioCommand::LoadAndPlay {
                    track,
                    start_ms,
                    quality_pref: pref,
                } => {
                    quality_pref = pref;
                    queue.set_single(track.clone());
                    shared.publish_queue(queue.snapshot());
                    if let Some(ref flags) = rt_flags {
                        flags.is_playing.store(false, Ordering::Relaxed);
                    }
                    pending_samples.clear();
                    pending_cursor = 0;
                    playback_state = PlaybackState::Buffering;
                    shared.publish_state(make_buffering_snapshot(
                        &track,
                        start_ms,
                        settings.volume,
                        muted,
                    ));
                    match prepare_track(&shared, track, pref) {
                        Ok(prep) => {
                            current = start_prepared(
                                prep,
                                start_ms,
                                clip_bypass,
                                &settings,
                                muted,
                                &mut output,
                                &mut producer,
                                &mut rt_flags,
                                &mut dsp,
                                &mut fft,
                                &mut base_pos_ms,
                                &mut pending_samples,
                                &mut pending_cursor,
                                &mut playback_state,
                                &mut prewarm_started_for,
                                &mut preloaded,
                                &mut preload_rx,
                            );
                        }
                        Err(e) => {
                            error!("failed to load track: {e}");
                            playback_state = PlaybackState::Error;
                            let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                            shared.publish_state(make_snapshot(
                                PlaybackState::Error,
                                &current,
                                0,
                                0,
                                0,
                                settings.volume,
                                muted,
                                Some(e.to_string()),
                            ));
                        }
                    }
                }
                AudioCommand::PlayQueue {
                    tracks,
                    start_index,
                    quality_pref: pref,
                } => {
                    quality_pref = pref;
                    queue.replace(tracks, start_index);
                    shared.publish_queue(queue.snapshot());
                    if let Some(track) = queue.current().cloned() {
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(false, Ordering::Relaxed);
                        }
                        pending_samples.clear();
                        pending_cursor = 0;
                        playback_state = PlaybackState::Buffering;
                        shared.publish_state(make_buffering_snapshot(
                            &track,
                            0,
                            settings.volume,
                            muted,
                        ));
                        match prepare_track(&shared, track, pref) {
                            Ok(prep) => {
                                current = start_prepared(
                                    prep,
                                    0,
                                    clip_bypass,
                                    &settings,
                                    muted,
                                    &mut output,
                                    &mut producer,
                                    &mut rt_flags,
                                    &mut dsp,
                                    &mut fft,
                                    &mut base_pos_ms,
                                    &mut pending_samples,
                                    &mut pending_cursor,
                                    &mut playback_state,
                                    &mut prewarm_started_for,
                                    &mut preloaded,
                                    &mut preload_rx,
                                );
                            }
                            Err(e) => {
                                playback_state = PlaybackState::Error;
                                let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                                shared.publish_state(make_snapshot(
                                    PlaybackState::Error,
                                    &current,
                                    0,
                                    0,
                                    0,
                                    settings.volume,
                                    muted,
                                    Some(e.to_string()),
                                ));
                            }
                        }
                    }
                }
                AudioCommand::JumpQueue(idx) => {
                    if let Some(track) = queue.jump_to_item(idx) {
                        shared.publish_queue(queue.snapshot());
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(false, Ordering::Relaxed);
                        }
                        pending_samples.clear();
                        pending_cursor = 0;
                        playback_state = PlaybackState::Buffering;
                        shared.publish_state(make_buffering_snapshot(
                            &track,
                            0,
                            settings.volume,
                            muted,
                        ));
                        match prepare_track(&shared, track, quality_pref) {
                            Ok(prep) => {
                                current = start_prepared(
                                    prep,
                                    0,
                                    clip_bypass,
                                    &settings,
                                    muted,
                                    &mut output,
                                    &mut producer,
                                    &mut rt_flags,
                                    &mut dsp,
                                    &mut fft,
                                    &mut base_pos_ms,
                                    &mut pending_samples,
                                    &mut pending_cursor,
                                    &mut playback_state,
                                    &mut prewarm_started_for,
                                    &mut preloaded,
                                    &mut preload_rx,
                                );
                            }
                            Err(e) => {
                                playback_state = PlaybackState::Error;
                                let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                                shared.publish_state(make_snapshot(
                                    PlaybackState::Error,
                                    &current,
                                    0,
                                    0,
                                    0,
                                    settings.volume,
                                    muted,
                                    Some(e.to_string()),
                                ));
                            }
                        }
                    }
                }
                AudioCommand::Next => {
                    if let Some(track) = queue.advance_next(true) {
                        shared.publish_queue(queue.snapshot());
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(false, Ordering::Relaxed);
                        }
                        pending_samples.clear();
                        pending_cursor = 0;
                        playback_state = PlaybackState::Buffering;
                        shared.publish_state(make_buffering_snapshot(
                            &track,
                            0,
                            settings.volume,
                            muted,
                        ));
                        let next_prep = preloaded
                            .take()
                            .filter(|p| p.track.bvid == track.bvid && p.track.cid == track.cid)
                            .map(Ok)
                            .unwrap_or_else(|| prepare_track(&shared, track, quality_pref));
                        match next_prep {
                            Ok(prep) => {
                                current = start_prepared(
                                    prep,
                                    0,
                                    clip_bypass,
                                    &settings,
                                    muted,
                                    &mut output,
                                    &mut producer,
                                    &mut rt_flags,
                                    &mut dsp,
                                    &mut fft,
                                    &mut base_pos_ms,
                                    &mut pending_samples,
                                    &mut pending_cursor,
                                    &mut playback_state,
                                    &mut prewarm_started_for,
                                    &mut preloaded,
                                    &mut preload_rx,
                                );
                            }
                            Err(e) => {
                                playback_state = PlaybackState::Error;
                                let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                                shared.publish_state(make_snapshot(
                                    PlaybackState::Error,
                                    &current,
                                    0,
                                    0,
                                    0,
                                    settings.volume,
                                    muted,
                                    Some(e.to_string()),
                                ));
                            }
                        }
                    }
                }
                AudioCommand::Prev => {
                    if let Some(track) = queue.advance_prev() {
                        shared.publish_queue(queue.snapshot());
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(false, Ordering::Relaxed);
                        }
                        pending_samples.clear();
                        pending_cursor = 0;
                        playback_state = PlaybackState::Buffering;
                        shared.publish_state(make_buffering_snapshot(
                            &track,
                            0,
                            settings.volume,
                            muted,
                        ));
                        match prepare_track(&shared, track, quality_pref) {
                            Ok(prep) => {
                                current = start_prepared(
                                    prep,
                                    0,
                                    clip_bypass,
                                    &settings,
                                    muted,
                                    &mut output,
                                    &mut producer,
                                    &mut rt_flags,
                                    &mut dsp,
                                    &mut fft,
                                    &mut base_pos_ms,
                                    &mut pending_samples,
                                    &mut pending_cursor,
                                    &mut playback_state,
                                    &mut prewarm_started_for,
                                    &mut preloaded,
                                    &mut preload_rx,
                                );
                            }
                            Err(e) => {
                                playback_state = PlaybackState::Error;
                                let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                                shared.publish_state(make_snapshot(
                                    PlaybackState::Error,
                                    &current,
                                    0,
                                    0,
                                    0,
                                    settings.volume,
                                    muted,
                                    Some(e.to_string()),
                                ));
                            }
                        }
                    }
                }
                AudioCommand::TogglePause => {
                    if playback_state == PlaybackState::Playing {
                        playback_state = PlaybackState::Paused;
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(false, Ordering::Relaxed);
                        }
                    } else if playback_state == PlaybackState::Paused && current.is_some() {
                        playback_state = PlaybackState::Playing;
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(true, Ordering::Relaxed);
                        }
                    }
                    let pos = shared.position_ms.load(Ordering::Relaxed);
                    let buf = shared.buffered_ms.load(Ordering::Relaxed);
                    let dur = shared.duration_ms.load(Ordering::Relaxed);
                    shared.publish_state(make_snapshot(
                        playback_state,
                        &current,
                        pos,
                        buf,
                        dur,
                        settings.volume,
                        muted,
                        None,
                    ));
                }
                AudioCommand::Pause => {
                    if playback_state == PlaybackState::Playing {
                        playback_state = PlaybackState::Paused;
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(false, Ordering::Relaxed);
                        }
                        let pos = shared.position_ms.load(Ordering::Relaxed);
                        let buf = shared.buffered_ms.load(Ordering::Relaxed);
                        let dur = shared.duration_ms.load(Ordering::Relaxed);
                        shared.publish_state(make_snapshot(
                            playback_state,
                            &current,
                            pos,
                            buf,
                            dur,
                            settings.volume,
                            muted,
                            None,
                        ));
                    }
                }
                AudioCommand::Resume => {
                    if playback_state == PlaybackState::Paused && current.is_some() {
                        playback_state = PlaybackState::Playing;
                        if let Some(ref flags) = rt_flags {
                            flags.is_playing.store(true, Ordering::Relaxed);
                        }
                        let pos = shared.position_ms.load(Ordering::Relaxed);
                        let buf = shared.buffered_ms.load(Ordering::Relaxed);
                        let dur = shared.duration_ms.load(Ordering::Relaxed);
                        shared.publish_state(make_snapshot(
                            playback_state,
                            &current,
                            pos,
                            buf,
                            dur,
                            settings.volume,
                            muted,
                            None,
                        ));
                    }
                }
                AudioCommand::Seek(ms) => {
                    if let Some(ref mut cur) = current {
                        let target_ms = if !clip_bypass && !cur.track.clip_segments.is_empty() {
                            match evaluate_clip_position(ms, &cur.track.clip_segments) {
                                ClipAction::Continue => ms,
                                ClipAction::JumpTo(next_start) => next_start,
                                ClipAction::EndTrack => {
                                    let last = cur.track.clip_segments.last().unwrap();
                                    last.end_ms.saturating_sub(1000).max(last.start_ms)
                                }
                            }
                        } else {
                            ms
                        };
                        if let Err(e) = cur.decoder.seek_ms(target_ms) {
                            warn!("seek error: {e}");
                        } else {
                            base_pos_ms = target_ms;
                            pending_samples.clear();
                            pending_cursor = 0;
                            if let Some(ref mut d) = dsp {
                                d.reset_state();
                            }
                            if let Some(ref flags) = rt_flags {
                                flags.played_frames.store(0, Ordering::Relaxed);
                            }
                            shared.position_ms.store(target_ms, Ordering::Relaxed);
                            let dur = shared.duration_ms.load(Ordering::Relaxed);
                            let buf = shared.buffered_ms.load(Ordering::Relaxed);
                            shared.publish_state(make_snapshot(
                                playback_state,
                                &current,
                                target_ms,
                                buf,
                                dur,
                                settings.volume,
                                muted,
                                None,
                            ));
                        }
                    }
                }
                AudioCommand::SetVolume(vol) => {
                    settings.volume = vol.clamp(0.0, 1.0);
                    if let Some(ref mut d) = dsp {
                        d.set_volume(settings.volume);
                    }
                    let pos = shared.position_ms.load(Ordering::Relaxed);
                    let buf = shared.buffered_ms.load(Ordering::Relaxed);
                    let dur = shared.duration_ms.load(Ordering::Relaxed);
                    shared.publish_state(make_snapshot(
                        playback_state,
                        &current,
                        pos,
                        buf,
                        dur,
                        settings.volume,
                        muted,
                        None,
                    ));
                }
                AudioCommand::SetMute(m) => {
                    muted = m;
                    if let Some(ref mut d) = dsp {
                        d.set_muted(muted);
                    }
                    let pos = shared.position_ms.load(Ordering::Relaxed);
                    let buf = shared.buffered_ms.load(Ordering::Relaxed);
                    let dur = shared.duration_ms.load(Ordering::Relaxed);
                    shared.publish_state(make_snapshot(
                        playback_state,
                        &current,
                        pos,
                        buf,
                        dur,
                        settings.volume,
                        muted,
                        None,
                    ));
                }
                AudioCommand::SetMode(mode) => {
                    queue.set_mode(mode);
                    shared.publish_queue(queue.snapshot());
                }
                AudioCommand::SetQualityPref(pref) => {
                    quality_pref = pref;
                    settings.quality_pref = pref;
                }
                AudioCommand::SetEq(eq) => {
                    settings.eq = eq.clone();
                    if let Some(ref mut d) = dsp {
                        d.set_eq(eq);
                    }
                }
                AudioCommand::SetLoudnessNorm(enabled) => {
                    settings.loudness_norm = enabled;
                    if let Some(ref mut d) = dsp {
                        d.set_loudness_norm(enabled);
                    }
                }
                AudioCommand::SetCrossfadeSecs(secs) => {
                    settings.crossfade_secs = secs.clamp(0.0, 12.0);
                }
                AudioCommand::SetSpectrumSubscribed(sub) => {
                    shared.spectrum_subscribed.store(sub, Ordering::Relaxed);
                }
                AudioCommand::SetActiveClip {
                    bvid,
                    cid,
                    segments,
                } => {
                    let normalized = normalize_clip_segments(segments);
                    if let Some(ref mut cur) = current {
                        if cur.track.bvid == bvid
                            && (cid == 0 || cur.track.cid == 0 || cur.track.cid == cid)
                        {
                            cur.track.clip_segments = normalized;
                            let pos = shared.position_ms.load(Ordering::Relaxed);
                            let buf = shared.buffered_ms.load(Ordering::Relaxed);
                            let dur = shared.duration_ms.load(Ordering::Relaxed);
                            shared.publish_state(make_snapshot(
                                playback_state,
                                &current,
                                pos,
                                buf,
                                dur,
                                settings.volume,
                                muted,
                                None,
                            ));
                        }
                    }
                }
                AudioCommand::SetClipBypass(bypass) => {
                    clip_bypass = bypass;
                }
                AudioCommand::Stop => {
                    playback_state = PlaybackState::Idle;
                    current = None;
                    pending_samples.clear();
                    pending_cursor = 0;
                    if let Some(ref flags) = rt_flags {
                        flags.is_playing.store(false, Ordering::Relaxed);
                    }
                    shared.publish_state(make_snapshot(
                        PlaybackState::Idle,
                        &None,
                        0,
                        0,
                        0,
                        settings.volume,
                        muted,
                        None,
                    ));
                }
            }
        }

        // 2. Collect finished background gapless prewarm result.
        if let Some(ref mut rx) = preload_rx {
            if let Ok(res) = rx.try_recv() {
                match res {
                    Ok(p) => {
                        info!("gapless prewarm ready: {}", p.track.bvid);
                        preloaded = Some(p);
                    }
                    Err(e) => warn!("gapless prewarm failed: {e}"),
                }
                preload_rx = None;
            }
        }

        // 3. When playing, push decoded DSP frames into lock-free ring buffer.
        if playback_state == PlaybackState::Playing {
            let out_sr = output.as_ref().map(|o| o.sample_rate).unwrap_or(48_000);
            if let Some(ref flags) = rt_flags {
                shared
                    .underrun_count
                    .store(flags.underrun_count.load(Ordering::Relaxed), Ordering::Relaxed);
                let played = flags.played_frames.load(Ordering::Relaxed);
                let live_pos = base_pos_ms + (played as u128 * 1000 / out_sr.max(1) as u128) as u64;
                let dur = shared.duration_ms.load(Ordering::Relaxed);
                shared.position_ms.store(live_pos.min(dur.max(live_pos)), Ordering::Relaxed);

                if let Some(ref cur) = current {
                    let b_bytes = cur.buffered_bytes.load(Ordering::Relaxed);
                    if cur.total_bytes > 0 && dur > 0 {
                        let b_ms = (b_bytes as u128 * dur as u128 / cur.total_bytes as u128) as u64;
                        shared.buffered_ms.store(b_ms.min(dur), Ordering::Relaxed);
                    }

                    // 15s Gapless prewarm trigger (respecting clipped end time when active).
                    let effective_end_ms = if !clip_bypass {
                        cur.track
                            .clip_segments
                            .last()
                            .map(|s| s.end_ms.min(dur.max(s.end_ms)))
                            .unwrap_or(dur)
                    } else {
                        dur
                    };
                    let remaining_ms = effective_end_ms.saturating_sub(live_pos);
                    if effective_end_ms > 0 && remaining_ms <= 15_000 {
                        if let Some(next_track) = queue.peek_next() {
                            let key = format!("{}:{}", next_track.bvid, next_track.cid);
                            if prewarm_started_for.as_deref() != Some(key.as_str()) {
                                prewarm_started_for = Some(key);
                                let (tx, rx) = mpsc::unbounded_channel();
                                preload_rx = Some(rx);
                                let cache_dir = shared.audio_cache_dir.clone();
                                let resolver = shared.resolver.clone();
                                let http_client = shared.http_client.clone();
                                let rt = shared.runtime.clone();
                                let pref = quality_pref;
                                thread::spawn(move || {
                                    let dummy = PrewarmCtx { cache_dir, resolver, http_client, rt };
                                    let _ = tx.send(dummy.prepare(next_track, pref));
                                });
                            }
                        }
                    }
                }
            }

            // Enforce active clip segments before decoding/flushing next frames.
            let mut clip_triggered_end = false;
            if let Some(ref mut cur) = current {
                if !clip_bypass && !cur.track.clip_segments.is_empty() {
                    let live_pos = shared.position_ms.load(Ordering::Relaxed);
                    match evaluate_clip_position(live_pos, &cur.track.clip_segments) {
                        ClipAction::Continue => {}
                        ClipAction::JumpTo(target_ms) => {
                            if cur.decoder.seek_ms(target_ms).is_ok() {
                                base_pos_ms = target_ms;
                                pending_samples.clear();
                                pending_cursor = 0;
                                if let Some(ref mut d) = dsp {
                                    d.reset_state();
                                }
                                if let Some(ref flags) = rt_flags {
                                    flags.played_frames.store(0, Ordering::Relaxed);
                                }
                                shared.position_ms.store(target_ms, Ordering::Relaxed);
                            }
                        }
                        ClipAction::EndTrack => {
                            clip_triggered_end = true;
                        }
                    }
                }
            }

            if clip_triggered_end {
                pending_samples.clear();
                pending_cursor = 0;
                if let Some(next_track) = queue.advance_next(false) {
                    shared.publish_queue(queue.snapshot());
                    let preloaded_hit = preloaded
                        .take()
                        .filter(|p| p.track.bvid == next_track.bvid && p.track.cid == next_track.cid);
                    let next_prep = match preloaded_hit {
                        Some(p) => Ok(p),
                        None => {
                            // Stop realtime callback before network fetch so underrun_count doesn't spike.
                            if let Some(ref flags) = rt_flags {
                                flags.is_playing.store(false, Ordering::Relaxed);
                            }
                            playback_state = PlaybackState::Buffering;
                            shared.publish_state(make_buffering_snapshot(
                                &next_track,
                                0,
                                settings.volume,
                                muted,
                            ));
                            prepare_track(&shared, next_track, quality_pref)
                        }
                    };
                    match next_prep {
                        Ok(prep) => {
                            current = start_prepared(
                                prep,
                                0,
                                clip_bypass,
                                &settings,
                                muted,
                                &mut output,
                                &mut producer,
                                &mut rt_flags,
                                &mut dsp,
                                &mut fft,
                                &mut base_pos_ms,
                                &mut pending_samples,
                                &mut pending_cursor,
                                &mut playback_state,
                                &mut prewarm_started_for,
                                &mut preloaded,
                                &mut preload_rx,
                            );
                        }
                        Err(e) => {
                            playback_state = PlaybackState::Idle;
                            current = None;
                            let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                        }
                    }
                } else {
                    playback_state = PlaybackState::Idle;
                    if let Some(ref flags) = rt_flags {
                        flags.is_playing.store(false, Ordering::Relaxed);
                    }
                    shared.publish_state(make_snapshot(
                        PlaybackState::Idle,
                        &current,
                        0,
                        0,
                        shared.duration_ms.load(Ordering::Relaxed),
                        settings.volume,
                        muted,
                        None,
                    ));
                }
                continue;
            }

            // Flush any leftover processed samples into rtrb ring buffer.
            if let Some(ref mut prod) = producer {
                while pending_cursor < pending_samples.len() && prod.slots() >= 2 {
                    let _ = prod.push(pending_samples[pending_cursor]);
                    let _ = prod.push(pending_samples[pending_cursor + 1]);
                    pending_cursor += 2;
                }
                if pending_cursor >= pending_samples.len() {
                    pending_samples.clear();
                    pending_cursor = 0;

                    let mut reached_eof = false;
                    if let (Some(ref mut cur), Some(ref mut d)) = (&mut current, &mut dsp) {
                        match cur.decoder.decode_stereo_f32(&mut raw_buf) {
                            Ok(DecodeStatus::Frames(_)) => {
                                d.process_stereo(&raw_buf, &mut processed_buf);

                                // Optional Equal-Power Crossfade blend during the final N seconds.
                                let dur = shared.duration_ms.load(Ordering::Relaxed);
                                let pos = shared.position_ms.load(Ordering::Relaxed);
                                let xf_ms = (settings.crossfade_secs * 1000.0) as u64;
                                if xf_ms >= 200 && dur > xf_ms && dur.saturating_sub(pos) <= xf_ms {
                                    if let Some(ref mut next_p) = preloaded {
                                        if let Ok(DecodeStatus::Frames(_)) =
                                            next_p.decoder.decode_stereo_f32(&mut next_raw_buf)
                                        {
                                            let t = 1.0 - (dur.saturating_sub(pos) as f32 / xf_ms as f32);
                                            let (out_g, in_g) = equal_power_gains(t);
                                            let mix_len = processed_buf.len().min(next_raw_buf.len());
                                            for i in 0..mix_len {
                                                processed_buf[i] =
                                                    processed_buf[i] * out_g + next_raw_buf[i] * in_g;
                                            }
                                        }
                                    }
                                }

                                if shared.spectrum_subscribed.load(Ordering::Relaxed) && !processed_buf.is_empty() {
                                    let bands = fft.push_stereo(&processed_buf);
                                    if let Ok(mut g) = shared.spectrum.lock() {
                                        *g = bands;
                                    }
                                }
                                pending_samples.extend_from_slice(&processed_buf);
                            }
                            Ok(DecodeStatus::Eof) => {
                                reached_eof = true;
                            }
                            Err(e) => {
                                warn!("decode error: {e}");
                                reached_eof = true;
                            }
                        }
                    }

                    if reached_eof {
                        if let Some(next_track) = queue.advance_next(false) {
                            shared.publish_queue(queue.snapshot());
                            let preloaded_hit = preloaded
                                .take()
                                .filter(|p| p.track.bvid == next_track.bvid && p.track.cid == next_track.cid);
                            let next_prep = match preloaded_hit {
                                Some(p) => Ok(p),
                                None => {
                                    // Stop realtime callback before network fetch so underrun_count doesn't spike.
                                    if let Some(ref flags) = rt_flags {
                                        flags.is_playing.store(false, Ordering::Relaxed);
                                    }
                                    playback_state = PlaybackState::Buffering;
                                    shared.publish_state(make_buffering_snapshot(
                                        &next_track,
                                        0,
                                        settings.volume,
                                        muted,
                                    ));
                                    prepare_track(&shared, next_track, quality_pref)
                                }
                            };
                            match next_prep {
                                Ok(prep) => {
                                    current = start_prepared(
                                        prep,
                                        0,
                                        clip_bypass,
                                        &settings,
                                        muted,
                                        &mut output,
                                        &mut producer,
                                        &mut rt_flags,
                                        &mut dsp,
                                        &mut fft,
                                        &mut base_pos_ms,
                                        &mut pending_samples,
                                        &mut pending_cursor,
                                        &mut playback_state,
                                        &mut prewarm_started_for,
                                        &mut preloaded,
                                        &mut preload_rx,
                                    );
                                }
                                Err(e) => {
                                    playback_state = PlaybackState::Idle;
                                    current = None;
                                    let _ = shared.events_tx.send(EngineEvent::Error(e.to_string()));
                                }
                            }
                        } else {
                            playback_state = PlaybackState::Idle;
                            if let Some(ref flags) = rt_flags {
                                flags.is_playing.store(false, Ordering::Relaxed);
                            }
                            shared.publish_state(make_snapshot(
                                PlaybackState::Idle,
                                &current,
                                0,
                                0,
                                shared.duration_ms.load(Ordering::Relaxed),
                                settings.volume,
                                muted,
                                None,
                            ));
                        }
                    }
                } else {
                    // Ring buffer is comfortably full; yield briefly so CPU stays minimal.
                    thread::sleep(Duration::from_millis(6));
                }
            } else {
                // Headless fallback if no audio output device exists.
                thread::sleep(Duration::from_millis(20));
            }
        } else {
            thread::sleep(Duration::from_millis(12));
        }
    }
}

struct PrewarmCtx {
    cache_dir: PathBuf,
    resolver: Arc<dyn StreamResolver>,
    http_client: reqwest::Client,
    rt: tokio::runtime::Handle,
}

impl PrewarmCtx {
    fn prepare(&self, mut track: PlayableTrack, pref: AudioQualityPref) -> Result<PreparedTrack, SonoraError> {
        if let Ok(Some(segs)) = self
            .rt
            .block_on(self.resolver.load_clip(track.bvid.clone(), track.cid))
        {
            track.clip_segments = normalize_clip_segments(segs);
        } else if !track.clip_segments.is_empty() {
            track.clip_segments = normalize_clip_segments(track.clip_segments);
        }
        let stream = self
            .rt
            .block_on(self.resolver.resolve(track.bvid.clone(), track.cid, pref))?;
        let cache_key = format!("{}_{}_{}", track.bvid, track.cid, stream.quality.codec_id);
        let source = ChunkedHttpSource::open(
            self.rt.clone(),
            ChunkedHttpSourceConfig {
                cache_key,
                cache_dir: self.cache_dir.clone(),
                urls: stream.urls,
                refresh_urls: None,
                http_client: Some(self.http_client.clone()),
            },
        )?;
        let buffered_bytes = source.buffered_bytes_handle();
        let seekable = source.seekable_handle();
        let total_bytes = source.total_len();
        let decoder = SymphoniaDecoder::open_with_seekable_flag(
            Box::new(source),
            Some("m4s"),
            Some(seekable),
        )?;
        let mut quality = stream.quality;
        quality.sample_rate = decoder.sample_rate();
        Ok(PreparedTrack {
            track,
            decoder: Box::new(decoder),
            quality,
            stream_duration_ms: stream.duration_ms,
            buffered_bytes,
            total_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_position_state_machine_handles_all_cases() {
        assert_eq!(evaluate_clip_position(5_000, &[]), ClipAction::Continue);

        let segs = vec![
            TrackClipSegment { start_ms: 10_000, end_ms: 30_000 },
            TrackClipSegment { start_ms: 50_000, end_ms: 80_000 },
        ];
        assert_eq!(evaluate_clip_position(0, &segs), ClipAction::JumpTo(10_000));
        assert_eq!(evaluate_clip_position(9_999, &segs), ClipAction::JumpTo(10_000));
        assert_eq!(evaluate_clip_position(10_000, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(29_999, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(30_000, &segs), ClipAction::JumpTo(50_000));
        assert_eq!(evaluate_clip_position(45_000, &segs), ClipAction::JumpTo(50_000));
        assert_eq!(evaluate_clip_position(50_000, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(79_999, &segs), ClipAction::Continue);
        assert_eq!(evaluate_clip_position(80_000, &segs), ClipAction::EndTrack);
        assert_eq!(evaluate_clip_position(120_000, &segs), ClipAction::EndTrack);
    }
}
