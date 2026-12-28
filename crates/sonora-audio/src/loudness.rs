use std::collections::BTreeMap;
use std::f64::consts::PI;

use sonora_shared::TrackLoudnessInfo;

/// ITU-R BS.1770-4 absolute gating threshold (-70.0 LUFS).
pub const ABSOLUTE_GATE_LUFS: f64 = -70.0;
/// ITU-R BS.1770-4 relative gating offset (-10.0 LU below ungated average).
pub const RELATIVE_GATE_OFFSET_LU: f64 = -10.0;
/// EBU Tech 3342 LRA relative gating offset (-20.0 LU below ungated short-term average).
pub const LRA_RELATIVE_GATE_OFFSET_LU: f64 = -20.0;
/// Default True Peak ceiling in dBTP per EBU R128 / streaming recommendations.
pub const DEFAULT_TRUE_PEAK_CEILING_DBTP: f32 = -1.0;

const HIST_MIN_LUFS: f64 = -70.0;
const HIST_STEP_LU: f64 = 0.1;

/// Zeroth-order modified Bessel function of the first kind `I0(x)` for exact Kaiser windowing.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0_f64;
    let mut term = 1.0_f64;
    let half_x = 0.5 * x;
    for k in 1..=20 {
        term *= (half_x / k as f64) * (half_x / k as f64);
        sum += term;
        if term < 1e-15 * sum {
            break;
        }
    }
    sum
}

/// Builds a 48-tap (4 phases x 12 taps) Kaiser-windowed sinc 4x oversampling polyphase FIR
/// matching ITU-R BS.1770-4 Annex 2 True Peak interpolation accuracy (< 0.05 dBTP).
fn build_true_peak_4x_polyphase() -> [[f64; 12]; 4] {
    const TAPS: usize = 12;
    const BETA: f64 = 5.658; // ~60 dB sidelobe attenuation, < 0.05 dB passband ripple
    let i0_beta = bessel_i0(BETA);
    let half_span = (TAPS as f64) * 0.5;
    let mut phases = [[0.0_f64; TAPS]; 4];

    for (p, phase) in phases.iter_mut().enumerate() {
        let frac = (p as f64) / 4.0;
        let mut sum = 0.0_f64;
        for (k, slot) in phase.iter_mut().enumerate() {
            // Distance in input samples from the interpolated position (center at tap 5 + frac).
            let x = (k as f64 - 5.0) - frac;
            let sinc = if x.abs() < 1e-12 {
                1.0
            } else {
                let pix = PI * x;
                pix.sin() / pix
            };
            let norm = (x / half_span).clamp(-1.0, 1.0);
            let win = bessel_i0(BETA * (1.0 - norm * norm).max(0.0).sqrt()) / i0_beta;
            let coeff = sinc * win;
            *slot = coeff;
            sum += coeff;
        }
        if sum.abs() > 1e-12 {
            for c in phase.iter_mut() {
                *c /= sum;
            }
        }
    }
    phases
}

/// Double-precision Direct Form II Transposed biquad filter for BS.1770-4 K-weighting.
#[derive(Debug, Clone)]
struct BiquadF64 {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadF64 {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    /// Evaluates complex frequency response magnitude `|H(e^{j*2*pi*f/fs})|`.
    #[cfg(test)]
    fn magnitude_at(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        let w = 2.0 * PI * freq_hz / sample_rate;
        let cos1 = w.cos();
        let sin1 = w.sin();
        let cos2 = (2.0 * w).cos();
        let sin2 = (2.0 * w).sin();
        let num_re = self.b0 + self.b1 * cos1 + self.b2 * cos2;
        let num_im = -self.b1 * sin1 - self.b2 * sin2;
        let den_re = 1.0 + self.a1 * cos1 + self.a2 * cos2;
        let den_im = -self.a1 * sin1 - self.a2 * sin2;
        ((num_re * num_re + num_im * num_im) / (den_re * den_re + den_im * den_im)).sqrt()
    }
}

/// Computes exact ITU-R BS.1770-4 Stage 1 (high-shelf acoustic head filter) and Stage 2
/// (RLB high-pass) biquad filters for any sample rate using the exact bilinear transform.
fn build_bs1770_k_weighting(sample_rate: u32) -> (BiquadF64, BiquadF64) {
    let fs = (sample_rate.max(8000)) as f64;

    // Stage 1: High-shelf pre-filter (reproduces BS.1770-4 Table 1 at 48 kHz to 14 digits).
    let f0_s1 = 1681.974450955533_f64;
    let g_s1 = 3.999843853973347_f64;
    let q_s1 = 0.7071752369554196_f64;
    let k1 = (PI * f0_s1 / fs).tan();
    let vh = 10.0_f64.powf(g_s1 / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0_1 = 1.0 + k1 / q_s1 + k1 * k1;
    let stage1 = BiquadF64::new(
        (vh + vb * k1 / q_s1 + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - vh) / a0_1,
        (vh - vb * k1 / q_s1 + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - 1.0) / a0_1,
        (1.0 - k1 / q_s1 + k1 * k1) / a0_1,
    );

    // Stage 2: RLB high-pass filter (reproduces BS.1770-4 Table 2 at 48 kHz to 14 digits).
    let f0_s2 = 38.13547087602444_f64;
    let q_s2 = 0.5003270373238773_f64;
    let k2 = (PI * f0_s2 / fs).tan();
    let a0_2 = 1.0 + k2 / q_s2 + k2 * k2;
    let stage2 = BiquadF64::new(
        1.0,
        -2.0,
        1.0,
        2.0 * (k2 * k2 - 1.0) / a0_2,
        (1.0 - k2 / q_s2 + k2 * k2) / a0_2,
    );

    (stage1, stage2)
}

/// 4x oversampled polyphase FIR True Peak detector per channel (ITU-R BS.1770-4 Annex 2).
#[derive(Debug, Clone)]
struct ChannelTruePeak {
    delay: [f64; 12],
    pos: usize,
    coeffs: [[f64; 12]; 4],
}

impl ChannelTruePeak {
    fn new() -> Self {
        Self {
            delay: [0.0; 12],
            pos: 0,
            coeffs: build_true_peak_4x_polyphase(),
        }
    }

    fn reset(&mut self) {
        self.delay.fill(0.0);
        self.pos = 0;
    }

    /// Feeds one sample and returns the peak interpolated absolute amplitude across all 4 phases.
    #[inline]
    fn process_sample(&mut self, x: f64) -> f64 {
        self.delay[self.pos] = x;
        let mut max_abs = x.abs();
        for phase in &self.coeffs {
            let mut acc = 0.0;
            let mut idx = self.pos;
            for &c in phase {
                acc += c * self.delay[idx];
                idx = if idx == 0 { 11 } else { idx - 1 };
            }
            let a = acc.abs();
            if a > max_abs {
                max_abs = a;
            }
        }
        self.pos = (self.pos + 1) % 12;
        max_abs
    }
}

#[inline]
pub fn energy_to_lufs(energy: f64) -> f64 {
    -0.691 + 10.0 * energy.max(1e-15).log10()
}

#[inline]
pub fn lufs_to_energy(lufs: f64) -> f64 {
    10.0_f64.powf((lufs + 0.691) / 10.0)
}

#[inline]
pub fn linear_to_dbtp(linear: f64) -> f64 {
    if linear <= 1e-12 {
        -240.0
    } else {
        20.0 * linear.log10()
    }
}

#[inline]
pub fn dbtp_to_linear(dbtp: f32) -> f32 {
    10.0_f32.powf(dbtp / 20.0)
}

/// Exact ITU-R BS.1770-4 / EBU R128 loudness, Loudness Range (Tech 3342), and 4x True Peak meter.
#[derive(Debug, Clone)]
pub struct EbuR128Meter {
    sample_rate: u32,
    hop_frames: usize,
    k1_l: BiquadF64,
    k2_l: BiquadF64,
    k1_r: BiquadF64,
    k2_r: BiquadF64,
    tp_l: ChannelTruePeak,
    tp_r: ChannelTruePeak,
    max_true_peak: f64,
    /// Current 100ms sub-block accumulator.
    cur_hop_energy: f64,
    cur_hop_frames: usize,
    /// Rolling last 4 sub-blocks (400ms momentary/gating window).
    m_ring: [f64; 4],
    m_count: usize,
    m_idx: usize,
    /// Rolling last 30 sub-blocks (3.0s short-term window for EBU Tech 3342 LRA).
    s_ring: [f64; 30],
    s_count: usize,
    s_idx: usize,
    /// Mean-square energies of all 400ms blocks passing the -70 LUFS absolute gate.
    gated_400ms_energies: Vec<f64>,
    /// Mean-square energies of all 3s short-term blocks passing the -70 LUFS absolute gate.
    gated_3s_energies: Vec<f64>,
    /// Compact 0.1-LU histogram for persistent album-mode BS.1770-4 aggregation.
    histogram_bins: BTreeMap<i16, u32>,
    abs_gate_energy: f64,
    total_frames: u64,
}

impl EbuR128Meter {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000);
        let hop_frames = ((sr as f64) * 0.1).round().max(1.0) as usize;
        let (k1_l, k2_l) = build_bs1770_k_weighting(sr);
        let (k1_r, k2_r) = build_bs1770_k_weighting(sr);
        Self {
            sample_rate: sr,
            hop_frames,
            k1_l,
            k2_l,
            k1_r,
            k2_r,
            tp_l: ChannelTruePeak::new(),
            tp_r: ChannelTruePeak::new(),
            max_true_peak: 0.0,
            cur_hop_energy: 0.0,
            cur_hop_frames: 0,
            m_ring: [0.0; 4],
            m_count: 0,
            m_idx: 0,
            s_ring: [0.0; 30],
            s_count: 0,
            s_idx: 0,
            gated_400ms_energies: Vec::with_capacity(2048),
            gated_3s_energies: Vec::with_capacity(2048),
            histogram_bins: BTreeMap::new(),
            abs_gate_energy: lufs_to_energy(ABSOLUTE_GATE_LUFS),
            total_frames: 0,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn reset(&mut self) {
        self.k1_l.reset();
        self.k2_l.reset();
        self.k1_r.reset();
        self.k2_r.reset();
        self.tp_l.reset();
        self.tp_r.reset();
        self.max_true_peak = 0.0;
        self.cur_hop_energy = 0.0;
        self.cur_hop_frames = 0;
        self.m_ring.fill(0.0);
        self.m_count = 0;
        self.m_idx = 0;
        self.s_ring.fill(0.0);
        self.s_count = 0;
        self.s_idx = 0;
        self.gated_400ms_energies.clear();
        self.gated_3s_energies.clear();
        self.histogram_bins.clear();
        self.total_frames = 0;
    }

    /// Feeds interleaved stereo `f32` frames into K-weighting loudness + 4x True Peak detectors.
    pub fn add_stereo_frames(&mut self, interleaved: &[f32]) {
        for frame in interleaved.as_chunks::<2>().0 {
            let l = frame[0] as f64;
            let r = frame[1] as f64;

            let tp_l = self.tp_l.process_sample(l);
            let tp_r = self.tp_r.process_sample(r);
            let peak = tp_l.max(tp_r);
            if peak > self.max_true_peak {
                self.max_true_peak = peak;
            }

            let kl = self.k2_l.process(self.k1_l.process(l));
            let kr = self.k2_r.process(self.k1_r.process(r));
            // ITU-R BS.1770-4 stereo weighting: G_L = 1.0, G_R = 1.0, summed across channels.
            self.cur_hop_energy += kl * kl + kr * kr;
            self.cur_hop_frames += 1;
            self.total_frames += 1;

            if self.cur_hop_frames >= self.hop_frames {
                let hop_mean_sq = self.cur_hop_energy / (self.cur_hop_frames as f64);
                self.cur_hop_energy = 0.0;
                self.cur_hop_frames = 0;
                self.push_hop(hop_mean_sq);
            }
        }
    }

    fn push_hop(&mut self, hop_mean_sq: f64) {
        self.m_ring[self.m_idx] = hop_mean_sq;
        self.m_idx = (self.m_idx + 1) % 4;
        if self.m_count < 4 {
            self.m_count += 1;
        }
        if self.m_count == 4 {
            let block_energy = self.m_ring.iter().sum::<f64>() * 0.25;
            if block_energy > self.abs_gate_energy {
                self.gated_400ms_energies.push(block_energy);
                let lufs = energy_to_lufs(block_energy);
                let bin = ((lufs - HIST_MIN_LUFS) / HIST_STEP_LU)
                    .round()
                    .clamp(0.0, 2000.0) as i16;
                *self.histogram_bins.entry(bin).or_insert(0) += 1;
            }
        }

        self.s_ring[self.s_idx] = hop_mean_sq;
        self.s_idx = (self.s_idx + 1) % 30;
        if self.s_count < 30 {
            self.s_count += 1;
        }
        if self.s_count == 30 {
            let st_energy = self.s_ring.iter().sum::<f64>() / 30.0;
            if st_energy > self.abs_gate_energy {
                self.gated_3s_energies.push(st_energy);
            }
        }
    }

    pub fn gated_block_count(&self) -> usize {
        self.gated_400ms_energies.len()
    }

    pub fn total_duration_ms(&self) -> u64 {
        (self.total_frames as u128 * 1000 / self.sample_rate.max(1) as u128) as u64
    }

    pub fn true_peak_linear(&self) -> f64 {
        self.max_true_peak
    }

    pub fn true_peak_dbtp(&self) -> f64 {
        linear_to_dbtp(self.max_true_peak)
    }

    /// Computes ITU-R BS.1770-4 integrated loudness (LUFS) with -70 LUFS absolute gate
    /// and -10 LU relative gate. Returns `None` if signal is completely below -70 LUFS.
    pub fn integrated_lufs(&self) -> Option<f64> {
        integrated_lufs_from_energies(&self.gated_400ms_energies)
    }

    /// Computes EBU Tech 3342 Loudness Range (LRA, in LU) from 3s short-term blocks.
    pub fn loudness_range_lu(&self) -> f64 {
        if self.gated_3s_energies.len() < 2 {
            return 0.0;
        }
        let abs_mean =
            self.gated_3s_energies.iter().sum::<f64>() / self.gated_3s_energies.len() as f64;
        let rel_thresh_lufs = energy_to_lufs(abs_mean) + LRA_RELATIVE_GATE_OFFSET_LU;
        let rel_thresh_energy = lufs_to_energy(rel_thresh_lufs);

        let mut passed: Vec<f64> = self
            .gated_3s_energies
            .iter()
            .copied()
            .filter(|&e| e > rel_thresh_energy)
            .map(energy_to_lufs)
            .collect();
        if passed.len() < 2 {
            return 0.0;
        }
        passed.sort_by(|a, b| a.total_cmp(b));
        let n = passed.len();
        let low_idx = ((n - 1) as f64 * 0.10).round() as usize;
        let high_idx = ((n - 1) as f64 * 0.95).round() as usize;
        (passed[high_idx] - passed[low_idx]).max(0.0)
    }

    /// Serializes the 0.1-LU histogram as compact JSON (`[[bin,count],...]`) for SQLite persistence.
    pub fn export_histogram_json(&self) -> String {
        let mut out = String::with_capacity(self.histogram_bins.len() * 10 + 2);
        out.push('[');
        for (idx, (&k, &v)) in self.histogram_bins.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            use std::fmt::Write;
            let _ = write!(&mut out, "[{k},{v}]");
        }
        out.push(']');
        out
    }

    pub fn snapshot_info(
        &self,
        track_key: String,
        album_key: String,
        updated_at: i64,
    ) -> TrackLoudnessInfo {
        TrackLoudnessInfo {
            track_key,
            album_key,
            integrated_lufs: self.integrated_lufs().map(|v| v as f32),
            true_peak_dbtp: self.true_peak_dbtp() as f32,
            true_peak_linear: self.true_peak_linear() as f32,
            loudness_range_lu: self.loudness_range_lu() as f32,
            block_histogram_json: self.export_histogram_json(),
            updated_at,
        }
    }

    /// Computes exact album-mode BS.1770-4 integrated loudness across multiple meters by pooling
    /// all 400ms blocks and applying the two-stage absolute/relative gate across the whole album.
    pub fn integrated_lufs_across_meters(meters: &[&EbuR128Meter]) -> Option<f64> {
        let total_blocks: usize = meters.iter().map(|m| m.gated_400ms_energies.len()).sum();
        if total_blocks == 0 {
            return None;
        }
        let mut all = Vec::with_capacity(total_blocks);
        for m in meters {
            all.extend_from_slice(&m.gated_400ms_energies);
        }
        integrated_lufs_from_energies(&all)
    }

    /// Computes album-mode BS.1770-4 integrated loudness from persisted compact histograms
    /// stored in SQLite `track_loudness`, preserving relative inter-track dynamics across an album.
    pub fn integrated_lufs_from_histograms(histograms: &[&str]) -> Option<f64> {
        let mut merged: BTreeMap<i16, u64> = BTreeMap::new();
        for json in histograms {
            for (bin, count) in parse_histogram_json(json) {
                if count > 0 {
                    *merged.entry(bin).or_insert(0) += count as u64;
                }
            }
        }
        if merged.is_empty() {
            return None;
        }
        let mut total_energy = 0.0_f64;
        let mut total_count = 0_u64;
        for (&bin, &count) in &merged {
            let lufs = HIST_MIN_LUFS + (bin as f64) * HIST_STEP_LU;
            total_energy += lufs_to_energy(lufs) * (count as f64);
            total_count += count;
        }
        if total_count == 0 {
            return None;
        }
        let rel_thresh_lufs =
            energy_to_lufs(total_energy / total_count as f64) + RELATIVE_GATE_OFFSET_LU;

        let mut rel_energy = 0.0_f64;
        let mut rel_count = 0_u64;
        for (&bin, &count) in &merged {
            let lufs = HIST_MIN_LUFS + (bin as f64) * HIST_STEP_LU;
            if lufs > rel_thresh_lufs {
                rel_energy += lufs_to_energy(lufs) * (count as f64);
                rel_count += count;
            }
        }
        if rel_count == 0 {
            return None;
        }
        Some(energy_to_lufs(rel_energy / rel_count as f64))
    }
}

fn parse_histogram_json(json: &str) -> Vec<(i16, u32)> {
    let mut pairs = Vec::new();
    let trimmed = json.trim();
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return pairs;
    };
    let mut rest = inner;
    while let Some(open) = rest.find('[') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(']') else {
            break;
        };
        let chunk = &after_open[..close];
        if let Some((a, b)) = chunk.split_once(',') {
            if let (Ok(bin), Ok(count)) = (a.trim().parse::<i16>(), b.trim().parse::<u32>()) {
                pairs.push((bin, count));
            }
        }
        rest = &after_open[close + 1..];
    }
    pairs
}

fn integrated_lufs_from_energies(gated_400ms: &[f64]) -> Option<f64> {
    if gated_400ms.is_empty() {
        return None;
    }
    let abs_mean = gated_400ms.iter().sum::<f64>() / (gated_400ms.len() as f64);
    let rel_thresh_lufs = energy_to_lufs(abs_mean) + RELATIVE_GATE_OFFSET_LU;
    let rel_thresh_energy = lufs_to_energy(rel_thresh_lufs);

    let mut rel_sum = 0.0_f64;
    let mut rel_cnt = 0_usize;
    for &e in gated_400ms {
        if e > rel_thresh_energy {
            rel_sum += e;
            rel_cnt += 1;
        }
    }
    if rel_cnt == 0 {
        return None;
    }
    Some(energy_to_lufs(rel_sum / (rel_cnt as f64)))
}

/// Static ReplayGain / EBU R128 playback gain decision with True Peak ceiling protection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessGainDecision {
    pub gain_linear: f32,
    pub gain_db: f32,
    pub true_peak_limited: bool,
}

/// Computes the exact constant playback gain for a track or album given its measured integrated
/// loudness and True Peak, clamping gain when needed so output never exceeds `max_true_peak_dbtp`.
pub fn compute_loudness_gain(
    integrated_lufs: Option<f32>,
    true_peak_linear: f32,
    target_lufs: f32,
    max_true_peak_dbtp: f32,
) -> LoudnessGainDecision {
    let Some(lufs) = integrated_lufs else {
        // Pure silence / below -70 LUFS absolute gate: NEVER boost silence.
        return LoudnessGainDecision {
            gain_linear: 1.0,
            gain_db: 0.0,
            true_peak_limited: false,
        };
    };
    if !lufs.is_finite() || lufs <= ABSOLUTE_GATE_LUFS as f32 {
        return LoudnessGainDecision {
            gain_linear: 1.0,
            gain_db: 0.0,
            true_peak_limited: false,
        };
    }

    let clamped_target = target_lufs.clamp(-30.0, -5.0);
    let desired_db = (clamped_target - lufs).clamp(-24.0, 18.0);
    let desired_lin = 10.0_f32.powf(desired_db / 20.0);
    let ceiling_lin = dbtp_to_linear(max_true_peak_dbtp.clamp(-6.0, 0.0));

    if true_peak_linear.is_finite()
        && true_peak_linear > 1e-6
        && true_peak_linear * desired_lin > ceiling_lin
    {
        let safe_lin = (ceiling_lin / true_peak_linear).max(1e-4);
        let safe_db = 20.0 * safe_lin.log10();
        return LoudnessGainDecision {
            gain_linear: safe_lin,
            gain_db: safe_db,
            true_peak_limited: true,
        };
    }

    LoudnessGainDecision {
        gain_linear: desired_lin,
        gain_db: desired_db,
        true_peak_limited: false,
    }
}

/// Real-time 4x True Peak ceiling protector applied in `TrackDsp` when loudness normalization is active.
/// Prevents inter-sample overs above `ceiling_dbtp` (default -1.0 dBTP) even during uncached streaming.
pub struct TruePeakProtector {
    tp_l: ChannelTruePeak,
    tp_r: ChannelTruePeak,
    ceiling_lin: f64,
    gain_env: f64,
    release_coeff: f64,
}

impl TruePeakProtector {
    pub fn new(sample_rate: u32, ceiling_dbtp: f32) -> Self {
        let sr = sample_rate.max(8000) as f64;
        // ~60ms smooth release back to unity after a True Peak transient.
        let release_coeff = (-1.0 / (sr * 0.060)).exp();
        Self {
            tp_l: ChannelTruePeak::new(),
            tp_r: ChannelTruePeak::new(),
            ceiling_lin: dbtp_to_linear(ceiling_dbtp.clamp(-6.0, 0.0)) as f64,
            gain_env: 1.0,
            release_coeff,
        }
    }

    pub fn reset(&mut self) {
        self.tp_l.reset();
        self.tp_r.reset();
        self.gain_env = 1.0;
    }

    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let tp_l = self.tp_l.process_sample(l as f64);
        let tp_r = self.tp_r.process_sample(r as f64);
        let peak = tp_l.max(tp_r);
        let needed_gain = if peak > self.ceiling_lin && peak > 1e-9 {
            self.ceiling_lin / peak
        } else {
            1.0
        };
        if needed_gain < self.gain_env {
            // Instant attack to prevent inter-sample overshoot.
            self.gain_env = needed_gain;
        } else {
            self.gain_env = 1.0 - self.release_coeff * (1.0 - self.gain_env);
        }
        let g = self.gain_env as f32;
        (l * g, r * g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gen_stereo_sine(
        sr: u32,
        freq_hz: f64,
        peak_dbfs: f64,
        secs: f64,
        stereo_both: bool,
    ) -> Vec<f32> {
        let amp = 10.0_f64.powf(peak_dbfs / 20.0);
        let frames = (sr as f64 * secs).round() as usize;
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (amp * (2.0 * PI * freq_hz * i as f64 / sr as f64).sin()) as f32;
            out.push(s);
            out.push(if stereo_both { s } else { 0.0 });
        }
        out
    }

    #[test]
    fn a04_bs1770_k_weighting_matches_reference_coefficients_at_48khz() {
        let (s1, s2) = build_bs1770_k_weighting(48_000);
        // ITU-R BS.1770-4 Table 1 (48 kHz)
        assert!((s1.b0 - 1.53512485958697).abs() < 1e-10, "b0={}", s1.b0);
        assert!((s1.b1 - (-2.69169618940638)).abs() < 1e-10, "b1={}", s1.b1);
        assert!((s1.b2 - 1.19839281085285).abs() < 1e-10, "b2={}", s1.b2);
        assert!((s1.a1 - (-1.69065929318241)).abs() < 1e-10, "a1={}", s1.a1);
        assert!((s1.a2 - 0.73248077421585).abs() < 1e-10, "a2={}", s1.a2);
        // ITU-R BS.1770-4 Table 2 (48 kHz)
        assert!((s2.b0 - 1.0).abs() < 1e-12);
        assert!((s2.b1 - (-2.0)).abs() < 1e-12);
        assert!((s2.b2 - 1.0).abs() < 1e-12);
        assert!((s2.a1 - (-1.99004745483398)).abs() < 1e-10, "a1={}", s2.a1);
        assert!((s2.a2 - 0.99007225036621).abs() < 1e-10, "a2={}", s2.a2);

        // Verify K-weighting magnitude response across sample rates (44.1 / 48 / 96 kHz):
        // At 997 Hz: ~ +0.69 dB; at 10 kHz: ~ +4.0 dB; at 20 Hz: attenuated (~ -6 dB).
        for sr in [44_100u32, 48_000, 96_000] {
            let (f1, f2) = build_bs1770_k_weighting(sr);
            let db = |hz: f64| {
                20.0 * (f1.magnitude_at(hz, sr as f64) * f2.magnitude_at(hz, sr as f64)).log10()
            };
            assert!(
                (db(997.0) - 0.69).abs() < 0.08,
                "sr={sr} @997Hz={}",
                db(997.0)
            );
            assert!(
                (db(10_000.0) - 4.0).abs() < 0.15,
                "sr={sr} @10kHz={}",
                db(10_000.0)
            );
            assert!(db(20.0) < -4.0, "sr={sr} @20Hz={}", db(20.0));
        }
    }

    #[test]
    fn a04_ebu_tech_3341_sine_reference_vectors_and_gating() {
        // Vector 1 (EBU Tech 3341 seq-3341-1): Stereo 1 kHz sine at -23.0 dBFS peak (both L & R)
        // Reference integrated loudness = -23.0 LUFS (tolerance <= +-0.10 LU).
        for sr in [44_100u32, 48_000, 96_000] {
            let mut meter = EbuR128Meter::new(sr);
            let tone = gen_stereo_sine(sr, 997.0, -23.0, 4.0, true);
            meter.add_stereo_frames(&tone);
            let lufs = meter.integrated_lufs().expect("valid loudness");
            assert!(
                (lufs - (-23.0)).abs() <= 0.10,
                "sr={sr}: expected -23.0 +-0.10 LUFS, got {lufs:.3}"
            );
        }

        // Vector 2 (EBU Tech 3341 seq-3341-2): Stereo 1 kHz sine at -33.0 dBFS peak -> -33.0 LUFS.
        let mut m33 = EbuR128Meter::new(48_000);
        m33.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -33.0, 4.0, true));
        assert!((m33.integrated_lufs().unwrap() - (-33.0)).abs() <= 0.10);

        // Vector 3: Single-channel (L only) -23.0 dBFS peak -> -26.01 LUFS (-3.01 LU lower).
        let mut m_mono = EbuR128Meter::new(48_000);
        m_mono.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -23.0, 4.0, false));
        assert!((m_mono.integrated_lufs().unwrap() - (-26.01)).abs() <= 0.10);

        // Vector 4: Absolute gate (-70 LUFS) — pure silence & -75 dBFS noise floor must return None!
        let mut m_sil = EbuR128Meter::new(48_000);
        m_sil.add_stereo_frames(&vec![0.0_f32; 48_000 * 2 * 3]);
        assert!(
            m_sil.integrated_lufs().is_none(),
            "pure silence must be gated out"
        );
        let sil_gain = compute_loudness_gain(None, 0.0, -14.0, DEFAULT_TRUE_PEAK_CEILING_DBTP);
        assert_eq!(
            sil_gain.gain_linear, 1.0,
            "silence must receive unity gain (no boost)"
        );

        let mut m_sub = EbuR128Meter::new(48_000);
        m_sub.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -76.0, 3.0, true));
        assert!(
            m_sub.integrated_lufs().is_none(),
            "-76 LUFS signal must be rejected by -70 LUFS absolute gate"
        );

        // Vector 5: Relative gate (-10 LU) + silence robustness!
        // 5s of -20.0 dBFS tone + 10s of pure silence + 5s of -36.0 dBFS quiet passage (-16 LU below).
        // Absolute gate drops silence; relative gate drops -36 dBFS (>10 LU below ungated avg ~ -23 dB),
        // so integrated loudness MUST stay tightly anchored near -20.0 LUFS!
        let mut m_gated = EbuR128Meter::new(48_000);
        m_gated.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -20.0, 5.0, true));
        m_gated.add_stereo_frames(&vec![0.0_f32; 48_000 * 2 * 10]);
        m_gated.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -36.0, 5.0, true));
        let gated_lufs = m_gated.integrated_lufs().unwrap();
        assert!(
            (gated_lufs - (-20.0)).abs() <= 0.25,
            "relative + absolute gating failed: got {gated_lufs:.3} LUFS (expected ~ -20.0)"
        );
    }

    #[test]
    fn a04_true_peak_detects_intersample_overs_and_limits_gain_preserving_dynamic_range() {
        // Inter-sample peak test vector: fs/4 (12 kHz @ 48 kHz) sine shifted by +45 deg,
        // sample values alternate [+0.7071, +0.7071, -0.7071, -0.7071] (-3.01 dBFS sample peak),
        // while true reconstructed analog peak is 1.000 (0.00 dBTP, +3.01 dB above sample peak!).
        let sr = 48_000u32;
        let frames = 4800;
        let mut intersample = Vec::with_capacity(frames * 2);
        let s = std::f64::consts::FRAC_1_SQRT_2 as f32;
        for i in 0..frames {
            let v = match i % 4 {
                0 | 1 => s,
                _ => -s,
            };
            intersample.push(v);
            intersample.push(v);
        }
        let mut meter = EbuR128Meter::new(sr);
        meter.add_stereo_frames(&intersample);
        let tp_dbtp = meter.true_peak_dbtp();
        assert!(
            tp_dbtp > -0.25 && tp_dbtp < 0.35,
            "4x True Peak must detect 0.0 dBTP inter-sample peak from -3.01 dBFS samples, got {tp_dbtp:.2} dBTP"
        );

        // High-dynamic-range track: quiet passage (-24 dBFS, 5s) + loud peak (-3 dBFS, 1s),
        // target = -14.0 LUFS, ceiling = -1.0 dBTP.
        // Static ReplayGain MUST clamp gain for True Peak protection AND preserve exact LRA!
        let mut dyn_signal = Vec::new();
        dyn_signal.extend_from_slice(&gen_stereo_sine(sr, 997.0, -24.0, 5.0, true));
        dyn_signal.extend_from_slice(&gen_stereo_sine(sr, 997.0, -3.0, 2.0, true));

        let mut before = EbuR128Meter::new(sr);
        before.add_stereo_frames(&dyn_signal);
        let lufs_in = before.integrated_lufs().unwrap() as f32;
        let tp_in = before.true_peak_linear() as f32;
        let lra_in = before.loudness_range_lu();
        assert!(
            lra_in > 5.0,
            "expected dynamic signal with LRA > 5 LU, got {lra_in}"
        );

        let decision =
            compute_loudness_gain(Some(lufs_in), tp_in, -14.0, DEFAULT_TRUE_PEAK_CEILING_DBTP);
        // Apply constant static gain to the entire track.
        let normalized: Vec<f32> = dyn_signal
            .iter()
            .map(|&x| x * decision.gain_linear)
            .collect();
        let mut after = EbuR128Meter::new(sr);
        after.add_stereo_frames(&normalized);

        assert!(
            after.true_peak_dbtp() <= (DEFAULT_TRUE_PEAK_CEILING_DBTP as f64) + 0.05,
            "True Peak protection violated: output TP = {:.2} dBTP",
            after.true_peak_dbtp()
        );
        // Static gain preserves dynamic range (LRA) to < 0.05 LU!
        let lra_out = after.loudness_range_lu();
        assert!(
            (lra_out - lra_in).abs() < 0.05,
            "dynamic range must be preserved under static R128 normalization: in={lra_in:.2} out={lra_out:.2}"
        );
    }

    #[test]
    fn a04_album_mode_histogram_aggregation_matches_exact_pooled_gating() {
        // Track 1: loud (-14 LUFS, 5s); Track 2: quiet acoustic ballad (-26 LUFS, 5s).
        let mut m1 = EbuR128Meter::new(48_000);
        m1.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -14.0, 5.0, true));
        let mut m2 = EbuR128Meter::new(48_000);
        m2.add_stereo_frames(&gen_stereo_sine(48_000, 997.0, -26.0, 5.0, true));

        let exact_album = EbuR128Meter::integrated_lufs_across_meters(&[&m1, &m2]).unwrap();
        let h1 = m1.export_histogram_json();
        let h2 = m2.export_histogram_json();
        let hist_album = EbuR128Meter::integrated_lufs_from_histograms(&[&h1, &h2]).unwrap();

        assert!(
            (exact_album - hist_album).abs() <= 0.10,
            "histogram album loudness ({hist_album:.3}) must match exact pooled gating ({exact_album:.3})"
        );
        // Under BS.1770-4 relative gating (-10 LU), the -26 LUFS ballad is gated relative to -17 LUFS ungated avg?
        // Actually ungated avg of -14 and -26 is ~ -16.74 LUFS, rel gate = -26.74 LUFS, so BOTH pass and album ~ -16.74 LUFS!
        // Meanwhile Track 1 and Track 2 share the SAME album gain so their 12 dB artistic difference is preserved!
        let g1 = compute_loudness_gain(
            Some(hist_album as f32),
            m1.true_peak_linear() as f32,
            -14.0,
            -1.0,
        );
        let g2 = compute_loudness_gain(
            Some(hist_album as f32),
            m2.true_peak_linear() as f32,
            -14.0,
            -1.0,
        );
        assert!(
            (g1.gain_db - g2.gain_db).abs() < 0.05,
            "album mode should apply uniform album gain across tracks (when not peak limited)"
        );
    }
}
