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

const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 8;

/// Recovers typed `SonoraError` from `SymphoniaError::IoError` so transport/auth/range failures
/// are NEVER misclassified as container/codec corruption (`DecodeCorrupted`).
fn map_symphonia_io_error(err: &std::io::Error, context: &str) -> SonoraError {
    if let Some(typed) = err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<SonoraError>())
    {
        return typed.clone();
    }
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => SonoraError::AuthRequired,
        std::io::ErrorKind::TimedOut
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::BrokenPipe => SonoraError::Network(format!("{context}: {err}")),
        std::io::ErrorKind::Interrupted => SonoraError::Audio("load cancelled".into()),
        std::io::ErrorKind::InvalidData => SonoraError::Decode(format!("{context}: {err}")),
        _ => SonoraError::Network(format!("{context}: {err}")),
    }
}

fn map_symphonia_error(err: SymphoniaError, context: &str) -> SonoraError {
    match err {
        SymphoniaError::IoError(ref io_err) => map_symphonia_io_error(io_err, context),
        other => SonoraError::Decode(format!("{context}: {other}")),
    }
}

/// Pure-Rust Symphonia decoder supporting fMP4 (`.m4s`), Hi-Res FLAC, AAC, MP3, OGG, and PCM.
pub struct SymphoniaDecoder {
    format: Option<Box<dyn FormatReader>>,
    native_flac: bool,
    last_packet_ts: u64,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    bit_depth: Option<u16>,
    duration_ms: Option<u64>,
    time_base: Option<symphonia::core::units::TimeBase>,
    preroll_frames: usize,
    sample_buf: Option<SampleBuffer<f32>>,
}

impl SymphoniaDecoder {
    pub fn open(
        source: Box<dyn MediaSource>,
        extension_hint: Option<&str>,
    ) -> Result<Self, SonoraError> {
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
        use symphonia::core::io::{ReadBytes, SeekBuffered};
        let mut mss = MediaSourceStream::new(source, Default::default());
        let mut magic = [0u8; 4];
        mss.read_buf_exact(&mut magic)
            .map_err(|e| map_symphonia_io_error(&e, "read header"))?;
        mss.seek_buffered_rev(magic.len());
        let native_flac = magic == *b"fLaC" && (mss.is_seekable() || seekable_flag.is_some());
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
            .map_err(|e| map_symphonia_error(e, "failed to probe audio container"))?;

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
            format: Some(format),
            native_flac,
            last_packet_ts: 0,
            decoder,
            track_id,
            sample_rate,
            channels,
            bit_depth,
            duration_ms,
            time_base: params.time_base,
            preroll_frames: 0,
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
        // Symphonia 0.5 retains the native FLAC parser's last header when a
        // backwards seek lands exactly on a sync word. Re-probe only this format
        // so earlier blocks are not mistaken for out-of-order data through EOF.
        let unavailable = || SonoraError::Decode("reader unavailable after seek".into());
        if self.native_flac
            && (u128::from(position_ms) * u128::from(self.sample_rate)
                < u128::from(self.last_packet_ts) * 1000)
        {
            use std::io::Seek;
            let mut stream = self.format.take().ok_or_else(unavailable)?.into_inner();
            stream
                .rewind()
                .map_err(|e| map_symphonia_io_error(&e, "rewind FLAC"))?;
            self.format = Some(
                symphonia::default::get_probe()
                    .format(
                        &Hint::new(),
                        stream,
                        &FormatOptions {
                            enable_gapless: true,
                            ..Default::default()
                        },
                        &MetadataOptions::default(),
                    )
                    .map_err(|e| map_symphonia_error(e, "reset FLAC reader"))?
                    .format,
            );
            self.last_packet_ts = 0;
        }
        let format = self.format.as_mut().ok_or_else(unavailable)?;
        let landing = match format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time,
                track_id: Some(self.track_id),
            },
        ) {
            Ok(landing) => landing,
            Err(SymphoniaError::SeekError(_) | SymphoniaError::Unsupported(_)) => format
                .seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time,
                        track_id: Some(self.track_id),
                    },
                )
                .map_err(|e| map_symphonia_error(e, "seek failed"))?,
            Err(e) => {
                return Err(map_symphonia_error(e, "seek failed"));
            }
        };
        // A successful seek positions the demuxer at a packet boundary. Decode
        // preroll for codec state, but don't play it or count it on the output clock.
        let ticks = landing.required_ts.saturating_sub(landing.actual_ts);
        let frames = self.time_base.map_or(u128::from(ticks), |tb| {
            let denom = u128::from(tb.denom.max(1));
            (u128::from(ticks) * u128::from(tb.numer) * u128::from(self.sample_rate) + denom / 2)
                / denom
        });
        self.preroll_frames = usize::try_from(frames).unwrap_or(usize::MAX);
        self.decoder.reset();
        Ok(())
    }

    fn decode_stereo_f32(&mut self, out: &mut Vec<f32>) -> Result<DecodeStatus, SonoraError> {
        out.clear();
        let mut consecutive_decode_errors = 0usize;
        loop {
            let packet = match self
                .format
                .as_mut()
                .ok_or_else(|| SonoraError::Decode("reader unavailable after seek".into()))?
                .next_packet()
            {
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
                    return Err(map_symphonia_error(e, "packet read error"));
                }
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            self.last_packet_ts = packet.ts();
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => {
                    consecutive_decode_errors = 0;
                    d
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    consecutive_decode_errors += 1;
                    if consecutive_decode_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                        return Err(SonoraError::Decode(format!(
                            "corrupted audio stream ({consecutive_decode_errors} consecutive decode errors: {msg})"
                        )));
                    }
                    continue;
                }
                Err(SymphoniaError::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodeStatus::Eof);
                }
                Err(e) => {
                    return Err(map_symphonia_error(e, "frame decode error"));
                }
            };

            let spec = *decoded.spec();
            let ch = spec.channels.count().max(1);
            let frames = decoded.frames();
            let skip = self.preroll_frames.min(frames);
            self.preroll_frames -= skip;
            let frames = frames - skip;
            if frames == 0 {
                continue;
            }

            let buf = self
                .sample_buf
                .get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
            if buf.capacity() < decoded.frames() * ch {
                *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            }
            buf.copy_interleaved_ref(decoded);
            let samples = &buf.samples()[skip * ch..];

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

#[cfg(test)]
pub(crate) fn make_test_flac_bytes(num_frames: usize) -> Vec<u8> {
    make_test_flac_stream(num_frames, 0)
}

#[cfg(test)]
pub(crate) fn make_test_flac_stream(num_frames: usize, verbatim_every: usize) -> Vec<u8> {
    fn crc8(data: &[u8]) -> u8 {
        let mut crc = 0u8;
        for &b in data {
            crc ^= b;
            for _ in 0..8 {
                if (crc & 0x80) != 0 {
                    crc = (crc << 1) ^ 0x07;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    fn crc16(data: &[u8]) -> u16 {
        let mut crc = 0u16;
        for &b in data {
            crc ^= (b as u16) << 8;
            for _ in 0..8 {
                if (crc & 0x8000) != 0 {
                    crc = (crc << 1) ^ 0x8005;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    let block_size = 4096u64;
    let total_samples = (num_frames as u64) * block_size;
    let mut out = Vec::new();
    out.extend_from_slice(b"fLaC");
    // Last metadata block (0x80) | STREAMINFO (0), length = 34
    out.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
    out.extend_from_slice(&(block_size as u16).to_be_bytes());
    out.extend_from_slice(&(block_size as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let packed: u64 =
        (44_100u64 << 44) | (1u64 << 41) | (15u64 << 36) | (total_samples & ((1u64 << 36) - 1));
    out.extend_from_slice(&packed.to_be_bytes());
    out.extend_from_slice(&[0u8; 16]);

    for idx in 0..num_frames {
        let mut frame = Vec::with_capacity(16);
        frame.extend_from_slice(&[0xFF, 0xF8, 0xC9, 0x18]);
        if idx < 0x80 {
            frame.push(idx as u8);
        } else if idx < 0x800 {
            frame.push(0xC0 | ((idx >> 6) as u8));
            frame.push(0x80 | ((idx & 0x3F) as u8));
        } else {
            frame.push(0xE0 | ((idx >> 12) as u8));
            frame.push(0x80 | (((idx >> 6) & 0x3F) as u8));
            frame.push(0x80 | ((idx & 0x3F) as u8));
        }
        let c8 = crc8(&frame);
        frame.push(c8);
        // Periodic uncompressed frames force range reads even on short fixtures.
        let sample = ((idx as i16).wrapping_mul(17)) & 0x0FFF;
        for _ in 0..2 {
            if verbatim_every != 0 && idx % verbatim_every == 0 {
                frame.push(0x02);
                for n in 0..block_size {
                    frame.extend_from_slice(&sample.wrapping_add(n as i16).to_be_bytes());
                }
            } else {
                frame.push(0x00);
                frame.extend_from_slice(&sample.to_be_bytes());
            }
        }
        let c16 = crc16(&frame);
        frame.extend_from_slice(&c16.to_be_bytes());
        out.extend_from_slice(&frame);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sonora_shared::PlaybackErrorKind;
    use std::io::{Read, Seek, SeekFrom};

    struct FaultInjectSource {
        data: Vec<u8>,
        pos: usize,
        fault_at: Option<usize>,
        fault_err: Option<SonoraError>,
    }

    impl Read for FaultInjectSource {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if let Some(at) = self.fault_at {
                if self.pos >= at {
                    let err = self
                        .fault_err
                        .clone()
                        .unwrap_or_else(|| SonoraError::Network("disconnected".into()));
                    let kind = match &err {
                        SonoraError::AuthRequired => std::io::ErrorKind::PermissionDenied,
                        SonoraError::Decode(_) => std::io::ErrorKind::InvalidData,
                        _ => std::io::ErrorKind::ConnectionReset,
                    };
                    return Err(std::io::Error::new(kind, err));
                }
            }
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let n = (self.data.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    impl Seek for FaultInjectSource {
        fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
            let next = match style {
                SeekFrom::Start(n) => n as i64,
                SeekFrom::Current(n) => self.pos as i64 + n,
                SeekFrom::End(n) => self.data.len() as i64 + n,
            };
            if next < 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "neg seek",
                ));
            }
            self.pos = (next as usize).min(self.data.len());
            Ok(self.pos as u64)
        }
    }

    impl MediaSource for FaultInjectSource {
        fn is_seekable(&self) -> bool {
            true
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.data.len() as u64)
        }
    }

    #[test]
    fn seek_trims_preroll_to_requested_sample_on_repeated_jumps() {
        let mut dec = SymphoniaDecoder::open(
            Box::new(std::io::Cursor::new(make_test_flac_stream(64, 4))),
            Some("flac"),
        )
        .unwrap();
        let mut out = Vec::new();
        for ms in [1230, 250, 3000, 0, 1500] {
            dec.seek_ms(ms).unwrap();
            let mut frames = 0;
            while let DecodeStatus::Frames(n) = dec.decode_stereo_f32(&mut out).unwrap() {
                assert_eq!(out.len(), 2 * n);
                frames += n;
            }
            assert_eq!(
                frames,
                64 * 4096 - (ms * 44100 / 1000) as usize,
                "seek {ms}"
            );
        }
    }

    #[test]
    fn a02_decoder_distinguishes_eof_network_auth_and_decode_corruption() {
        let valid_flac = make_test_flac_bytes(4);

        // 1. Clean EOF
        let mut dec_eof = SymphoniaDecoder::open(
            Box::new(FaultInjectSource {
                data: valid_flac.clone(),
                pos: 0,
                fault_at: None,
                fault_err: None,
            }),
            Some("flac"),
        )
        .unwrap();
        let mut out = Vec::new();
        let mut decoded_frames = 0usize;
        while let DecodeStatus::Frames(n) = dec_eof.decode_stereo_f32(&mut out).unwrap() {
            decoded_frames += n;
        }
        assert_eq!(decoded_frames, 4 * 4096);

        // 2. Mid-stream network disconnect -> NetworkOffline (NOT Eof, NOT DecodeCorrupted!)
        let mut dec_net = SymphoniaDecoder::open(
            Box::new(FaultInjectSource {
                data: valid_flac.clone(),
                pos: 0,
                fault_at: Some(valid_flac.len() - 10),
                fault_err: Some(SonoraError::Network("socket reset mid-stream".into())),
            }),
            Some("flac"),
        )
        .unwrap();
        let got_net_err = loop {
            match dec_net.decode_stereo_f32(&mut out) {
                Ok(DecodeStatus::Frames(_)) => continue,
                Ok(DecodeStatus::Eof) => panic!("network disconnect must NOT masquerade as EOF"),
                Err(e) => break e,
            }
        };
        assert_eq!(
            got_net_err.playback_error_kind(),
            PlaybackErrorKind::NetworkOffline
        );

        // 3. Mid-stream 403/410 auth expiry -> AuthExpired
        let mut dec_auth = SymphoniaDecoder::open(
            Box::new(FaultInjectSource {
                data: valid_flac.clone(),
                pos: 0,
                fault_at: Some(valid_flac.len() - 10),
                fault_err: Some(SonoraError::AuthRequired),
            }),
            Some("flac"),
        )
        .unwrap();
        let got_auth_err = loop {
            match dec_auth.decode_stereo_f32(&mut out) {
                Ok(DecodeStatus::Frames(_)) => continue,
                Ok(DecodeStatus::Eof) => panic!("auth expiry must NOT masquerade as EOF"),
                Err(e) => break e,
            }
        };
        assert_eq!(
            got_auth_err.playback_error_kind(),
            PlaybackErrorKind::AuthExpired
        );

        // 4. Corrupted garbage container -> DecodeCorrupted
        let bad_probe = SymphoniaDecoder::open(
            Box::new(FaultInjectSource {
                data: vec![0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x11, 0x22, 0x33],
                pos: 0,
                fault_at: None,
                fault_err: None,
            }),
            Some("m4s"),
        )
        .err()
        .expect("corrupted container must fail");
        assert_eq!(
            bad_probe.playback_error_kind(),
            PlaybackErrorKind::DecodeCorrupted
        );
    }
}
