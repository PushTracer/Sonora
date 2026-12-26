use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use rtrb::{Consumer, Producer, RingBuffer};
use sonora_shared::SonoraError;
use tracing::{info, warn};

/// Shared atomic telemetry updated by the realtime `cpal` callback with zero locks and zero allocs.
#[derive(Debug)]
pub struct RealtimeFlags {
    pub is_playing: AtomicBool,
    pub played_frames: AtomicU64,
    pub underrun_count: AtomicU64,
}

impl Default for RealtimeFlags {
    fn default() -> Self {
        Self {
            is_playing: AtomicBool::new(false),
            played_frames: AtomicU64::new(0),
            underrun_count: AtomicU64::new(0),
        }
    }
}

pub struct CpalAudioOutput {
    _stream: Stream,
    pub sample_rate: u32,
    pub channels: u16,
    pub flags: Arc<RealtimeFlags>,
}

impl CpalAudioOutput {
    /// Opens the default output device and returns `(output, ring_producer)`.
    /// Ring buffer holds ~180ms of interleaved stereo `f32` audio.
    pub fn open_default() -> Result<(Self, Producer<f32>, Arc<RealtimeFlags>), SonoraError> {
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

        // ~180ms stereo ring buffer.
        let capacity = ((sample_rate as usize) * 2 * 180 / 1000).max(8192);
        let (producer, consumer) = RingBuffer::<f32>::new(capacity);
        let flags = Arc::new(RealtimeFlags::default());
        let cb_flags = flags.clone();

        let err_fn = |err| warn!("cpal output stream error: {err}");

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
            "opened cpal output: {} Hz, {} ch, {:?}",
            sample_rate,
            out_channels,
            supported.sample_format()
        );

        let output = Self {
            _stream: stream,
            sample_rate,
            channels: out_channels,
            flags: flags.clone(),
        };
        Ok((output, producer, flags))
    }
}

/// Strictly allocation-free and lock-free callback state with 64-sample anti-pop underrun fade-out.
struct CallbackState {
    consumer: Consumer<f32>,
    flags: Arc<RealtimeFlags>,
    last_l: f32,
    last_r: f32,
    fade_step: u32,
}

impl CallbackState {
    fn new(consumer: Consumer<f32>, flags: Arc<RealtimeFlags>) -> Self {
        Self {
            consumer,
            flags,
            last_l: 0.0,
            last_r: 0.0,
            fade_step: 64,
        }
    }

    #[inline]
    fn next_stereo_frame(&mut self) -> (f32, f32) {
        if !self.flags.is_playing.load(Ordering::Relaxed) {
            return self.fade_out_frame();
        }
        match (self.consumer.pop(), self.consumer.pop()) {
            (Ok(l), Ok(r)) => {
                self.last_l = l;
                self.last_r = r;
                self.fade_step = 0;
                self.flags.played_frames.fetch_add(1, Ordering::Relaxed);
                (l, r)
            }
            _ => {
                self.flags.underrun_count.fetch_add(1, Ordering::Relaxed);
                self.fade_out_frame()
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
            frame[0] = if channels == 1 { ((il as i32 + ir as i32) / 2) as i16 } else { il };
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
    use super::*;

    #[test]
    fn lock_free_ring_buffer_throughput_and_underrun_fade() {
        let (mut prod, cons) = RingBuffer::<f32>::new(4096);
        let flags = Arc::new(RealtimeFlags::default());
        flags.is_playing.store(true, Ordering::Relaxed);
        let mut cb = CallbackState::new(cons, flags.clone());

        let mut total_pushed = 0usize;
        let mut out_block = vec![0.0f32; 512];
        while total_pushed < 200_000 {
            while prod.slots() >= 2 && total_pushed < 200_000 {
                let _ = prod.push(0.5);
                let _ = prod.push(-0.5);
                total_pushed += 2;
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
}
