use std::f32::consts::FRAC_PI_2;

use biquad::{Biquad, Coefficients, DirectForm2Transposed, ToHertz, Type};
use rubato::{FftFixedInOut, Resampler};
use sonora_shared::EqSettings;

const EQ_DEFAULT_FREQS: [f32; 10] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
const RESAMPLE_CHUNK: usize = 1024;
const TARGET_LUFS_DB: f32 = -14.0;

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

/// Complete DSP stage running on the dedicated decode thread:
/// conditional Rubato sinc resampler (bit-perfect passthrough when sample rates match),
/// 10-band biquad PEQ, ITU-R BS.1770 K-weighted loudness normalizer, anti-pop volume ramp, and soft limiter.
pub struct DspChain {
    src_rate: u32,
    dst_rate: u32,
    resampler: Option<FftFixedInOut<f32>>,
    resample_in_l: Vec<f32>,
    resample_in_r: Vec<f32>,
    eq_settings: EqSettings,
    eq_left: Vec<DirectForm2Transposed<f32>>,
    eq_right: Vec<DirectForm2Transposed<f32>>,
    preamp_lin: f32,
    loudness_norm: bool,
    k_shelf_l: DirectForm2Transposed<f32>,
    k_shelf_r: DirectForm2Transposed<f32>,
    k_hp_l: DirectForm2Transposed<f32>,
    k_hp_r: DirectForm2Transposed<f32>,
    momentary_energy: f32,
    loudness_gain: f32,
    target_volume_gain: f32,
    current_volume_gain: f32,
    muted: bool,
}

impl DspChain {
    pub fn new(src_rate: u32, dst_rate: u32, eq: EqSettings, loudness_norm: bool, volume: f32) -> Self {
        let resampler = if src_rate != dst_rate && src_rate > 0 && dst_rate > 0 {
            FftFixedInOut::<f32>::new(src_rate as usize, dst_rate as usize, RESAMPLE_CHUNK, 2).ok()
        } else {
            None
        };

        let (eq_left, eq_right) = build_eq_filters(dst_rate.max(8000), &eq);
        let (k_shelf_l, k_shelf_r, k_hp_l, k_hp_r) = build_k_weighting_filters(dst_rate.max(8000));
        let vol_gain = volume_to_linear_gain(volume);

        Self {
            src_rate,
            dst_rate,
            resampler,
            resample_in_l: Vec::with_capacity(RESAMPLE_CHUNK * 2),
            resample_in_r: Vec::with_capacity(RESAMPLE_CHUNK * 2),
            preamp_lin: db_to_lin(eq.preamp_db),
            eq_settings: eq,
            eq_left,
            eq_right,
            loudness_norm,
            k_shelf_l,
            k_shelf_r,
            k_hp_l,
            k_hp_r,
            momentary_energy: 0.01,
            loudness_gain: 1.0,
            target_volume_gain: vol_gain,
            current_volume_gain: vol_gain,
            muted: false,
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
        self.loudness_norm = enabled;
        if !enabled {
            self.loudness_gain = 1.0;
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.target_volume_gain = volume_to_linear_gain(volume);
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn reset_state(&mut self) {
        self.resample_in_l.clear();
        self.resample_in_r.clear();
        self.momentary_energy = 0.01;
        self.loudness_gain = 1.0;
    }

    /// Processes interleaved stereo `f32` frames and appends output stereo `f32` frames to `out`.
    pub fn process_stereo(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        if self.resampler.is_some() {
            for frame in input.chunks_exact(2) {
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
            out.extend_from_slice(input);
        }

        let target_gain = if self.muted { 0.0 } else { self.target_volume_gain };
        // ~12ms anti-pop exponential smoothing coefficient.
        let ramp_coeff = 1.0 / (self.dst_rate.max(8000) as f32 * 0.012);

        for frame in out.chunks_exact_mut(2) {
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

            if self.loudness_norm {
                let kl = self.k_hp_l.run(self.k_shelf_l.run(l));
                let kr = self.k_hp_r.run(self.k_shelf_r.run(r));
                let e = 0.5 * (kl * kl + kr * kr);
                self.momentary_energy = 0.9995 * self.momentary_energy + 0.0005 * e;
                let est_lufs = -0.691 + 10.0 * (self.momentary_energy.max(1e-7)).log10();
                let desired_db = (TARGET_LUFS_DB - est_lufs).clamp(-12.0, 6.0);
                let desired_lin = db_to_lin(desired_db);
                self.loudness_gain += (desired_lin - self.loudness_gain) * 0.001;
                l *= self.loudness_gain;
                r *= self.loudness_gain;
            }

            self.current_volume_gain += (target_gain - self.current_volume_gain) * ramp_coeff;
            frame[0] = soft_limit(l * self.current_volume_gain);
            frame[1] = soft_limit(r * self.current_volume_gain);
        }
    }
}

fn build_eq_filters(
    sample_rate: u32,
    eq: &EqSettings,
) -> (Vec<DirectForm2Transposed<f32>>, Vec<DirectForm2Transposed<f32>>) {
    let mut left = Vec::with_capacity(10);
    let mut right = Vec::with_capacity(10);
    let sr = sample_rate as f32;
    let nyquist = sr * 0.45;

    for (idx, &default_freq) in EQ_DEFAULT_FREQS.iter().enumerate() {
        let band = eq.bands.get(idx);
        let freq = band.map(|b| b.freq_hz).unwrap_or(default_freq).clamp(20.0, nyquist);
        let gain_db = band.map(|b| b.gain_db).unwrap_or(0.0).clamp(-12.0, 12.0);
        let q = band.map(|b| b.q).unwrap_or(1.41).clamp(0.2, 8.0);
        if let Ok(coeffs) = Coefficients::<f32>::from_params(
            Type::PeakingEQ(gain_db),
            sr.hz(),
            freq.hz(),
            q,
        ) {
            left.push(DirectForm2Transposed::<f32>::new(coeffs));
            right.push(DirectForm2Transposed::<f32>::new(coeffs));
        }
    }
    (left, right)
}

fn build_k_weighting_filters(
    sample_rate: u32,
) -> (
    DirectForm2Transposed<f32>,
    DirectForm2Transposed<f32>,
    DirectForm2Transposed<f32>,
    DirectForm2Transposed<f32>,
) {
    let sr = (sample_rate as f32).hz();
    let shelf = Coefficients::<f32>::from_params(Type::HighShelf(4.0), sr, 1681.97.hz(), 0.707)
        .expect("valid k-weighting shelf");
    let hp = Coefficients::<f32>::from_params(Type::HighPass, sr, 38.14.hz(), 0.5)
        .expect("valid k-weighting highpass");
    (
        DirectForm2Transposed::<f32>::new(shelf),
        DirectForm2Transposed::<f32>::new(shelf),
        DirectForm2Transposed::<f32>::new(hp),
        DirectForm2Transposed::<f32>::new(hp),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut eq = EqSettings::default();
        eq.enabled = true;
        eq.preamp_db = 2.0;
        eq.bands[2].gain_db = 6.0;
        let mut dsp = DspChain::new(44_100, 48_000, eq, true, 0.9);
        assert!(!dsp.is_passthrough());
        let input: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.05).sin() * 0.6).collect();
        let mut out = Vec::new();
        dsp.process_stereo(&input, &mut out);
        assert!(!out.is_empty());
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }
}
