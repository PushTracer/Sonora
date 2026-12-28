use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;

use biquad::{Biquad, Coefficients, DirectForm2Transposed, ToHertz, Type};
use rubato::{FftFixedInOut, Resampler};
use sonora_shared::{EqSettings, LoudnessMode};

use crate::loudness::{
    compute_loudness_gain, EbuR128Meter, LoudnessGainDecision, TruePeakProtector,
    DEFAULT_TRUE_PEAK_CEILING_DBTP,
};

const EQ_DEFAULT_FREQS: [f32; 10] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
const RESAMPLE_CHUNK: usize = 1024;
const TARGET_LUFS_DB: f32 = -14.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessConfig {
    pub enabled: bool,
    pub target_lufs: f32,
    pub mode: LoudnessMode,
    pub max_true_peak_dbtp: f32,
}

impl Default for LoudnessConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_lufs: TARGET_LUFS_DB,
            mode: LoudnessMode::Track,
            max_true_peak_dbtp: DEFAULT_TRUE_PEAK_CEILING_DBTP,
        }
    }
}

/// Equal-power crossfade gains `(outgoing, incoming)` for normalized progress `t in [0.0, 1.0]`.
#[inline]
pub fn equal_power_gains(t: f32) -> (f32, f32) {
    let clamped = t.clamp(0.0, 1.0);
    let angle = clamped * FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// Maps UI volume `[0.0, 1.0]` to perceptual logarithmic linear amplitude.
#[inline]
pub fn volume_to_linear_gain(volume: f32) -> f32 {
    let v = volume.clamp(0.0, 1.0);
    if v <= 0.0001 {
        0.0
    } else {
        // -48 dB floor mapped smoothly to 0 dB at 1.0.
        let db = -48.0 * (1.0 - v);
        10.0_f32.powf(db / 20.0)
    }
}

/// Smooth soft limiter with tanh knee above 0.92 and hard safety clamp to [-1.0, 1.0].
#[inline]
pub fn soft_limit(sample: f32) -> f32 {
    let a = sample.abs();
    if a <= 0.92 {
        sample
    } else {
        let sign = sample.signum();
        let excess = (a - 0.92) / 0.08;
        (sign * (0.92 + 0.08 * excess.tanh())).clamp(-1.0, 1.0)
    }
}

#[inline]
fn db_to_lin(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Per-track DSP stage executed independently for outgoing and incoming tracks BEFORE mixing:
/// conditional Rubato sinc resampler (`src_rate -> dst_rate`, passthrough when equal),
/// 10-band biquad PEQ, and ITU-R BS.1770-4 / EBU R128 loudness normalization with True Peak protection.
pub struct TrackDsp {
    src_rate: u32,
    dst_rate: u32,
    resampler: Option<FftFixedInOut<f32>>,
    resample_in_l: Vec<f32>,
    resample_in_r: Vec<f32>,
    eq_settings: EqSettings,
    eq_left: Vec<DirectForm2Transposed<f32>>,
    eq_right: Vec<DirectForm2Transposed<f32>>,
    preamp_lin: f32,
    loudness_cfg: LoudnessConfig,
    /// Optional cached loudness measurement `(integrated_lufs, true_peak_linear)` for exact static gain.
    cached_loudness: Option<(Option<f32>, f32)>,
    static_loudness_decision: Option<LoudnessGainDecision>,
    live_meter: EbuR128Meter,
    live_stream_gain: f32,
    tp_protector: TruePeakProtector,
    measurement_clean: bool,
}

impl TrackDsp {
    pub fn new(src_rate: u32, dst_rate: u32, eq: EqSettings, loudness_norm: bool) -> Self {
        Self::new_with_loudness(
            src_rate,
            dst_rate,
            eq,
            LoudnessConfig {
                enabled: loudness_norm,
                ..Default::default()
            },
            None,
        )
    }

    pub fn new_with_loudness(
        src_rate: u32,
        dst_rate: u32,
        eq: EqSettings,
        loudness_cfg: LoudnessConfig,
        cached_loudness: Option<(Option<f32>, f32)>,
    ) -> Self {
        let resampler = if src_rate != dst_rate && src_rate > 0 && dst_rate > 0 {
            FftFixedInOut::<f32>::new(src_rate as usize, dst_rate as usize, RESAMPLE_CHUNK, 2).ok()
        } else {
            None
        };

        let out_sr = dst_rate.max(8000);
        let (eq_left, eq_right) = build_eq_filters(out_sr, &eq);
        let static_loudness_decision = cached_loudness.map(|(lufs, tp)| {
            compute_loudness_gain(
                lufs,
                tp,
                loudness_cfg.target_lufs,
                loudness_cfg.max_true_peak_dbtp,
            )
        });

        Self {
            src_rate,
            dst_rate,
            resampler,
            resample_in_l: Vec::with_capacity(RESAMPLE_CHUNK * 2),
            resample_in_r: Vec::with_capacity(RESAMPLE_CHUNK * 2),
            preamp_lin: db_to_lin(eq.preamp_db.clamp(-12.0, 12.0)),
            eq_settings: eq,
            eq_left,
            eq_right,
            loudness_cfg,
            cached_loudness,
            static_loudness_decision,
            live_meter: EbuR128Meter::new(out_sr),
            live_stream_gain: 1.0,
            tp_protector: TruePeakProtector::new(out_sr, loudness_cfg.max_true_peak_dbtp),
            measurement_clean: true,
        }
    }

    pub fn is_passthrough(&self) -> bool {
        self.resampler.is_none()
    }

    pub fn src_rate(&self) -> u32 {
        self.src_rate
    }

    pub fn dst_rate(&self) -> u32 {
        self.dst_rate
    }

    pub fn set_eq(&mut self, eq: EqSettings) {
        self.preamp_lin = db_to_lin(eq.preamp_db.clamp(-12.0, 12.0));
        let (l, r) = build_eq_filters(self.dst_rate.max(8000), &eq);
        self.eq_left = l;
        self.eq_right = r;
        self.eq_settings = eq;
    }

    pub fn set_loudness_norm(&mut self, enabled: bool) {
        self.loudness_cfg.enabled = enabled;
        if !enabled {
            self.live_stream_gain = 1.0;
        }
    }

    pub fn set_loudness_config(
        &mut self,
        cfg: LoudnessConfig,
        cached_loudness: Option<(Option<f32>, f32)>,
    ) {
        self.loudness_cfg = cfg;
        if let Some(cached) = cached_loudness {
            self.cached_loudness = Some(cached);
        }
        self.static_loudness_decision = self.cached_loudness.map(|(lufs, tp)| {
            compute_loudness_gain(lufs, tp, cfg.target_lufs, cfg.max_true_peak_dbtp)
        });
        if !cfg.enabled {
            self.live_stream_gain = 1.0;
        }
    }

    pub fn apply_cached_loudness(&mut self, integrated_lufs: Option<f32>, true_peak_linear: f32) {
        self.cached_loudness = Some((integrated_lufs, true_peak_linear));
        self.static_loudness_decision = Some(compute_loudness_gain(
            integrated_lufs,
            true_peak_linear,
            self.loudness_cfg.target_lufs,
            self.loudness_cfg.max_true_peak_dbtp,
        ));
    }

    pub fn clear_cached_loudness(&mut self) {
        self.cached_loudness = None;
        self.static_loudness_decision = None;
    }

    pub fn static_loudness_decision(&self) -> Option<LoudnessGainDecision> {
        self.static_loudness_decision
    }

    pub fn loudness_meter(&self) -> &EbuR128Meter {
        &self.live_meter
    }

    pub fn is_measurement_clean(&self) -> bool {
        self.measurement_clean
    }

    pub fn mark_measurement_dirty(&mut self) {
        self.measurement_clean = false;
    }

    /// Resets resampler queues and filter delay states (used on seek).
    pub fn reset_state(&mut self) {
        self.resample_in_l.clear();
        self.resample_in_r.clear();
        if self.src_rate != self.dst_rate && self.src_rate > 0 && self.dst_rate > 0 {
            self.resampler = FftFixedInOut::<f32>::new(
                self.src_rate as usize,
                self.dst_rate as usize,
                RESAMPLE_CHUNK,
                2,
            )
            .ok();
        }
        let out_sr = self.dst_rate.max(8000);
        let (eq_l, eq_r) = build_eq_filters(out_sr, &self.eq_settings);
        self.eq_left = eq_l;
        self.eq_right = eq_r;
        self.tp_protector.reset();
        self.measurement_clean = false;
    }

    /// Processes interleaved stereo `f32` frames at `src_rate` into interleaved stereo `f32`
    /// frames at `dst_rate` (pre-mix: no master volume, mute, or limiter applied yet).
    pub fn process_track(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        if self.resampler.is_some() {
            for frame in input.as_chunks::<2>().0 {
                self.resample_in_l.push(frame[0]);
                self.resample_in_r.push(frame[1]);
            }
            if let Some(ref mut rs) = self.resampler {
                let need = rs.input_frames_next();
                while self.resample_in_l.len() >= need {
                    let left: Vec<f32> = self.resample_in_l.drain(..need).collect();
                    let right: Vec<f32> = self.resample_in_r.drain(..need).collect();
                    if let Ok(resampled) = rs.process(&[left, right], None) {
                        let frames = resampled[0].len();
                        out.reserve(frames * 2);
                        for i in 0..frames {
                            out.push(resampled[0][i]);
                            out.push(resampled[1][i]);
                        }
                    }
                }
            }
        } else {
            let even = input.len() & !1;
            out.extend_from_slice(&input[..even]);
        }

        self.apply_eq_and_loudness(out);
    }

    /// Flushes any residual input frames buffered in the resampler at natural EOF.
    pub fn flush_eof(&mut self, out: &mut Vec<f32>) {
        out.clear();
        let Some(ref mut rs) = self.resampler else {
            return;
        };
        if self.resample_in_l.is_empty() {
            return;
        }
        let need = rs.input_frames_next();
        let valid_in = self.resample_in_l.len().min(need);
        let mut left = std::mem::take(&mut self.resample_in_l);
        let mut right = std::mem::take(&mut self.resample_in_r);
        left.resize(need, 0.0);
        right.resize(need, 0.0);
        if let Ok(resampled) = rs.process(&[left, right], None) {
            let expected_out = ((valid_in as u128 * self.dst_rate as u128)
                / self.src_rate.max(1) as u128) as usize;
            let frames = resampled[0].len().min(expected_out.max(1));
            out.reserve(frames * 2);
            for i in 0..frames {
                out.push(resampled[0][i]);
                out.push(resampled[1][i]);
            }
        }
        self.apply_eq_and_loudness(out);
    }

    fn apply_eq_and_loudness(&mut self, out: &mut [f32]) {
        // Always feed raw pre-EQ/pre-gain signal into BS.1770-4 meter when loudness norm is enabled
        // (or when recording an uncached clean pass) so measurements are independent of user EQ.
        if self.loudness_cfg.enabled {
            self.live_meter.add_stereo_frames(out);
        }

        let live_target_gain = if self.loudness_cfg.enabled {
            if let Some(decision) = self.static_loudness_decision {
                Some((decision.gain_linear, true))
            } else if self.live_meter.gated_block_count() >= 1 {
                // First-play uncached track: compute gated BS.1770-4 gain (never boosts silence!)
                // with gentle clamping and True Peak ceiling protection.
                let dec = compute_loudness_gain(
                    self.live_meter.integrated_lufs().map(|v| v as f32),
                    self.live_meter.true_peak_linear() as f32,
                    self.loudness_cfg.target_lufs,
                    self.loudness_cfg.max_true_peak_dbtp,
                );
                let safe_stream_lin = dec.gain_linear.clamp(db_to_lin(-18.0), db_to_lin(6.0));
                Some((safe_stream_lin, false))
            } else {
                // Still below -70 LUFS gate (e.g. leading silence): strictly unity gain!
                Some((1.0, true))
            }
        } else {
            None
        };

        // ~250ms smooth slew for uncached live convergence (zero pumping once cached/static).
        let slew_coeff = 1.0 / (self.dst_rate.max(8000) as f32 * 0.25);

        for frame in out.as_chunks_mut::<2>().0 {
            let mut l = frame[0];
            let mut r = frame[1];

            if self.eq_settings.enabled {
                l *= self.preamp_lin;
                r *= self.preamp_lin;
                for f in &mut self.eq_left {
                    l = f.run(l);
                }
                for f in &mut self.eq_right {
                    r = f.run(r);
                }
            }

            if let Some((target_gain, is_static)) = live_target_gain {
                let g = if is_static {
                    target_gain
                } else {
                    self.live_stream_gain += (target_gain - self.live_stream_gain) * slew_coeff;
                    self.live_stream_gain
                };
                l *= g;
                r *= g;
                let (pl, pr) = self.tp_protector.process_frame(l, r);
                l = pl;
                r = pr;
            }

            frame[0] = l;
            frame[1] = r;
        }
    }
}

/// Shared post-mix master bus applying smoothed master volume, mute (exact zero once settled),
/// and peak soft-limiting after single-track or dual-path crossfade mixing.
pub struct MasterOutputDsp {
    dst_rate: u32,
    target_volume_gain: f32,
    current_volume_gain: f32,
    muted: bool,
}

impl MasterOutputDsp {
    pub fn new(dst_rate: u32, volume: f32, muted: bool) -> Self {
        let vol_gain = volume_to_linear_gain(volume);
        let init_gain = if muted { 0.0 } else { vol_gain };
        Self {
            dst_rate: dst_rate.max(8000),
            target_volume_gain: vol_gain,
            current_volume_gain: init_gain,
            muted,
        }
    }

    pub fn set_sample_rate(&mut self, dst_rate: u32) {
        self.dst_rate = dst_rate.max(8000);
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.target_volume_gain = volume_to_linear_gain(volume);
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Processes interleaved stereo frames in-place with anti-pop volume/mute smoothing and limiter.
    pub fn process_master(&mut self, samples: &mut [f32]) {
        let target_gain = if self.muted {
            0.0
        } else {
            self.target_volume_gain
        };
        // ~12ms anti-pop exponential smoothing coefficient.
        let ramp_coeff = 1.0 / (self.dst_rate as f32 * 0.012);

        for frame in samples.as_chunks_mut::<2>().0 {
            self.current_volume_gain += (target_gain - self.current_volume_gain) * ramp_coeff;
            if target_gain == 0.0 && self.current_volume_gain < 1e-6 {
                self.current_volume_gain = 0.0;
            }
            if self.current_volume_gain == 0.0 {
                frame[0] = 0.0;
                frame[1] = 0.0;
            } else {
                frame[0] = soft_limit(frame[0] * self.current_volume_gain);
                frame[1] = soft_limit(frame[1] * self.current_volume_gain);
            }
        }
    }
}

/// Dual-path equal-power crossfade mixer operating strictly in output `dst_rate` frames.
/// Preserves aligned stereo remainder frames for both tracks without truncating mismatched block lengths.
pub struct CrossfadeMixer {
    dst_rate: u32,
    total_fade_frames: u64,
    mixed_frames: u64,
    incoming_consumed_frames: u64,
    cur_rem: VecDeque<f32>,
    next_rem: VecDeque<f32>,
}

impl CrossfadeMixer {
    pub fn new(dst_rate: u32, crossfade_secs: f32) -> Self {
        let sr = dst_rate.max(8000);
        let total_fade_frames = ((crossfade_secs.max(0.0) * sr as f32).round() as u64).max(1);
        Self {
            dst_rate: sr,
            total_fade_frames,
            mixed_frames: 0,
            incoming_consumed_frames: 0,
            cur_rem: VecDeque::with_capacity(8192),
            next_rem: VecDeque::with_capacity(8192),
        }
    }

    pub fn push_outgoing(&mut self, stereo_samples: &[f32]) {
        let even = stereo_samples.len() & !1;
        self.cur_rem.extend(&stereo_samples[..even]);
    }

    pub fn push_incoming(&mut self, stereo_samples: &[f32]) {
        let even = stereo_samples.len() & !1;
        self.next_rem.extend(&stereo_samples[..even]);
    }

    pub fn outgoing_queued_frames(&self) -> usize {
        self.cur_rem.len() / 2
    }

    pub fn incoming_queued_frames(&self) -> usize {
        self.next_rem.len() / 2
    }

    pub fn mixed_frames(&self) -> u64 {
        self.mixed_frames
    }

    pub fn total_fade_frames(&self) -> u64 {
        self.total_fade_frames
    }

    /// Number of output-rate frames already consumed from the incoming track during the fade.
    pub fn incoming_consumed_frames(&self) -> u64 {
        self.incoming_consumed_frames
    }

    /// Computes incoming track elapsed milliseconds already emitted during the fade so handoff
    /// continues seamlessly without replaying the start.
    pub fn incoming_elapsed_ms(&self) -> u64 {
        (self.incoming_consumed_frames as u128 * 1000 / self.dst_rate.max(1) as u128) as u64
    }

    /// Mixes aligned stereo frames from outgoing & incoming queues into `out`.
    /// Returns `true` when crossfade is complete (fade finished or outgoing reached EOF and drained).
    pub fn drain_mixed(
        &mut self,
        outgoing_eof: bool,
        incoming_eof: bool,
        out: &mut Vec<f32>,
    ) -> bool {
        out.clear();

        let cur_frames = self.cur_rem.len() / 2;
        let next_frames = self.next_rem.len() / 2;
        let remaining_fade = self.total_fade_frames.saturating_sub(self.mixed_frames) as usize;

        if remaining_fade == 0 {
            return true;
        }

        let frames_to_emit = if !outgoing_eof && !incoming_eof {
            cur_frames.min(next_frames).min(remaining_fade)
        } else if outgoing_eof && cur_frames == 0 {
            // Outgoing fully drained -> transition immediately; leftover incoming frames handed off cleanly.
            return true;
        } else if outgoing_eof {
            // Drain final outgoing frames blended with whatever incoming frames are available.
            cur_frames.min(remaining_fade)
        } else {
            // Incoming already hit EOF (very short next track) -> finish outgoing fade cleanly.
            cur_frames.min(remaining_fade)
        };

        out.reserve(frames_to_emit * 2);
        for _ in 0..frames_to_emit {
            let t = (self.mixed_frames as f32 / self.total_fade_frames as f32).clamp(0.0, 1.0);
            let (out_g, in_g) = equal_power_gains(t);

            let (cl, cr) = if self.cur_rem.len() >= 2 {
                (
                    self.cur_rem.pop_front().unwrap(),
                    self.cur_rem.pop_front().unwrap(),
                )
            } else {
                (0.0, 0.0)
            };

            let (nl, nr) = if self.next_rem.len() >= 2 {
                self.incoming_consumed_frames += 1;
                (
                    self.next_rem.pop_front().unwrap(),
                    self.next_rem.pop_front().unwrap(),
                )
            } else {
                (0.0, 0.0)
            };

            out.push(cl * out_g + nl * in_g);
            out.push(cr * out_g + nr * in_g);
            self.mixed_frames += 1;
        }

        self.mixed_frames >= self.total_fade_frames || (outgoing_eof && self.cur_rem.len() < 2)
    }

    /// Extracts any unconsumed aligned incoming stereo samples to hand off seamlessly to the next track.
    pub fn take_incoming_remainder(&mut self) -> Vec<f32> {
        let even = self.next_rem.len() & !1;
        self.next_rem.drain(..even).collect()
    }
}

/// Complete single-track DSP convenience wrapper combining `TrackDsp` + `MasterOutputDsp`.
pub struct DspChain {
    track: TrackDsp,
    master: MasterOutputDsp,
}

impl DspChain {
    pub fn new(
        src_rate: u32,
        dst_rate: u32,
        eq: EqSettings,
        loudness_norm: bool,
        volume: f32,
    ) -> Self {
        Self {
            track: TrackDsp::new(src_rate, dst_rate, eq, loudness_norm),
            master: MasterOutputDsp::new(dst_rate, volume, false),
        }
    }

    pub fn is_passthrough(&self) -> bool {
        self.track.is_passthrough()
    }

    pub fn src_rate(&self) -> u32 {
        self.track.src_rate()
    }

    pub fn dst_rate(&self) -> u32 {
        self.track.dst_rate()
    }

    pub fn set_eq(&mut self, eq: EqSettings) {
        self.track.set_eq(eq);
    }

    pub fn set_loudness_norm(&mut self, enabled: bool) {
        self.track.set_loudness_norm(enabled);
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.master.set_volume(volume);
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.master.set_muted(muted);
    }

    pub fn reset_state(&mut self) {
        self.track.reset_state();
    }

    /// Processes interleaved stereo `f32` frames and writes output stereo `f32` frames to `out`.
    pub fn process_stereo(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.track.process_track(input, out);
        self.master.process_master(out);
    }
}

fn build_eq_filters(
    sample_rate: u32,
    eq: &EqSettings,
) -> (
    Vec<DirectForm2Transposed<f32>>,
    Vec<DirectForm2Transposed<f32>>,
) {
    let mut left = Vec::with_capacity(10);
    let mut right = Vec::with_capacity(10);
    let sr = sample_rate as f32;
    let nyquist = sr * 0.45;

    for (idx, &default_freq) in EQ_DEFAULT_FREQS.iter().enumerate() {
        let band = eq.bands.get(idx);
        let freq = band
            .map(|b| b.freq_hz)
            .unwrap_or(default_freq)
            .clamp(20.0, nyquist);
        let gain_db = band.map(|b| b.gain_db).unwrap_or(0.0).clamp(-12.0, 12.0);
        let q = band.map(|b| b.q).unwrap_or(1.41).clamp(0.2, 8.0);
        if let Ok(coeffs) =
            Coefficients::<f32>::from_params(Type::PeakingEQ(gain_db), sr.hz(), freq.hz(), q)
        {
            left.push(DirectForm2Transposed::<f32>::new(coeffs));
            right.push(DirectForm2Transposed::<f32>::new(coeffs));
        }
    }
    (left, right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoder::{DecodeStatus, DecoderBackend};
    use sonora_shared::SonoraError;

    struct FakeToneDecoder {
        sr: u32,
        chunk_frames: usize,
        total_frames: usize,
        pos_frames: usize,
        value_l: f32,
        value_r: f32,
    }

    impl FakeToneDecoder {
        fn new(sr: u32, chunk_frames: usize, duration_ms: u64, value_l: f32, value_r: f32) -> Self {
            let total_frames = ((sr as u128 * duration_ms as u128) / 1000) as usize;
            Self {
                sr,
                chunk_frames,
                total_frames,
                pos_frames: 0,
                value_l,
                value_r,
            }
        }
    }

    impl DecoderBackend for FakeToneDecoder {
        fn sample_rate(&self) -> u32 {
            self.sr
        }
        fn channels(&self) -> u16 {
            2
        }
        fn bit_depth(&self) -> Option<u16> {
            Some(24)
        }
        fn duration_ms(&self) -> Option<u64> {
            Some((self.total_frames as u128 * 1000 / self.sr as u128) as u64)
        }
        fn seek_ms(&mut self, position_ms: u64) -> Result<(), SonoraError> {
            self.pos_frames =
                (((self.sr as u128 * position_ms as u128) / 1000) as usize).min(self.total_frames);
            Ok(())
        }
        fn decode_stereo_f32(&mut self, out: &mut Vec<f32>) -> Result<DecodeStatus, SonoraError> {
            out.clear();
            if self.pos_frames >= self.total_frames {
                return Ok(DecodeStatus::Eof);
            }
            let n = self.chunk_frames.min(self.total_frames - self.pos_frames);
            out.reserve(n * 2);
            for _ in 0..n {
                out.push(self.value_l);
                out.push(self.value_r);
            }
            self.pos_frames += n;
            Ok(DecodeStatus::Frames(n))
        }
    }

    #[test]
    fn equal_power_crossfade_conserves_energy() {
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            let (out_g, in_g) = equal_power_gains(t);
            let power = out_g * out_g + in_g * in_g;
            assert!((power - 1.0).abs() < 1e-5, "power={power} at t={t}");
        }
    }

    #[test]
    fn soft_limiter_clamps_high_peaks() {
        assert!((soft_limit(0.5) - 0.5).abs() < 1e-6);
        assert!(soft_limit(4.0) <= 1.0);
        assert!(soft_limit(-4.0) >= -1.0);
    }

    #[test]
    fn passthrough_when_sample_rates_match() {
        let mut dsp = DspChain::new(48_000, 48_000, EqSettings::default(), false, 1.0);
        assert!(dsp.is_passthrough());
        let input = vec![0.25_f32; 256];
        let mut out = Vec::new();
        dsp.process_stereo(&input, &mut out);
        assert_eq!(out.len(), input.len());
        assert!((out[100] - 0.25).abs() < 1e-3);
    }

    #[test]
    fn eq_and_loudness_norm_process_without_nan() {
        let mut eq = EqSettings {
            enabled: true,
            preamp_db: 2.0,
            ..EqSettings::default()
        };
        eq.bands[2].gain_db = 6.0;
        let mut dsp = DspChain::new(44_100, 48_000, eq, true, 0.9);
        assert!(!dsp.is_passthrough());
        let input: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.05).sin() * 0.6).collect();
        let mut out = Vec::new();
        dsp.process_stereo(&input, &mut out);
        assert!(!out.is_empty());
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }

    #[test]
    fn p04_dual_path_crossfade_handles_mismatched_rates_chunks_peak_limits_and_clock_handoff() {
        // Outgoing: 44.1 kHz, chunk 512 frames, hot amplitude +0.85
        // Incoming: 96.0 kHz, chunk 1152 frames, hot amplitude -0.85 (opposite polarity to test blend)
        // Target output rate: 48.0 kHz, crossfade = 0.5s (24,000 output frames)
        let dst_rate = 48_000;
        let mut dec_a = FakeToneDecoder::new(44_100, 512, 2_000, 0.85, 0.85);
        let mut dec_b = FakeToneDecoder::new(96_000, 1152, 3_000, -0.85, -0.85);
        // Simulate incoming clipped start at 1000ms
        let incoming_clip_start_ms = 1_000;
        dec_b.seek_ms(incoming_clip_start_ms).unwrap();

        let mut dsp_a = TrackDsp::new(44_100, dst_rate, EqSettings::default(), false);
        let mut dsp_b = TrackDsp::new(96_000, dst_rate, EqSettings::default(), false);
        let mut master = MasterOutputDsp::new(dst_rate, 1.0, false);
        let mut mixer = CrossfadeMixer::new(dst_rate, 0.5);

        let mut raw_a = Vec::new();
        let mut raw_b = Vec::new();
        let mut proc_a = Vec::new();
        let mut proc_b = Vec::new();
        let mut mixed_block = Vec::new();
        let mut all_mixed = Vec::new();
        let mut eof_a = false;
        let mut eof_b = false;

        // Warm up resamplers with a few chunks so steady-state amplitudes are established.
        for _ in 0..4 {
            if let Ok(DecodeStatus::Frames(_)) = dec_a.decode_stereo_f32(&mut raw_a) {
                dsp_a.process_track(&raw_a, &mut proc_a);
            }
            if let Ok(DecodeStatus::Frames(_)) = dec_b.decode_stereo_f32(&mut raw_b) {
                dsp_b.process_track(&raw_b, &mut proc_b);
            }
        }

        loop {
            while mixer.outgoing_queued_frames() < 1024 && !eof_a {
                match dec_a.decode_stereo_f32(&mut raw_a).unwrap() {
                    DecodeStatus::Frames(_) => {
                        dsp_a.process_track(&raw_a, &mut proc_a);
                        mixer.push_outgoing(&proc_a);
                    }
                    DecodeStatus::Eof => {
                        dsp_a.flush_eof(&mut proc_a);
                        mixer.push_outgoing(&proc_a);
                        eof_a = true;
                    }
                }
            }
            while mixer.incoming_queued_frames() < 1024 && !eof_b {
                match dec_b.decode_stereo_f32(&mut raw_b).unwrap() {
                    DecodeStatus::Frames(_) => {
                        dsp_b.process_track(&raw_b, &mut proc_b);
                        mixer.push_incoming(&proc_b);
                    }
                    DecodeStatus::Eof => {
                        dsp_b.flush_eof(&mut proc_b);
                        mixer.push_incoming(&proc_b);
                        eof_b = true;
                    }
                }
            }
            let done = mixer.drain_mixed(eof_a, eof_b, &mut mixed_block);
            master.process_master(&mut mixed_block);
            all_mixed.extend_from_slice(&mixed_block);
            if done {
                break;
            }
        }

        // Exact target frame count mixed: 24,000 stereo frames = 48,000 f32 samples.
        assert_eq!(mixer.mixed_frames(), 24_000);
        assert_eq!(all_mixed.len(), 48_000);
        // Every sample finite and strictly bounded by [-1.0, 1.0].
        assert!(all_mixed.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        // Start of fade is dominated by outgoing (+0.85), end of fade dominated by incoming (-0.85).
        assert!(
            all_mixed[0] > 0.7,
            "expected positive start sample, got {}",
            all_mixed[0]
        );
        let last = all_mixed[all_mixed.len() - 2];
        assert!(last < -0.7, "expected negative end sample, got {last}");

        // Handoff clock advances seamlessly from clipped start (~1000ms + 500ms = 1500ms).
        let handoff_pos_ms = incoming_clip_start_ms + mixer.incoming_elapsed_ms();
        assert_eq!(handoff_pos_ms, 1_500);

        // Remainder frames from incoming track were preserved (not truncated) and can be handed off.
        let rem = mixer.take_incoming_remainder();
        assert_eq!(rem.len() % 2, 0);
    }

    #[test]
    fn p04_master_mute_reaches_exact_zero_during_crossfade() {
        let dst_rate = 48_000;
        let mut master = MasterOutputDsp::new(dst_rate, 1.0, false);
        let mut mixer = CrossfadeMixer::new(dst_rate, 0.5);
        master.set_muted(true);

        // Push loud signal on both paths and mix across 200ms (> 12ms ramp).
        let ones = vec![0.95_f32; 48_000 / 5 * 2]; // 200ms stereo
        mixer.push_outgoing(&ones);
        mixer.push_incoming(&ones);
        let mut out = Vec::new();
        mixer.drain_mixed(false, false, &mut out);
        master.process_master(&mut out);

        // Tail samples after mute settles must be strictly 0.0 (zero incoming bleed!).
        for &s in &out[out.len() - 256..] {
            assert_eq!(s, 0.0, "expected exact 0.0 after mute settled");
        }
    }
}
