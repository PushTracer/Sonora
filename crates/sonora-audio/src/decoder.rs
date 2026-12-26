use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sonora_shared::SonoraError;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeStatus {
    Frames(usize),
    Eof,
}

/// Abstract audio decoder backend (allows future optional external decoder for Dolby `30250`).
pub trait DecoderBackend: Send {
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> u16;
    fn bit_depth(&self) -> Option<u16>;
    fn duration_ms(&self) -> Option<u64>;
    fn seek_ms(&mut self, position_ms: u64) -> Result<(), SonoraError>;
    /// Appends interleaved stereo `f32` frames into `out` (returns number of stereo frames decoded).
    fn decode_stereo_f32(&mut self, out: &mut Vec<f32>) -> Result<DecodeStatus, SonoraError>;
}

/// Pure-Rust Symphonia decoder supporting fMP4 (`.m4s`), Hi-Res FLAC, AAC, MP3, OGG, and PCM.
pub struct SymphoniaDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    bit_depth: Option<u16>,
    duration_ms: Option<u64>,
    sample_buf: Option<SampleBuffer<f32>>,
}

impl SymphoniaDecoder {
    pub fn open(source: Box<dyn MediaSource>, extension_hint: Option<&str>) -> Result<Self, SonoraError> {
        Self::open_with_seekable_flag(source, extension_hint, None)
    }

    /// Probes the container with `seekable_flag` kept `false` so `isomp4` stops right after
    /// `ftyp` + `moov` + `sidx` (avoiding a full-file scan over HTTP Range), then enables seeking
    /// immediately after probe finishes.
    pub fn open_with_seekable_flag(
        source: Box<dyn MediaSource>,
        extension_hint: Option<&str>,
        seekable_flag: Option<Arc<AtomicBool>>,
    ) -> Result<Self, SonoraError> {
        let mss = MediaSourceStream::new(source, Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = extension_hint {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|e| SonoraError::Decode(format!("failed to probe audio container: {e}")))?;

        if let Some(flag) = seekable_flag {
            flag.store(true, Ordering::Release);
        }

        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| SonoraError::Decode("no supported audio track found".into()))?;

        let track_id = track.id;
        let params = track.codec_params.clone();
        let sample_rate = params.sample_rate.unwrap_or(48_000);
        let channels = params
            .channels
            .map(|c| c.count() as u16)
            .unwrap_or(2)
            .max(1);
        let bit_depth = params.bits_per_sample.map(|b| b as u16);
        let duration_ms = match (params.n_frames, params.time_base) {
            (Some(frames), Some(tb)) if frames > 0 => {
                let t = tb.calc_time(frames);
                let ms = t.seconds.saturating_mul(1000) + (t.frac * 1000.0).round() as u64;
                (ms > 0).then_some(ms)
            }
            (Some(frames), None) if frames > 0 && sample_rate > 0 => {
                let ms = (frames as u128 * 1000 / sample_rate as u128) as u64;
                (ms > 0).then_some(ms)
            }
            _ => None,
        };

        let decoder = symphonia::default::get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| SonoraError::Decode(format!("failed to create codec decoder: {e}")))?;

        Ok(Self {
            format,
            decoder,
            track_id,
            sample_rate,
            channels,
            bit_depth,
            duration_ms,
            sample_buf: None,
        })
    }
}

impl DecoderBackend for SymphoniaDecoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn bit_depth(&self) -> Option<u16> {
        self.bit_depth
    }

    fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    fn seek_ms(&mut self, position_ms: u64) -> Result<(), SonoraError> {
        let secs = position_ms / 1000;
        let frac = (position_ms % 1000) as f64 / 1000.0;
        let time = Time::new(secs, frac);
        if let Err(accurate_err) = self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time,
                track_id: Some(self.track_id),
            },
        ) {
            self.format
                .seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time,
                        track_id: Some(self.track_id),
                    },
                )
                .map_err(|_| SonoraError::Decode(format!("seek failed: {accurate_err}")))?;
        }
        self.decoder.reset();
        Ok(())
    }

    fn decode_stereo_f32(&mut self, out: &mut Vec<f32>) -> Result<DecodeStatus, SonoraError> {
        out.clear();
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodeStatus::Eof);
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => {
                    return Err(SonoraError::Decode(format!("packet read error: {e}")));
                }
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(SymphoniaError::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodeStatus::Eof);
                }
                Err(e) => {
                    return Err(SonoraError::Decode(format!("frame decode error: {e}")));
                }
            };

            let spec = *decoded.spec();
            let ch = spec.channels.count().max(1);
            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }

            let buf = self.sample_buf.get_or_insert_with(|| {
                SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
            });
            if buf.capacity() < frames * ch {
                *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            }
            buf.copy_interleaved_ref(decoded);
            let samples = buf.samples();

            out.reserve(frames * 2);
            if ch == 1 {
                for &s in samples {
                    out.push(s);
                    out.push(s);
                }
            } else if ch == 2 {
                out.extend_from_slice(samples);
            } else {
                for frame in samples.chunks_exact(ch) {
                    out.push(frame[0]);
                    out.push(frame[1]);
                }
            }
            return Ok(DecodeStatus::Frames(frames));
        }
    }
}
