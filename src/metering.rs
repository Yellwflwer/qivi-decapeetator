use nih_plug::prelude::AtomicF32;
use std::sync::atomic::Ordering;

/// Floor in dBFS for peak/RMS meters.
pub const METER_FLOOR_DB: f32 = -60.0;
/// Anti-denormal offset for envelope smoothing loops.
const ANTI_DENORMAL: f64 = 1.0e-24;
/// Minimum RMS level (in dBFS) required before computing Crest Factor Reduction.
const CFR_GATE_DB: f64 = -54.0;
/// Decimation factor (in samples) for Crest Factor Reduction `log10` computation.
const CFR_CTRL_DECIMATION: u32 = 32;

#[inline(always)]
fn flush_denormal(x: f64) -> f64 {
    if x.abs() < ANTI_DENORMAL {
        0.0
    } else {
        x
    }
}

#[inline(always)]
fn linear_to_db_clamped(linear: f64) -> f64 {
    if linear <= 1.0e-6 {
        METER_FLOOR_DB as f64
    } else {
        (20.0 * linear.log10()).clamp(METER_FLOOR_DB as f64, 12.0)
    }
}

/// Lock-free atomic bridge shared via `Arc` between the real-time audio thread and the GUI.
/// All loads and stores use `Ordering::Relaxed` with zero allocations or locks.
pub struct MeteringBridge {
    pub input_peak_db: AtomicF32,
    pub input_rms_db: AtomicF32,
    pub output_peak_db: AtomicF32,
    pub output_rms_db: AtomicF32,
    /// Real-time Crest Factor Reduction (`Crest_in - Crest_out`) in dB.
    /// Positive values indicate transient rounding/compression; negative values indicate expansion.
    pub crest_reduction_db: AtomicF32,
}

impl Default for MeteringBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl MeteringBridge {
    pub fn new() -> Self {
        Self {
            input_peak_db: AtomicF32::new(METER_FLOOR_DB),
            input_rms_db: AtomicF32::new(METER_FLOOR_DB),
            output_peak_db: AtomicF32::new(METER_FLOOR_DB),
            output_rms_db: AtomicF32::new(METER_FLOOR_DB),
            crest_reduction_db: AtomicF32::new(0.0),
        }
    }

    pub fn reset(&self) {
        self.input_peak_db.store(METER_FLOOR_DB, Ordering::Relaxed);
        self.input_rms_db.store(METER_FLOOR_DB, Ordering::Relaxed);
        self.output_peak_db.store(METER_FLOOR_DB, Ordering::Relaxed);
        self.output_rms_db.store(METER_FLOOR_DB, Ordering::Relaxed);
        self.crest_reduction_db.store(0.0, Ordering::Relaxed);
    }

    #[inline(always)]
    pub fn read_snapshot(&self) -> MeterSnapshot {
        MeterSnapshot {
            input_peak_db: self.input_peak_db.load(Ordering::Relaxed),
            input_rms_db: self.input_rms_db.load(Ordering::Relaxed),
            output_peak_db: self.output_peak_db.load(Ordering::Relaxed),
            output_rms_db: self.output_rms_db.load(Ordering::Relaxed),
            crest_reduction_db: self.crest_reduction_db.load(Ordering::Relaxed),
        }
    }
}

/// Plain-value snapshot consumed by the GUI on each frame.
#[derive(Debug, Clone, Copy)]
pub struct MeterSnapshot {
    pub input_peak_db: f32,
    pub input_rms_db: f32,
    pub output_peak_db: f32,
    pub output_rms_db: f32,
    pub crest_reduction_db: f32,
}

/// Real-time audio-thread peak, RMS, and Crest Factor Reduction tracker.
/// Zero allocations, zero locks, anti-denormal protected.
#[derive(Debug, Clone)]
pub struct MeteringTracker {
    in_peak_env: f64,
    in_power_env: f64,
    out_peak_env: f64,
    out_power_env: f64,
    cfr_smoothed_db: f64,
    peak_release_coeff: f64,
    rms_coeff: f64,
    cfr_coeff: f64,
    cfr_countdown: u32,
}

impl MeteringTracker {
    pub fn new(sample_rate: f64) -> Self {
        let mut tracker = Self {
            in_peak_env: 0.0,
            in_power_env: 0.0,
            out_peak_env: 0.0,
            out_power_env: 0.0,
            cfr_smoothed_db: 0.0,
            peak_release_coeff: 0.0,
            rms_coeff: 0.0,
            cfr_coeff: 0.0,
            cfr_countdown: 0,
        };
        tracker.set_sample_rate(sample_rate);
        tracker
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sr = sample_rate.max(1000.0);
        // Smooth 220 ms peak ballistic decay, 120 ms RMS integration, 90 ms decimated CFR smoothing
        self.peak_release_coeff = (-1.0 / (0.220 * sr)).exp();
        self.rms_coeff = (-1.0 / (0.120 * sr)).exp();
        self.cfr_coeff = (-(CFR_CTRL_DECIMATION as f64) / (0.090 * sr)).exp();
    }

    pub fn reset(&mut self) {
        self.in_peak_env = 0.0;
        self.in_power_env = 0.0;
        self.out_peak_env = 0.0;
        self.out_power_env = 0.0;
        self.cfr_smoothed_db = 0.0;
        self.cfr_countdown = 0;
    }

    /// Step 1: Capture pre-FX stereo input peak and RMS power.
    #[inline(always)]
    pub fn push_input_stereo(&mut self, l: f64, r: f64) {
        let peak = l.abs().max(r.abs()) + ANTI_DENORMAL;
        let sq = 0.5 * (l * l + r * r) + ANTI_DENORMAL;

        if peak > self.in_peak_env {
            self.in_peak_env = peak;
        } else {
            self.in_peak_env = flush_denormal(self.peak_release_coeff * self.in_peak_env);
        }

        self.in_power_env =
            flush_denormal(self.rms_coeff * self.in_power_env + (1.0 - self.rms_coeff) * sq);
    }

    /// Step 1: Capture pre-FX mono input peak and RMS power.
    #[inline(always)]
    pub fn push_input_mono(&mut self, x: f64) {
        self.push_input_stereo(x, x);
    }

    /// Step 10: Capture post-FX stereo output peak, RMS power, and update Crest Factor Reduction.
    #[inline(always)]
    pub fn push_output_stereo(&mut self, l: f64, r: f64) {
        let peak = l.abs().max(r.abs()) + ANTI_DENORMAL;
        let sq = 0.5 * (l * l + r * r) + ANTI_DENORMAL;

        if peak > self.out_peak_env {
            self.out_peak_env = peak;
        } else {
            self.out_peak_env = flush_denormal(self.peak_release_coeff * self.out_peak_env);
        }

        self.out_power_env =
            flush_denormal(self.rms_coeff * self.out_power_env + (1.0 - self.rms_coeff) * sq);

        // Decimate CFR log10 computation to every 32 samples (~0.67 ms at 48 kHz)
        // to eliminate 97% of per-sample sqrt/log10 overhead on the audio thread.
        if self.cfr_countdown == 0 {
            self.cfr_countdown = CFR_CTRL_DECIMATION - 1;
            let in_rms_db = linear_to_db_clamped(self.in_power_env.sqrt());
            let out_rms_db = linear_to_db_clamped(self.out_power_env.sqrt());

            let target_cfr = if in_rms_db > CFR_GATE_DB && out_rms_db > CFR_GATE_DB {
                let in_peak_db = linear_to_db_clamped(self.in_peak_env);
                let out_peak_db = linear_to_db_clamped(self.out_peak_env);
                let crest_in = (in_peak_db - in_rms_db).max(0.0);
                let crest_out = (out_peak_db - out_rms_db).max(0.0);
                (crest_in - crest_out).clamp(-6.0, 18.0)
            } else {
                0.0
            };

            self.cfr_smoothed_db = flush_denormal(
                self.cfr_coeff * self.cfr_smoothed_db + (1.0 - self.cfr_coeff) * target_cfr,
            );
        } else {
            self.cfr_countdown -= 1;
        }
    }

    /// Step 10: Capture post-FX mono output peak, RMS power, and update Crest Factor Reduction.
    #[inline(always)]
    pub fn push_output_mono(&mut self, x: f64) {
        self.push_output_stereo(x, x);
    }

    /// Publishes the latest metered values once per audio block to the lock-free `MeteringBridge`.
    #[inline(always)]
    pub fn publish(&self, bridge: &MeteringBridge) {
        let in_peak_db = linear_to_db_clamped(self.in_peak_env) as f32;
        let in_rms_db = linear_to_db_clamped(self.in_power_env.sqrt()) as f32;
        let out_peak_db = linear_to_db_clamped(self.out_peak_env) as f32;
        let out_rms_db = linear_to_db_clamped(self.out_power_env.sqrt()) as f32;
        let cfr_db = self.cfr_smoothed_db as f32;

        bridge.input_peak_db.store(in_peak_db, Ordering::Relaxed);
        bridge.input_rms_db.store(in_rms_db, Ordering::Relaxed);
        bridge.output_peak_db.store(out_peak_db, Ordering::Relaxed);
        bridge.output_rms_db.store(out_rms_db, Ordering::Relaxed);
        bridge.crest_reduction_db.store(cfr_db, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crest_factor_reduction_is_positive_when_peaks_are_clipped() {
        let sr = 48000.0;
        let mut tracker = MeteringTracker::new(sr);
        let bridge = MeteringBridge::new();

        // High-crest pulse train (peak 1.0, sparse duty cycle) clipped hard to 0.25
        for i in 0..24000 {
            let input: f64 = if i % 40 < 4 { 0.9 } else { 0.05 };
            let clipped = input.clamp(-0.25, 0.25);
            tracker.push_input_mono(input);
            tracker.push_output_mono(clipped);
        }
        tracker.publish(&bridge);

        let snap = bridge.read_snapshot();
        assert!(
            snap.crest_reduction_db > 1.0,
            "Expected positive Crest Factor Reduction on clipped pulses, got {:.2} dB",
            snap.crest_reduction_db
        );
    }

    #[test]
    fn silence_resets_crest_factor_reduction_to_zero() {
        let sr = 48000.0;
        let mut tracker = MeteringTracker::new(sr);
        let bridge = MeteringBridge::new();

        for _ in 0..48000 {
            tracker.push_input_stereo(0.0, 0.0);
            tracker.push_output_stereo(0.0, 0.0);
        }
        tracker.publish(&bridge);

        let snap = bridge.read_snapshot();
        assert!((snap.input_peak_db - METER_FLOOR_DB).abs() < 1.0e-3);
        assert!(snap.crest_reduction_db.abs() < 1.0e-3);
    }
}
