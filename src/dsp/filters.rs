use std::f64::consts::{LN_10, PI};

/// Anti-denormal offset for IIR filter and envelope feedback loops.
const ANTI_DENORMAL: f64 = 1.0e-24;
/// Conversion factor from dB to natural exponent for `A = 10^(gain_db / 40) = exp(gain_db * LN_10 / 40)`.
const DB_TO_PEAKING_LN: f64 = LN_10 / 40.0;
/// Control-rate decimation interval (in samples) for Silk dynamic biquad coefficient updates.
const SILK_CTRL_DECIMATION: u32 = 8;

#[inline(always)]
fn flush_denormal(x: f64) -> f64 {
    if x.abs() < ANTI_DENORMAL {
        0.0
    } else {
        x
    }
}

/// Zero-delay feedback 1-pole filter (used for DC blocking and Tape high-end roll-off).
#[derive(Debug, Clone, Default)]
pub struct OnePoleFilter {
    g: f64,
    s: f64,
}

impl OnePoleFilter {
    pub fn new() -> Self {
        Self { g: 0.0, s: 0.0 }
    }

    pub fn set_cutoff(&mut self, cutoff_hz: f64, sample_rate: f64) {
        let clamped_hz = cutoff_hz.clamp(1.0, 0.49 * sample_rate.max(10.0));
        let wd = (PI * clamped_hz / sample_rate.max(10.0)).tan();
        self.g = wd / (1.0 + wd);
    }

    pub fn reset(&mut self) {
        self.s = 0.0;
    }

    #[inline(always)]
    pub fn process_lowpass(&mut self, x: f64) -> f64 {
        let v = (x - self.s) * self.g;
        let y = v + self.s;
        self.s = flush_denormal(y + v + ANTI_DENORMAL);
        y
    }

    #[inline(always)]
    pub fn process_highpass(&mut self, x: f64) -> f64 {
        x - self.process_lowpass(x)
    }
}

/// 2-pole (12 dB/oct) TPT State Variable Filter (SVF) for smooth, artifact-free
/// parameter modulation of High-Pass and Low-Pass tone controls.
#[derive(Debug, Clone)]
pub struct SvfFilter {
    g: f64,
    k: f64,
    a1: f64,
    a2: f64,
    a3: f64,
    ic1eq: f64,
    ic2eq: f64,
    last_cutoff_hz: f64,
    sample_rate: f64,
}

impl SvfFilter {
    pub fn new(sample_rate: f64) -> Self {
        let mut filter = Self {
            g: 0.0,
            k: std::f64::consts::SQRT_2, // Butterworth Q = 1 / sqrt(2) -> k = 1/Q = sqrt(2)
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            ic1eq: 0.0,
            ic2eq: 0.0,
            last_cutoff_hz: -1.0,
            sample_rate: sample_rate.max(10.0),
        };
        filter.set_cutoff(1000.0);
        filter
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate.max(10.0);
        if self.last_cutoff_hz > 0.0 {
            let hz = self.last_cutoff_hz;
            self.last_cutoff_hz = -1.0;
            self.set_cutoff(hz);
        }
    }

    #[inline(always)]
    pub fn set_cutoff(&mut self, cutoff_hz: f64) {
        // Skip trig recalculation when cutoff is steady
        if (cutoff_hz - self.last_cutoff_hz).abs() < 1.0e-4 {
            return;
        }
        self.last_cutoff_hz = cutoff_hz;
        let clamped_hz = cutoff_hz.clamp(5.0, 0.49 * self.sample_rate);
        self.g = (PI * clamped_hz / self.sample_rate).tan();
        self.a1 = 1.0 / (1.0 + self.g * (self.g + self.k));
        self.a2 = self.g * self.a1;
        self.a3 = self.g * self.a2;
    }

    pub fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }

    #[inline(always)]
    pub fn process_lowpass(&mut self, x: f64) -> f64 {
        let v3 = x - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;
        self.ic1eq = flush_denormal(2.0 * v1 - self.ic1eq + ANTI_DENORMAL);
        self.ic2eq = flush_denormal(2.0 * v2 - self.ic2eq + ANTI_DENORMAL);
        v2
    }

    #[inline(always)]
    pub fn process_highpass(&mut self, x: f64) -> f64 {
        let v3 = x - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;
        self.ic1eq = flush_denormal(2.0 * v1 - self.ic1eq + ANTI_DENORMAL);
        self.ic2eq = flush_denormal(2.0 * v2 - self.ic2eq + ANTI_DENORMAL);
        x - self.k * v1 - v2
    }

    #[inline(always)]
    pub fn process_bandpass(&mut self, x: f64) -> f64 {
        let v3 = x - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;
        self.ic1eq = flush_denormal(2.0 * v1 - self.ic1eq + ANTI_DENORMAL);
        self.ic2eq = flush_denormal(2.0 * v2 - self.ic2eq + ANTI_DENORMAL);
        v1
    }
}

/// Smart De-Harsh ("Silk") dynamic biquad peaking filter targeting upper-mid
/// saturation resonances (2.5 kHz - 5.5 kHz) while preserving 10 kHz+ air.
///
/// Dynamic attenuation threshold and ratio scale internally with the active
/// `Drive + Punish` intensity.
#[derive(Debug, Clone)]
pub struct SilkFilter {
    sample_rate: f64,
    /// Sidechain bandpass detector centered at 3.8 kHz (2.5 - 5.5 kHz band).
    detector_bpf: SvfFilter,
    env: f64,
    attack_coeff: f64,
    release_coeff: f64,
    /// Direct Form II Transposed biquad coefficients & state.
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
    last_gain_db: f64,
    alpha: f64,
    neg_two_cos_w0: f64,
    ctrl_countdown: u32,
}

impl SilkFilter {
    const CENTER_HZ: f64 = 3750.0;
    const PEAKING_Q: f64 = 0.85;

    pub fn new(sample_rate: f64) -> Self {
        let mut filter = Self {
            sample_rate: sample_rate.max(10.0),
            detector_bpf: SvfFilter::new(sample_rate),
            env: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
            last_gain_db: 0.0,
            alpha: 0.0,
            neg_two_cos_w0: -2.0,
            ctrl_countdown: 0,
        };
        filter.set_sample_rate(sample_rate);
        filter
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sr = sample_rate.max(10.0);
        self.sample_rate = sr;
        self.detector_bpf.set_sample_rate(sr);
        self.detector_bpf.set_cutoff(Self::CENTER_HZ);
        self.attack_coeff = (-1.0 / (0.002 * sr)).exp();
        self.release_coeff = (-1.0 / (0.050 * sr)).exp();

        let w0 = 2.0 * PI * Self::CENTER_HZ.min(0.45 * sr) / sr;
        self.alpha = w0.sin() / (2.0 * Self::PEAKING_Q);
        self.neg_two_cos_w0 = -2.0 * w0.cos();

        let gain = self.last_gain_db;
        self.last_gain_db = f64::NAN;
        self.update_peaking_coeffs(gain);
    }

    pub fn reset(&mut self) {
        self.detector_bpf.reset();
        self.env = 0.0;
        self.z1 = 0.0;
        self.z2 = 0.0;
        self.ctrl_countdown = 0;
    }

    #[inline(always)]
    fn update_peaking_coeffs(&mut self, gain_db: f64) {
        if (gain_db - self.last_gain_db).abs() < 0.02 {
            return;
        }
        self.last_gain_db = gain_db;

        if gain_db.abs() < 0.02 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }

        let a = (gain_db * DB_TO_PEAKING_LN).exp();
        let alpha_mul_a = self.alpha * a;
        let alpha_div_a = self.alpha / a;
        let inv_a0 = 1.0 / (1.0 + alpha_div_a);

        self.b0 = (1.0 + alpha_mul_a) * inv_a0;
        self.b1 = self.neg_two_cos_w0 * inv_a0;
        self.b2 = (1.0 - alpha_mul_a) * inv_a0;
        self.a1 = self.b1;
        self.a2 = (1.0 - alpha_div_a) * inv_a0;
    }

    /// Processes a single sample. `silk_amount` is the smoothed toggle `[0.0, 1.0]`,
    /// and `total_drive_db` is the active `Drive + Punish` intensity in `[0.0, 54.0]`.
    #[inline(always)]
    pub fn process(&mut self, x: f64, silk_amount: f64, total_drive_db: f64) -> f64 {
        // Always update sidechain detector so state stays warm when toggling Silk
        let band = self.detector_bpf.process_bandpass(x);
        let abs_band = band.abs() + ANTI_DENORMAL;
        let coeff = if abs_band > self.env {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.env = flush_denormal(coeff * self.env + (1.0 - coeff) * abs_band);

        if silk_amount <= 1.0e-4 {
            self.update_peaking_coeffs(0.0);
            self.z1 = 0.0;
            self.z2 = 0.0;
            self.ctrl_countdown = 0;
            return x;
        }

        // Control-rate coefficient update (every 8 samples = ~0.17 ms at 48 kHz)
        // avoids per-sample log10/exp while keeping dynamic EQ modulation completely smooth.
        if self.ctrl_countdown == 0 {
            self.ctrl_countdown = SILK_CTRL_DECIMATION - 1;

            // Link dynamic threshold & ratio to Drive + Punish intensity (0..54 dB)
            let intensity = (total_drive_db * (1.0 / 54.0)).clamp(0.0, 1.0);
            let threshold_db = -12.0 - 18.0 * intensity;
            let slope = 0.25 + 0.50 * intensity;
            let max_cut_db = 2.5 + 6.5 * intensity;

            let env_db = 20.0 * (self.env + 1.0e-12).log10();
            let over_db = (env_db - threshold_db).max(0.0);
            let cut_db = (over_db * slope).min(max_cut_db);
            let gain_db = -cut_db * silk_amount.clamp(0.0, 1.0);

            self.update_peaking_coeffs(gain_db);
        } else {
            self.ctrl_countdown -= 1;
        }

        // Direct Form II Transposed biquad
        let y = self.b0 * x + self.z1;
        self.z1 = flush_denormal(self.b1 * x - self.a1 * y + self.z2 + ANTI_DENORMAL);
        self.z2 = flush_denormal(self.b2 * x - self.a2 * y + ANTI_DENORMAL);
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silk_attenuates_harsh_band_and_preserves_air() {
        let sr = 48000.0;
        let measure_rms = |freq_hz: f64, silk_amount: f64| -> f64 {
            let mut silk = SilkFilter::new(sr);
            let mut sum_sq = 0.0;
            let total = 4800;
            let settle = 2400;
            for i in 0..total {
                let x = 0.5 * (2.0 * PI * freq_hz * (i as f64) / sr).sin();
                let y = silk.process(x, silk_amount, 36.0);
                if i >= settle {
                    sum_sq += y * y;
                }
            }
            (sum_sq / ((total - settle) as f64)).sqrt()
        };

        let dry_3k7 = measure_rms(3750.0, 0.0);
        let wet_3k7 = measure_rms(3750.0, 1.0);
        let dry_12k = measure_rms(12000.0, 0.0);
        let wet_12k = measure_rms(12000.0, 1.0);

        let atten_3k7_db = 20.0 * (wet_3k7 / dry_3k7).log10();
        let atten_12k_db = 20.0 * (wet_12k / dry_12k).log10();

        assert!(
            atten_3k7_db < -2.0,
            "Expected >2 dB attenuation at 3.75 kHz, got {atten_3k7_db:.2} dB"
        );
        assert!(
            atten_12k_db > -1.0,
            "Expected 12 kHz air to be preserved (> -1 dB), got {atten_12k_db:.2} dB"
        );
    }
}
