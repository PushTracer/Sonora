use std::f32::consts::PI;
use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex};
use rustfft_num_complex::Complex;

pub const FFT_SIZE: usize = 1024;
pub const FFT_BAND_COUNT: usize = 32;

// RealFFT re-exports `num_complex::Complex`.
use realfft::num_complex as rustfft_num_complex;

/// Zero-allocation-per-frame 1024-point RealFFT analyzer producing 32 logarithmic smoothed bands.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: [f32; FFT_SIZE],
    ring: [f32; FFT_SIZE],
    ring_pos: usize,
    input_buf: Vec<f32>,
    output_buf: Vec<Complex<f32>>,
    scratch_buf: Vec<Complex<f32>>,
    smoothed: [f32; FFT_BAND_COUNT],
    sample_rate: u32,
}

impl SpectrumAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let output_buf = fft.make_output_vec();
        let scratch_buf = fft.make_scratch_vec();

        let mut window = [0.0f32; FFT_SIZE];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos());
        }

        Self {
            fft,
            window,
            ring: [0.0; FFT_SIZE],
            ring_pos: 0,
            input_buf: vec![0.0; FFT_SIZE],
            output_buf,
            scratch_buf,
            smoothed: [0.0; FFT_BAND_COUNT],
            sample_rate: sample_rate.max(8000),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(8000);
    }

    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.smoothed.fill(0.0);
        self.ring_pos = 0;
    }

    /// Feeds interleaved stereo `f32` samples and returns updated 32 smoothed bands in `[0.0, 1.0]`.
    pub fn push_stereo(&mut self, interleaved: &[f32]) -> [f32; FFT_BAND_COUNT] {
        for frame in interleaved.as_chunks::<2>().0 {
            let mono = 0.5 * (frame[0] + frame[1]);
            self.ring[self.ring_pos] = mono;
            self.ring_pos = (self.ring_pos + 1) % FFT_SIZE;
        }

        for i in 0..FFT_SIZE {
            let idx = (self.ring_pos + i) % FFT_SIZE;
            self.input_buf[i] = self.ring[idx] * self.window[i];
        }

        if self
            .fft
            .process_with_scratch(
                &mut self.input_buf,
                &mut self.output_buf,
                &mut self.scratch_buf,
            )
            .is_err()
        {
            return self.smoothed;
        }

        let nyquist = self.sample_rate as f32 * 0.5;
        let max_bin = self.output_buf.len().saturating_sub(1);
        let min_freq = 28.0_f32;
        let max_freq = nyquist.min(18_000.0).max(min_freq + 100.0);
        let ratio = (max_freq / min_freq).powf(1.0 / FFT_BAND_COUNT as f32);

        for band in 0..FFT_BAND_COUNT {
            let f0 = min_freq * ratio.powi(band as i32);
            let f1 = f0 * ratio;
            let b0 = ((f0 / nyquist) * max_bin as f32).floor() as usize;
            let b1 = ((f1 / nyquist) * max_bin as f32).ceil() as usize;
            let lo = b0.clamp(1, max_bin);
            let hi = b1.clamp(lo, max_bin);

            let mut peak = 0.0_f32;
            for c in &self.output_buf[lo..=hi] {
                let mag = (c.re * c.re + c.im * c.im).sqrt() / (FFT_SIZE as f32 * 0.25);
                if mag > peak {
                    peak = mag;
                }
            }

            let db = 20.0 * peak.max(1e-6).log10();
            let normalized = ((db + 64.0) / 60.0).clamp(0.0, 1.0);
            let prev = self.smoothed[band];
            // Fast attack, graceful release.
            self.smoothed[band] = if normalized > prev {
                prev * 0.35 + normalized * 0.65
            } else {
                prev * 0.82 + normalized * 0.18
            };
        }

        self.smoothed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_detects_1khz_sine_peak_in_normalized_range() {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);
        let mut stereo = Vec::with_capacity(FFT_SIZE * 2);
        for n in 0..FFT_SIZE {
            let s = (2.0 * PI * 1000.0 * n as f32 / sr as f32).sin() * 0.8;
            stereo.push(s);
            stereo.push(s);
        }
        let bands = analyzer.push_stereo(&stereo);
        assert!(bands.iter().all(|&b| (0.0..=1.0).contains(&b)));
        let (peak_idx, &peak_val) = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert!(peak_val > 0.5, "expected clear peak, got {peak_val}");
        assert!(
            (14..=22).contains(&peak_idx),
            "1kHz peak landed on unexpected band {peak_idx}"
        );
    }
}
