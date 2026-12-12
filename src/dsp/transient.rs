use std::f64::consts::LN_10;

/// Anti-denormal offset to prevent CPU spikes on silence/decay tails.
const ANTI_DENORMAL: f64 = 1.0e-24;
/// Conversion factor for `10^(db / 20) = exp(db * LN_10 / 20)`.
const DB_TO_GAIN_LN: f64 = LN_10 * 0.05;

/// Flushes sub-normal values to zero.
#[inline(always)]
fn flush_denormal(x: f64) -> f64 {
    if x.abs() < ANTI_DENORMAL {
        0.0
    } else {
        x
    }
}

/// Output pair from splitting an input sample into Transient and Body (Sustain) streams.
#[derive(Debug, Clone, Copy)]
pub struct SplitSample {
    pub transient: f64,
    pub body: f64,
}

/// Dual-envelope follower detector that splits an audio signal into a
/// `Transient` stream and a `Body (Sustain)` stream such that `x = x_transient + x_body`.
///
/// Uses a fast attack (~0.5 ms) vs. slow attack (~25 ms) with a matched release (~60 ms)
/// so steady-state sustain converges on both envelopes while sharp onsets create a positive
/// envelope differential.
#[derive(Debug, Clone)]
pub struct TransientBodySplitter {
    env_fast: f64,
    env_slow: f64,
    attack_fast_coeff: f64,
    attack_slow_coeff: f64,
    release_coeff: f64,
}

impl TransientBodySplitter {
    pub fn new(sample_rate: f64) -> Self {
        let mut splitter = Self {
            env_fast: 0.0,
            env_slow: 0.0,
            attack_fast_coeff: 0.0,
            attack_slow_coeff: 0.0,
            release_coeff: 0.0,
        };
        splitter.set_sample_rate(sample_rate);
        splitter
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sr = sample_rate.max(10.0);
        // Fast attack: ~0.5 ms, Slow attack: ~25 ms, Matched release: ~60 ms
        self.attack_fast_coeff = (-1.0 / (0.0005 * sr)).exp();
        self.attack_slow_coeff = (-1.0 / (0.025 * sr)).exp();
        self.release_coeff = (-1.0 / (0.060 * sr)).exp();
    }

    pub fn reset(&mut self) {
        self.env_fast = 0.0;
        self.env_slow = 0.0;
    }

    /// Splits `x` into `(x_transient, x_body)` where `x_transient + x_body == x`.
    #[inline(always)]
    pub fn process(&mut self, x: f64) -> SplitSample {
        let abs_x = x.abs() + ANTI_DENORMAL;

        let c_fast = if abs_x > self.env_fast {
            self.attack_fast_coeff
        } else {
            self.release_coeff
        };
        self.env_fast = flush_denormal(c_fast * self.env_fast + (1.0 - c_fast) * abs_x);

        let c_slow = if abs_x > self.env_slow {
            self.attack_slow_coeff
        } else {
            self.release_coeff
        };
        self.env_slow = flush_denormal(c_slow * self.env_slow + (1.0 - c_slow) * abs_x);

        // Positive differential isolates attack transients; matched release keeps sustain clean.
        let diff = (self.env_fast - self.env_slow).max(0.0);
        let transient_ratio = (2.0 * diff / (self.env_fast + 1.0e-12)).clamp(0.0, 1.0);

        let transient = transient_ratio * x;
        let body = (1.0 - transient_ratio) * x;

        SplitSample { transient, body }
    }
}

/// Computes independent drive gains for the Transient and Body paths from the
/// `Punch / Body` balance (`-1.0` = Punch/Transient focus, `+1.0` = Body/Sustain focus)
/// and total `Drive + Punish` in dB.
///
/// At `balance = 0.0`, both paths receive `1.0 * total_drive_db`.
/// At `balance = +1.0` (Body), transients stay at `0.0 dB` (unity crisp pass-through)
/// while body receives `1.5x` drive dB (up to 54 dB).
/// At `balance = -1.0` (Punch), transients receive `1.5x` drive dB while body stays at `0.0 dB`.
#[inline(always)]
pub fn compute_split_drive_gains(total_drive_db: f64, punch_body_balance: f64) -> (f64, f64) {
    let b = punch_body_balance.clamp(-1.0, 1.0);
    let transient_factor = if b < 0.0 {
        1.0 + 0.5 * (-b)
    } else {
        1.0 - b
    };
    let body_factor = if b > 0.0 {
        1.0 + 0.5 * b
    } else {
        1.0 + b
    };

    let transient_db = (total_drive_db * transient_factor).clamp(0.0, 54.0);
    let body_db = (total_drive_db * body_factor).clamp(0.0, 54.0);

    (
        (transient_db * DB_TO_GAIN_LN).exp(),
        (body_db * DB_TO_GAIN_LN).exp(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_reconstructs_input_exactly() {
        let mut splitter = TransientBodySplitter::new(48000.0);
        for i in 0..2000 {
            let x = if i < 100 {
                0.0
            } else if i < 150 {
                0.9 * ((i as f64) * 0.2).sin()
            } else {
                0.3 * ((i as f64) * 0.05).sin()
            };
            let split = splitter.process(x);
            assert!(
                (split.transient + split.body - x).abs() < 1.0e-14,
                "Reconstruction failed at sample {i}"
            );
        }
    }

    #[test]
    fn transient_dominates_onset_and_body_dominates_sustain() {
        let mut splitter = TransientBodySplitter::new(48000.0);
        // Silence then sudden impulse/step
        for _ in 0..500 {
            let _ = splitter.process(0.0);
        }
        // Onset: first few samples of a 1.0 step
        let mut onset_t_sum = 0.0;
        let mut onset_b_sum = 0.0;
        for _ in 0..24 {
            let s = splitter.process(1.0);
            onset_t_sum += s.transient.abs();
            onset_b_sum += s.body.abs();
        }
        assert!(
            onset_t_sum > onset_b_sum,
            "Expected transient > body at onset: t={onset_t_sum}, b={onset_b_sum}"
        );

        // Long sustain: after ~200 ms, slow envelope catches up so body dominates
        for _ in 0..10000 {
            let _ = splitter.process(1.0);
        }
        let sustain = splitter.process(1.0);
        assert!(
            sustain.body.abs() > sustain.transient.abs(),
            "Expected body > transient during sustain: t={}, b={}",
            sustain.transient,
            sustain.body
        );
    }
}
