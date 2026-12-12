use std::f64::consts::{LN_10, PI};

/// Anti-denormal offset for IIR filter and envelope feedback loops.
const ANTI_DENORMAL: f64 = 1.0e-24;

/// Minimum allowed Auto-Gain makeup/attenuation (-24 dB).
const AUTO_GAIN_MIN_DB: f64 = -24.0;
/// Maximum allowed Auto-Gain makeup/attenuation (+24 dB).
const AUTO_GAIN_MAX_DB: f64 = 24.0;

/// Silence gate threshold for Perceptual Auto-Gain (~ -60 dBFS RMS power = 1e-6).
/// Below this input level, target makeup gain holds steady to avoid noise-floor pumping.
const SILENCE_GATE_POWER: f64 = 1.0e-6;

/// Conversion factor for `10^(db / 20) = exp(db * LN_10 / 20)`.
const DB_TO_GAIN_LN: f64 = LN_10 * 0.05;
/// Control-rate decimation interval (in samples) for `log10` loudness ratio tracking.
const AUTOGAIN_CTRL_DECIMATION: u32 = 16;

#[inline(always)]
fn flush_denormal(x: f64) -> f64 {
    if x.abs() < ANTI_DENORMAL {
        0.0
    } else {
        x
    }
}

/// Encodes stereo `(left, right)` into `(mid, side)` using unity center-gain scaling:
/// `mid = 0.5 * (L + R)`, `side = 0.5 * (L - R)`.
///
/// A centered mono signal (`L == R`) preserves exact amplitude into the saturation core.
#[inline(always)]
pub fn encode_ms(left: f64, right: f64) -> (f64, f64) {
    (0.5 * (left + right), 0.5 * (left - right))
}

/// Decodes `(mid, side)` cleanly back to stereo `(left, right)`:
/// `L = M + S`, `R = M - S`.
#[inline(always)]
pub fn decode_ms(mid: f64, side: f64) -> (f64, f64) {
    (mid + side, mid - side)
}

/// Lightweight Direct Form II Transposed biquad used for ITU-R BS.1770 K-weighting.
#[derive(Debug, Clone)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline(always)]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = flush_denormal(self.b1 * x - self.a1 * y + self.z2 + ANTI_DENORMAL);
        self.z2 = flush_denormal(self.b2 * x - self.a2 * y + ANTI_DENORMAL);
        y
    }
}

/// Two-stage ITU-R BS.1770 K-weighting filter (high-shelf pre-filter + RLB high-pass).
#[derive(Debug, Clone)]
struct KWeightingFilter {
    shelf: Biquad,
    rlb_hp: Biquad,
}

impl KWeightingFilter {
    fn new(sample_rate: f64) -> Self {
        let mut f = Self {
            shelf: Biquad::identity(),
            rlb_hp: Biquad::identity(),
        };
        f.set_sample_rate(sample_rate);
        f
    }

    fn set_sample_rate(&mut self, sample_rate: f64) {
        let sr = sample_rate.max(1000.0);

        // Stage 1: ITU-R BS.1770 acoustic head high-shelf (+4 dB above ~1.68 kHz)
        let f0_shelf = 1681.974450955533_f64.min(0.45 * sr);
        let q_shelf = 0.7071752369554196_f64;
        let db_gain = 3.999843853973347_f64;
        let k_s = (PI * f0_shelf / sr).tan();
        let vh = 10.0_f64.powf(db_gain / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0_s = 1.0 + k_s / q_shelf + k_s * k_s;
        self.shelf.b0 = (vh + vb * k_s / q_shelf + k_s * k_s) / a0_s;
        self.shelf.b1 = 2.0 * (k_s * k_s - vh) / a0_s;
        self.shelf.b2 = (vh - vb * k_s / q_shelf + k_s * k_s) / a0_s;
        self.shelf.a1 = 2.0 * (k_s * k_s - 1.0) / a0_s;
        self.shelf.a2 = (1.0 - k_s / q_shelf + k_s * k_s) / a0_s;

        // Stage 2: ITU-R BS.1770 RLB high-pass (~38.14 Hz)
        let f0_hp = 38.13547087602444_f64.min(0.45 * sr);
        let q_hp = 0.5003270373238773_f64;
        let k_h = (PI * f0_hp / sr).tan();
        let a0_h = 1.0 + k_h / q_hp + k_h * k_h;
        self.rlb_hp.b0 = 1.0 / a0_h;
        self.rlb_hp.b1 = -2.0 / a0_h;
        self.rlb_hp.b2 = 1.0 / a0_h;
        self.rlb_hp.a1 = 2.0 * (k_h * k_h - 1.0) / a0_h;
        self.rlb_hp.a2 = (1.0 - k_h / q_hp + k_h * k_h) / a0_h;
    }

    fn reset(&mut self) {
        self.shelf.reset();
        self.rlb_hp.reset();
    }

    #[inline(always)]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.shelf.process(x);
        self.rlb_hp.process(y)
    }
}

/// Gains produced per sample by `PerceptualAutoGain`.
#[derive(Debug, Clone, Copy)]
pub struct AutoGainResult {
    /// Linear gain to apply to the wet signal (1.0 when Auto-Gain is off).
    pub applied_gain: f64,
    /// Linear gain that scales `dry` to match `wet * applied_gain` for True Delta subtraction.
    pub dry_match_gain: f64,
}

/// K-weighted RMS loudness tracker comparing pre-saturation input against
/// post-saturation output, producing smoothly slewed makeup/attenuation gain
/// clamped safely to `[-24 dB, +24 dB]` and gated during silence.
#[derive(Debug, Clone)]
pub struct PerceptualAutoGain {
    in_k_l: KWeightingFilter,
    in_k_r: KWeightingFilter,
    out_k_l: KWeightingFilter,
    out_k_r: KWeightingFilter,
    in_power: f64,
    out_power: f64,
    rms_coeff: f64,
    gain_slew_coeff: f64,
    /// Current tracked makeup gain in dB (always updated when above silence gate).
    tracked_gain_db: f64,
    /// Cached linear gains to avoid redundant `exp()` calls when dB is unchanged.
    last_applied_db: f64,
    cached_applied_gain: f64,
    last_dry_match_db: f64,
    cached_dry_match_gain: f64,
    ctrl_countdown: u32,
}

impl PerceptualAutoGain {
    pub fn new(sample_rate: f64) -> Self {
        let mut tracker = Self {
            in_k_l: KWeightingFilter::new(sample_rate),
            in_k_r: KWeightingFilter::new(sample_rate),
            out_k_l: KWeightingFilter::new(sample_rate),
            out_k_r: KWeightingFilter::new(sample_rate),
            in_power: 0.0,
            out_power: 0.0,
            rms_coeff: 0.0,
            gain_slew_coeff: 0.0,
            tracked_gain_db: 0.0,
            last_applied_db: 0.0,
            cached_applied_gain: 1.0,
            last_dry_match_db: 0.0,
            cached_dry_match_gain: 1.0,
            ctrl_countdown: 0,
        };
        tracker.set_sample_rate(sample_rate);
        tracker
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sr = sample_rate.max(1000.0);
        self.in_k_l.set_sample_rate(sr);
        self.in_k_r.set_sample_rate(sr);
        self.out_k_l.set_sample_rate(sr);
        self.out_k_r.set_sample_rate(sr);
        // ~100 ms per-sample RMS integration window, and ~80 ms control-rate gain slewing
        self.rms_coeff = (-1.0 / (0.100 * sr)).exp();
        self.gain_slew_coeff = (-(AUTOGAIN_CTRL_DECIMATION as f64) / (0.080 * sr)).exp();
    }

    pub fn reset(&mut self) {
        self.in_k_l.reset();
        self.in_k_r.reset();
        self.out_k_l.reset();
        self.out_k_r.reset();
        self.in_power = 0.0;
        self.out_power = 0.0;
        self.tracked_gain_db = 0.0;
        self.last_applied_db = 0.0;
        self.cached_applied_gain = 1.0;
        self.last_dry_match_db = 0.0;
        self.cached_dry_match_gain = 1.0;
        self.ctrl_countdown = 0;
    }

    #[inline(always)]
    fn update_gain(
        &mut self,
        in_sq: f64,
        out_sq: f64,
        auto_gain_amount: f64,
        need_dry_match: bool,
    ) -> AutoGainResult {
        self.in_power = flush_denormal(
            self.rms_coeff * self.in_power + (1.0 - self.rms_coeff) * (in_sq + ANTI_DENORMAL),
        );
        self.out_power = flush_denormal(
            self.rms_coeff * self.out_power + (1.0 - self.rms_coeff) * (out_sq + ANTI_DENORMAL),
        );

        // Decimated control-rate log10 loudness comparison (every 16 samples = ~0.33 ms at 48 kHz)
        if self.ctrl_countdown == 0 {
            self.ctrl_countdown = AUTOGAIN_CTRL_DECIMATION - 1;
            // Silence gate: hold tracked gain when input or output is below -60 dBFS
            if self.in_power > SILENCE_GATE_POWER && self.out_power > SILENCE_GATE_POWER {
                let target_db = (10.0 * (self.in_power / self.out_power).log10())
                    .clamp(AUTO_GAIN_MIN_DB, AUTO_GAIN_MAX_DB);
                self.tracked_gain_db = flush_denormal(
                    self.gain_slew_coeff * self.tracked_gain_db
                        + (1.0 - self.gain_slew_coeff) * target_db,
                );
            }
        } else {
            self.ctrl_countdown -= 1;
        }

        let amt = auto_gain_amount.clamp(0.0, 1.0);
        let applied_db = self.tracked_gain_db * amt;
        if (applied_db - self.last_applied_db).abs() > 1.0e-4 {
            self.last_applied_db = applied_db;
            self.cached_applied_gain = (applied_db * DB_TO_GAIN_LN).exp();
        }

        // Skip dry_match_gain `exp()` completely when True Delta is inactive
        let dry_match_gain = if need_dry_match {
            let dry_match_db =
                (applied_db - self.tracked_gain_db).clamp(AUTO_GAIN_MIN_DB, AUTO_GAIN_MAX_DB);
            if (dry_match_db - self.last_dry_match_db).abs() > 1.0e-4 {
                self.last_dry_match_db = dry_match_db;
                self.cached_dry_match_gain = (dry_match_db * DB_TO_GAIN_LN).exp();
            }
            self.cached_dry_match_gain
        } else {
            1.0
        };

        AutoGainResult {
            applied_gain: self.cached_applied_gain,
            dry_match_gain,
        }
    }

    /// Processes a stereo pair of pre-saturation dry and post-saturation wet samples.
    #[inline(always)]
    pub fn process_stereo(
        &mut self,
        dry_l: f64,
        dry_r: f64,
        wet_l: f64,
        wet_r: f64,
        auto_gain_amount: f64,
        need_dry_match: bool,
    ) -> AutoGainResult {
        let in_kl = self.in_k_l.process(dry_l);
        let in_kr = self.in_k_r.process(dry_r);
        let out_kl = self.out_k_l.process(wet_l);
        let out_kr = self.out_k_r.process(wet_r);

        let in_sq = 0.5 * (in_kl * in_kl + in_kr * in_kr);
        let out_sq = 0.5 * (out_kl * out_kl + out_kr * out_kr);
        self.update_gain(in_sq, out_sq, auto_gain_amount, need_dry_match)
    }

    /// Processes a mono pair of pre-saturation dry and post-saturation wet samples.
    #[inline(always)]
    pub fn process_mono(
        &mut self,
        dry: f64,
        wet: f64,
        auto_gain_amount: f64,
        need_dry_match: bool,
    ) -> AutoGainResult {
        let in_k = self.in_k_l.process(dry);
        let out_k = self.out_k_l.process(wet);
        self.update_gain(in_k * in_k, out_k * out_k, auto_gain_amount, need_dry_match)
    }
}

/// Output Stage (Step 9 of the immutable DSP signal chain):
/// - When `Delta` is OFF (`delta_amount == 0`): blends `dry` and `wet` via `Mix`, then applies `Output Trim`.
/// - When `Delta` is ON (`delta_amount == 1`): outputs `wet - gain_matched_dry` (100% harmonics/artifacts).
///
/// Smoothly crossfades using `delta_amount` in `[0.0, 1.0]` for click-free toggling.
#[inline(always)]
pub fn compute_output_sample(
    dry: f64,
    wet: f64,
    dry_match_gain: f64,
    mix: f64,
    output_gain: f64,
    delta_amount: f64,
) -> f64 {
    let m = mix.clamp(0.0, 1.0);
    let normal_out = (dry * (1.0 - m) + wet * m) * output_gain;

    let d = delta_amount.clamp(0.0, 1.0);
    if d <= 1.0e-5 {
        normal_out
    } else {
        let delta_out = wet - (dry * dry_match_gain);
        normal_out * (1.0 - d) + delta_out * d
    }
}

/// Input Guard (Step 1): prevents upstream `NaN`/`Inf` from poisoning IIR/envelope states.
#[inline(always)]
pub fn sanitize_input(sample: f32) -> f64 {
    if sample.is_finite() {
        sample as f64
    } else {
        0.0
    }
}

/// Safety Guard (Step 10): flushes denormals and guards against `NaN`/`Inf`.
#[inline(always)]
pub fn sanitize_output(sample: f64) -> f32 {
    let out = sample as f32;
    if !out.is_finite() || out.abs() < 1.0e-24 {
        0.0
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ms_encode_decode_is_lossless() {
        let cases = [(0.8, -0.3), (1.0, 1.0), (0.0, 0.75), (-0.42, -0.91)];
        for (l, r) in cases {
            let (m, s) = encode_ms(l, r);
            let (l_out, r_out) = decode_ms(m, s);
            assert!((l_out - l).abs() < 1.0e-14);
            assert!((r_out - r).abs() < 1.0e-14);
        }
        // Dense pan sweep roundtrip accuracy
        for step in 0..=100 {
            let angle = (step as f64 / 100.0) * PI * 0.5;
            let l = angle.cos();
            let r = angle.sin();
            let (m, s) = encode_ms(l, r);
            let (l_out, r_out) = decode_ms(m, s);
            assert!((l_out - l).abs() < 1.0e-14);
            assert!((r_out - r).abs() < 1.0e-14);
        }
    }

    #[test]
    fn auto_gain_matches_loudness_and_clamps() {
        let sr = 48000.0;
        let mut ag = PerceptualAutoGain::new(sr);

        // Feed a 1 kHz sine where wet is +12 dB (4x) hotter than dry
        let mut last = AutoGainResult {
            applied_gain: 1.0,
            dry_match_gain: 1.0,
        };
        for i in 0..48000 {
            let x = 0.2 * (2.0 * PI * 1000.0 * (i as f64) / sr).sin();
            last = ag.process_stereo(x, x, x * 4.0, x * 4.0, 1.0, true);
        }
        // Applied gain should converge near 0.25 (-12 dB)
        assert!(
            (last.applied_gain - 0.25).abs() < 0.02,
            "Expected auto-gain ~0.25, got {}",
            last.applied_gain
        );
        // With Auto-Gain ON, dry_match_gain should be ~1.0
        assert!(
            (last.dry_match_gain - 1.0).abs() < 1.0e-9,
            "Expected dry_match_gain == 1.0, got {}",
            last.dry_match_gain
        );
    }

    #[test]
    fn auto_gain_gates_during_silence() {
        let sr = 48000.0;
        let mut ag = PerceptualAutoGain::new(sr);

        // Run silence with tiny noise floor — gain should remain at 1.0 (0 dB), not pump to +24 dB
        let mut last = AutoGainResult {
            applied_gain: 1.0,
            dry_match_gain: 1.0,
        };
        for _ in 0..24000 {
            last = ag.process_stereo(1.0e-6, 1.0e-6, 1.0e-8, 1.0e-8, 1.0, false);
        }
        assert!(
            (last.applied_gain - 1.0).abs() < 1.0e-6,
            "Silence gate failed: gain pumped to {}",
            last.applied_gain
        );
    }

    #[test]
    fn true_delta_cancels_linear_gain_and_leaves_harmonics() {
        let sr = 48000.0;
        let mut ag = PerceptualAutoGain::new(sr);

        // Pure linear +6 dB gain (no distortion): True Delta should cancel to ~0
        let mut max_delta = 0.0_f64;
        for i in 0..48000 {
            let dry = 0.25 * (2.0 * PI * 1000.0 * (i as f64) / sr).sin();
            let wet_raw = dry * 2.0;
            let res = ag.process_mono(dry, wet_raw, 0.0, true); // Auto-Gain OFF, Delta ON
            let delta = compute_output_sample(
                dry,
                wet_raw * res.applied_gain,
                res.dry_match_gain,
                1.0,
                1.0,
                1.0,
            );
            if i > 40000 {
                max_delta = max_delta.max(delta.abs());
            }
        }
        assert!(
            max_delta < 0.01,
            "Expected True Delta to cancel pure linear gain, residual={max_delta}"
        );
    }
}
