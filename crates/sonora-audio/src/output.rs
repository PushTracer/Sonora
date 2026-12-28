use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use rtrb::{Consumer, Producer, RingBuffer};
use sonora_shared::{AudioDeviceInfo, SonoraError};
use tracing::{info, warn};

/// A complete atomic stereo audio frame tagged with a playback generation so manual track
/// switches and seeks drop stale frames lock-free without stereo channel desynchronization.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TaggedStereoFrame {
    pub l: f32,
    pub r: f32,
    pub generation: u64,
}

/// Shared atomic telemetry updated by the realtime `cpal` callback with zero locks and zero allocs.
#[derive(Debug)]
pub struct RealtimeFlags {
    pub is_playing: AtomicBool,
    pub active_generation: AtomicU64,
    pub played_frames: AtomicU64,
    track_origin: AtomicU64,
    pub listen_frames: AtomicU64,
    pub underrun_events: AtomicU64,
    pub underrun_count: AtomicU64,
    pub draining_eof: AtomicBool,
    pub eof_drained: AtomicBool,
    /// Set atomically by the OS stream error callback (e.g. headphones unplugged / WASAPI invalidated).
    pub stream_error: AtomicBool,
}

impl Default for RealtimeFlags {
    fn default() -> Self {
        Self {
            is_playing: AtomicBool::new(false),
            active_generation: AtomicU64::new(1),
            played_frames: AtomicU64::new(0),
            track_origin: AtomicU64::new(0),
            listen_frames: AtomicU64::new(0),
            underrun_events: AtomicU64::new(0),
            underrun_count: AtomicU64::new(0),
            draining_eof: AtomicBool::new(false),
            eof_drained: AtomicBool::new(false),
            stream_error: AtomicBool::new(false),
        }
    }
}

impl RealtimeFlags {
    /// Atomically bumps the playback generation to discard any queued pre-switch/pre-seek frames
    /// on the realtime consumer side without locking or reallocating, and resets clock/EOF flags.
    pub fn flush_generation(&self) -> u64 {
        let next = self.active_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.played_frames.store(0, Ordering::Release);
        self.track_origin.store(0, Ordering::Release);
        self.draining_eof.store(false, Ordering::Release);
        self.eof_drained.store(false, Ordering::Release);
        next
    }

    // Only the engine worker reads/writes the origin. A crossfade must not
    // reset the callback counter while old frames are still in the output ring.
    pub(crate) fn start_mixed_track(&self, queued: u64, mixed: u64) {
        let end = self
            .played_frames
            .load(Ordering::Acquire)
            .saturating_add(queued);
        self.track_origin
            .store(end.saturating_sub(mixed), Ordering::Release);
    }

    pub(crate) fn track_frames(&self) -> u64 {
        self.played_frames
            .load(Ordering::Acquire)
            .saturating_sub(self.track_origin.load(Ordering::Acquire))
    }

    pub fn current_generation(&self) -> u64 {
        self.active_generation.load(Ordering::Acquire)
    }
}

/// Live opened output stream (real `cpal::Stream` or deterministic mock stream in tests).
/// Owned exclusively by the single decode/output worker thread.
pub struct OpenedAudioOutput {
    _handle: Box<dyn std::any::Any>,
    pub producer: Producer<TaggedStereoFrame>,
    pub flags: Arc<RealtimeFlags>,
    /// Populated ONLY by the out-of-band OS error callback (never touched in the audio callback).
    pub last_stream_error: Arc<Mutex<Option<String>>>,
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
}

impl OpenedAudioOutput {
    pub fn from_parts(
        handle: Box<dyn std::any::Any>,
        producer: Producer<TaggedStereoFrame>,
        flags: Arc<RealtimeFlags>,
        last_stream_error: Arc<Mutex<Option<String>>>,
        device_name: String,
        sample_rate: u32,
        channels: u16,
    ) -> Self {
        Self {
            _handle: handle,
            producer,
            flags,
            last_stream_error,
            device_name,
            sample_rate,
            channels,
        }
    }

    pub fn take_stream_error(&self) -> Option<String> {
        if !self.flags.stream_error.load(Ordering::Acquire) {
            return None;
        }
        let msg = self
            .last_stream_error
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| "audio output device disconnected".into());
        Some(msg)
    }
}

/// Abstracts OS audio device enumeration and stream creation so A03 hotplug, device switch,
/// and no-device error paths are 100% testable without physical hardware.
pub trait AudioOutputFactory: Send + Sync + 'static {
    fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>, SonoraError>;
    fn default_device_name(&self) -> Option<String>;
    fn open(&self, preferred_device_id: Option<&str>) -> Result<OpenedAudioOutput, SonoraError>;
}

/// Production `cpal` output factory (WASAPI on Windows, CoreAudio on macOS, ALSA/Pulse on Linux).
#[derive(Debug, Default, Clone, Copy)]
pub struct CpalOutputFactory;

impl AudioOutputFactory for CpalOutputFactory {
    fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>, SonoraError> {
        let host = cpal::default_host();
        let default_name = host.default_output_device().and_then(|d| d.name().ok());
        let devices = host
            .output_devices()
            .map_err(|e| SonoraError::Audio(format!("failed to enumerate output devices: {e}")))?;

        let mut list = Vec::new();
        for dev in devices {
            let Ok(name) = dev.name() else {
                continue;
            };
            let cfg = dev.default_output_config().ok();
            let is_default = default_name.as_deref() == Some(name.as_str());
            list.push(AudioDeviceInfo {
                id: name.clone(),
                name,
                is_default,
                sample_rate: cfg.as_ref().map(|c| c.sample_rate().0),
                channels: cfg.as_ref().map(|c| c.channels()),
            });
        }
        // Keep default device first for clean UI presentation.
        list.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(list)
    }

    fn default_device_name(&self) -> Option<String> {
        cpal::default_host()
            .default_output_device()
            .and_then(|d| d.name().ok())
    }

    fn open(&self, preferred_device_id: Option<&str>) -> Result<OpenedAudioOutput, SonoraError> {
        let host = cpal::default_host();
        let requested = preferred_device_id.map(str::trim).filter(|s| !s.is_empty());

        let device = if let Some(target_id) = requested {
            let mut found = None;
            if let Ok(iter) = host.output_devices() {
                for dev in iter {
                    if dev.name().ok().as_deref() == Some(target_id) {
                        found = Some(dev);
                        break;
                    }
                }
            }
            found.ok_or_else(|| {
                SonoraError::Audio(format!("audio output device unavailable: {target_id}"))
            })?
        } else {
            host.default_output_device()
                .ok_or_else(|| SonoraError::Audio("no default audio output device found".into()))?
        };

        let device_name = device
            .name()
            .unwrap_or_else(|_| requested.unwrap_or("Default Output").to_string());
        let supported = device.default_output_config().map_err(|e| {
            SonoraError::Audio(format!(
                "failed to query output config for {device_name}: {e}"
            ))
        })?;

        let sample_rate = supported.sample_rate().0;
        let out_channels = supported.channels().max(1);
        let config: StreamConfig = supported.clone().into();

        // ~180ms of complete stereo frames.
        let capacity_frames = ((sample_rate as usize) * 180 / 1000).max(4096);
        let (producer, consumer) = RingBuffer::<TaggedStereoFrame>::new(capacity_frames);
        let flags = Arc::new(RealtimeFlags::default());
        let cb_flags = flags.clone();
        let err_flags = flags.clone();
        let last_stream_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let err_slot = last_stream_error.clone();
        let err_dev_name = device_name.clone();

        let err_fn = move |err: cpal::StreamError| {
            warn!("cpal output stream error on '{err_dev_name}': {err}");
            if let Ok(mut slot) = err_slot.lock() {
                *slot = Some(format!("audio output device error ({err_dev_name}): {err}"));
            }
            err_flags.stream_error.store(true, Ordering::Release);
        };

        let stream = match supported.sample_format() {
            SampleFormat::F32 => {
                let mut state = CallbackState::new(consumer, cb_flags);
                device.build_output_stream(
                    &config,
                    move |data: &mut [f32], _| {
                        state.fill_f32(data, out_channels as usize);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::I16 => {
                let mut state = CallbackState::new(consumer, cb_flags);
                device.build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        state.fill_i16(data, out_channels as usize);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::U16 => {
                let mut state = CallbackState::new(consumer, cb_flags);
                device.build_output_stream(
                    &config,
                    move |data: &mut [u16], _| {
                        state.fill_u16(data, out_channels as usize);
                    },
                    err_fn,
                    None,
                )
            }
            other => {
                return Err(SonoraError::Audio(format!(
                    "unsupported audio output sample format: {other:?}"
                )));
            }
        }
        .map_err(|e| SonoraError::Audio(format!("failed to build output stream: {e}")))?;

        stream
            .play()
            .map_err(|e| SonoraError::Audio(format!("failed to start output stream: {e}")))?;

        info!(
            "opened cpal output '{}': {} Hz, {} ch, {:?}",
            device_name,
            sample_rate,
            out_channels,
            supported.sample_format()
        );

        Ok(OpenedAudioOutput {
            _handle: Box::new(stream),
            producer,
            flags,
            last_stream_error,
            device_name,
            sample_rate,
            channels: out_channels,
        })
    }
}

pub struct CpalAudioOutput {
    _stream: Stream,
    pub sample_rate: u32,
    pub channels: u16,
    pub flags: Arc<RealtimeFlags>,
}

impl CpalAudioOutput {
    /// Opens the default output device and returns `(output, ring_producer, realtime_flags)`.
    pub fn open_default(
    ) -> Result<(Self, Producer<TaggedStereoFrame>, Arc<RealtimeFlags>), SonoraError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| SonoraError::Audio("no default audio output device found".into()))?;
        let supported = device
            .default_output_config()
            .map_err(|e| SonoraError::Audio(format!("failed to query output config: {e}")))?;

        let sample_rate = supported.sample_rate().0;
        let out_channels = supported.channels().max(1);
        let config: StreamConfig = supported.clone().into();

        let capacity_frames = ((sample_rate as usize) * 180 / 1000).max(4096);
        let (producer, consumer) = RingBuffer::<TaggedStereoFrame>::new(capacity_frames);
        let flags = Arc::new(RealtimeFlags::default());
        let cb_flags = flags.clone();
        let err_flags = flags.clone();

        let err_fn = move |err| {
            warn!("cpal output stream error: {err}");
            err_flags.stream_error.store(true, Ordering::Release);
        };

        let stream = match supported.sample_format() {
            SampleFormat::F32 => {
                let mut state = CallbackState::new(consumer, cb_flags);
                device.build_output_stream(
                    &config,
                    move |data: &mut [f32], _| {
                        state.fill_f32(data, out_channels as usize);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::I16 => {
                let mut state = CallbackState::new(consumer, cb_flags);
                device.build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        state.fill_i16(data, out_channels as usize);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::U16 => {
                let mut state = CallbackState::new(consumer, cb_flags);
                device.build_output_stream(
                    &config,
                    move |data: &mut [u16], _| {
                        state.fill_u16(data, out_channels as usize);
                    },
                    err_fn,
                    None,
                )
            }
            other => {
                return Err(SonoraError::Audio(format!(
                    "unsupported audio output sample format: {other:?}"
                )));
            }
        }
        .map_err(|e| SonoraError::Audio(format!("failed to build output stream: {e}")))?;

        stream
            .play()
            .map_err(|e| SonoraError::Audio(format!("failed to start output stream: {e}")))?;

        let output = Self {
            _stream: stream,
            sample_rate,
            channels: out_channels,
            flags: flags.clone(),
        };
        Ok((output, producer, flags))
    }
}

/// Strictly allocation-free and lock-free callback state with 64-sample anti-pop fade-out,
/// generation-based stale-frame discard, pause frame preservation, and EOF tail drain signaling.
struct CallbackState {
    consumer: Consumer<TaggedStereoFrame>,
    flags: Arc<RealtimeFlags>,
    last_l: f32,
    last_r: f32,
    fade_step: u32,
    underrun_generation: Option<u64>,
}

impl CallbackState {
    fn new(consumer: Consumer<TaggedStereoFrame>, flags: Arc<RealtimeFlags>) -> Self {
        Self {
            consumer,
            flags,
            last_l: 0.0,
            last_r: 0.0,
            fade_step: 64,
            underrun_generation: None,
        }
    }

    #[inline]
    fn next_stereo_frame(&mut self) -> (f32, f32) {
        // When paused, do NOT pop from the ring buffer so zero queued frames are lost on resume.
        if !self.flags.is_playing.load(Ordering::Acquire) {
            self.underrun_generation = None;
            return self.fade_out_frame();
        }

        let active_gen = self.flags.active_generation.load(Ordering::Acquire);
        loop {
            match self.consumer.pop() {
                Ok(frame) => {
                    if frame.generation < active_gen {
                        // Discard stale pre-seek / pre-switch frames immediately without advancing clock.
                        continue;
                    }
                    self.underrun_generation = None;
                    self.last_l = frame.l;
                    self.last_r = frame.r;
                    self.fade_step = 0;
                    self.flags.played_frames.fetch_add(1, Ordering::Relaxed);
                    self.flags.listen_frames.fetch_add(1, Ordering::Relaxed);
                    return (frame.l, frame.r);
                }
                Err(_) => {
                    if self.flags.draining_eof.load(Ordering::Acquire) {
                        self.underrun_generation = None;
                        self.flags.eof_drained.store(true, Ordering::Release);
                    } else {
                        if self.underrun_generation != Some(active_gen) {
                            self.underrun_generation = Some(active_gen);
                            self.flags.underrun_events.fetch_add(1, Ordering::Relaxed);
                        }
                        // Underrun never advances played_frames.
                        self.flags.underrun_count.fetch_add(1, Ordering::Relaxed);
                    }
                    return self.fade_out_frame();
                }
            }
        }
    }

    #[inline]
    fn fade_out_frame(&mut self) -> (f32, f32) {
        if self.fade_step >= 64 {
            return (0.0, 0.0);
        }
        self.fade_step += 1;
        let g = 1.0 - (self.fade_step as f32 / 64.0);
        (self.last_l * g, self.last_r * g)
    }

    #[inline]
    fn fill_f32(&mut self, data: &mut [f32], channels: usize) {
        if channels == 1 {
            for sample in data.iter_mut() {
                let (l, r) = self.next_stereo_frame();
                *sample = 0.5 * (l + r);
            }
        } else {
            for frame in data.chunks_mut(channels) {
                let (l, r) = self.next_stereo_frame();
                frame[0] = l;
                if channels >= 2 {
                    frame[1] = r;
                }
                for extra in frame.iter_mut().skip(2) {
                    *extra = 0.0;
                }
            }
        }
    }

    #[inline]
    fn fill_i16(&mut self, data: &mut [i16], channels: usize) {
        for frame in data.chunks_mut(channels) {
            let (l, r) = self.next_stereo_frame();
            let il = (l.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            let ir = (r.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            frame[0] = if channels == 1 {
                ((il as i32 + ir as i32) / 2) as i16
            } else {
                il
            };
            if channels >= 2 {
                frame[1] = ir;
            }
            for extra in frame.iter_mut().skip(2) {
                *extra = 0;
            }
        }
    }

    #[inline]
    fn fill_u16(&mut self, data: &mut [u16], channels: usize) {
        for frame in data.chunks_mut(channels) {
            let (l, r) = self.next_stereo_frame();
            let ul = ((l.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16;
            let ur = ((r.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16;
            frame[0] = ul;
            if channels >= 2 {
                frame[1] = ur;
            }
            for extra in frame.iter_mut().skip(2) {
                *extra = u16::MAX / 2;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn crossfade_clock_excludes_unheard_pcm_and_resets_on_seek() {
        let flags = RealtimeFlags::default();
        flags.played_frames.store(10000, Ordering::Release);
        flags.start_mixed_track(3000, 2000);
        assert_eq!(flags.track_frames(), 0);
        flags.played_frames.fetch_add(1500, Ordering::Relaxed);
        assert_eq!(flags.track_frames(), 500);
        flags.start_mixed_track(500, 1800);
        assert_eq!(flags.track_frames(), 1300);
        flags.flush_generation();
        flags.played_frames.store(123, Ordering::Release);
        assert_eq!(flags.track_frames(), 123);
    }

    use super::*;

    #[test]
    fn lock_free_ring_buffer_throughput_and_underrun_fade() {
        let (mut prod, cons) = RingBuffer::<TaggedStereoFrame>::new(2048);
        let flags = Arc::new(RealtimeFlags::default());
        let gen = flags.current_generation();
        flags.is_playing.store(true, Ordering::Release);
        let mut cb = CallbackState::new(cons, flags.clone());

        let mut total_pushed = 0usize;
        let mut out_block = vec![0.0f32; 512];
        while total_pushed < 100_000 {
            while prod.slots() >= 1 && total_pushed < 100_000 {
                let _ = prod.push(TaggedStereoFrame {
                    l: 0.5,
                    r: -0.5,
                    generation: gen,
                });
                total_pushed += 1;
            }
            cb.fill_f32(&mut out_block, 2);
        }
        assert!(flags.played_frames.load(Ordering::Relaxed) > 0);

        // Drain to trigger smooth underrun fade-out reaching exact zero.
        let mut drain = vec![0.0f32; 512];
        for _ in 0..20 {
            cb.fill_f32(&mut drain, 2);
        }
        assert_eq!(*drain.last().unwrap(), 0.0);
    }

    #[test]
    fn p05_pause_preserves_all_frames_without_drop() {
        let (mut prod, cons) = RingBuffer::<TaggedStereoFrame>::new(1024);
        let flags = Arc::new(RealtimeFlags::default());
        let gen = flags.current_generation();
        flags.is_playing.store(true, Ordering::Release);
        let mut cb = CallbackState::new(cons, flags.clone());

        // Push 200 uniquely tagged stereo frames.
        for i in 1..=200u32 {
            let val = i as f32 / 1000.0;
            prod.push(TaggedStereoFrame {
                l: val,
                r: -val,
                generation: gen,
            })
            .unwrap();
        }

        // Play first 50 frames.
        let mut first_half = vec![0.0f32; 100];
        cb.fill_f32(&mut first_half, 2);
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 50);
        assert!((first_half[0] - 0.001).abs() < 1e-6);
        assert!((first_half[98] - 0.050).abs() < 1e-6);

        // Pause and render 100 silent frames: queued frames 51..=200 must stay untouched!
        flags.is_playing.store(false, Ordering::Release);
        let mut paused_out = vec![0.0f32; 200];
        cb.fill_f32(&mut paused_out, 2);
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 50);
        assert_eq!(*paused_out.last().unwrap(), 0.0);

        // Resume and play remaining 150 frames: exact frame 51 must be first, frame 200 last!
        flags.is_playing.store(true, Ordering::Release);
        let mut rest = vec![0.0f32; 300];
        cb.fill_f32(&mut rest, 2);
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 200);
        assert!((rest[0] - 0.051).abs() < 1e-6);
        assert!((rest[1] + 0.051).abs() < 1e-6);
        assert!((rest[298] - 0.200).abs() < 1e-6);
        assert_eq!(flags.underrun_count.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn p05_manual_switch_seek_and_rapid_abc_discard_all_stale_frames() {
        let (mut prod, cons) = RingBuffer::<TaggedStereoFrame>::new(2048);
        let flags = Arc::new(RealtimeFlags::default());
        flags.is_playing.store(true, Ordering::Release);
        let mut cb = CallbackState::new(cons, flags.clone());

        // Fill Track A (gen 1, amp +0.7)
        let gen_a = flags.current_generation();
        for _ in 0..300 {
            prod.push(TaggedStereoFrame {
                l: 0.7,
                r: 0.7,
                generation: gen_a,
            })
            .unwrap();
        }
        // Switch rapidly A -> B (gen 2, amp -0.6) -> C (gen 3, amp +0.25) before consumer drains A/B!
        let gen_b = flags.flush_generation();
        for _ in 0..200 {
            prod.push(TaggedStereoFrame {
                l: -0.6,
                r: -0.6,
                generation: gen_b,
            })
            .unwrap();
        }
        let gen_c = flags.flush_generation();
        for _ in 0..100 {
            prod.push(TaggedStereoFrame {
                l: 0.25,
                r: -0.25,
                generation: gen_c,
            })
            .unwrap();
        }

        // First consumer callback MUST output ONLY Track C frames with ZERO leakage of A or B!
        let mut out = vec![0.0f32; 200];
        cb.fill_f32(&mut out, 2);
        for frame in out.as_chunks::<2>().0 {
            assert!(
                (frame[0] - 0.25).abs() < 1e-6,
                "stale sample leaked: {}",
                frame[0]
            );
            assert!(
                (frame[1] + 0.25).abs() < 1e-6,
                "stale sample leaked: {}",
                frame[1]
            );
        }
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 100);
        assert_eq!(flags.underrun_count.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn p05_natural_eof_drains_complete_tail_and_underrun_does_not_advance_clock() {
        let (mut prod, cons) = RingBuffer::<TaggedStereoFrame>::new(512);
        let flags = Arc::new(RealtimeFlags::default());
        let gen = flags.current_generation();
        flags.is_playing.store(true, Ordering::Release);
        let mut cb = CallbackState::new(cons, flags.clone());

        // Push 80 tail frames and mark natural EOF drain.
        for i in 1..=80u32 {
            prod.push(TaggedStereoFrame {
                l: i as f32 / 100.0,
                r: -(i as f32 / 100.0),
                generation: gen,
            })
            .unwrap();
        }
        flags.draining_eof.store(true, Ordering::Release);

        // Consume 60 frames: EOF not drained yet.
        let mut buf1 = vec![0.0f32; 120];
        cb.fill_f32(&mut buf1, 2);
        assert!(!flags.eof_drained.load(Ordering::Acquire));
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 60);

        // Consume next 60 frames: remaining 20 tail frames play in full, then eof_drained becomes true
        // with zero false underruns!
        let mut buf2 = vec![0.0f32; 120];
        cb.fill_f32(&mut buf2, 2);
        assert!(flags.eof_drained.load(Ordering::Acquire));
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 80);
        assert!((buf2[38] - 0.80).abs() < 1e-6); // 20th frame of buf2 = 80th tail frame!
        assert_eq!(flags.underrun_count.load(Ordering::Relaxed), 0);

        // Now simulate normal playback underrun (draining_eof = false, ring empty):
        assert_eq!(flags.listen_frames.load(Ordering::Relaxed), 80);
        // underrun_count increments while played_frames stays strictly frozen!
        flags.draining_eof.store(false, Ordering::Release);
        flags.eof_drained.store(false, Ordering::Release);
        let mut empty_buf = vec![0.0f32; 64];
        cb.fill_f32(&mut empty_buf, 2);
        assert_eq!(flags.played_frames.load(Ordering::Relaxed), 80);
        assert_eq!(flags.underrun_count.load(Ordering::Relaxed), 32);
        cb.fill_f32(&mut empty_buf, 2);
        assert_eq!(flags.underrun_events.load(Ordering::Relaxed), 1);
        flags.is_playing.store(false, Ordering::Release);
        cb.fill_f32(&mut empty_buf, 2);
        flags.is_playing.store(true, Ordering::Release);
        cb.fill_f32(&mut empty_buf, 2);
        assert_eq!(flags.underrun_events.load(Ordering::Relaxed), 2);
        assert_eq!(
            flags.underrun_count.load(Ordering::Relaxed) * 1000 / 48000,
            2
        );
    }
}
