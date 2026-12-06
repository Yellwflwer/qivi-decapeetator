use nih_plug::prelude::Enum;

/// Numerical ill-conditioned threshold for 1st-order ADAA.
/// When |x[n] - x[n-1]| < ADAA_EPSILON, we fall back to f(0.5 * (x[n] + x[n-1])).
const ADAA_EPSILON: f64 = 1.0e-5;

/// Anti-denormal threshold for Tape envelope follower feedback loop.
const ANTI_DENORMAL: f64 = 1.0e-24;

/// Tube circuit bias constant for asymmetric 2nd-order even harmonics.
const TUBE_BIAS: f64 = 0.28;
/// Precomputed tanh(TUBE_BIAS) and 1 / (1 - tanh^2(TUBE_BIAS)) to avoid per-sample trig/div.
const TUBE_TANH_B: f64 = 0.272_905_080_563_132_73;
const TUBE_NORM_INV: f64 = 1.0 / (1.0 - TUBE_TANH_B * TUBE_TANH_B);

/// Console circuit asymmetric blend bias constant.
const CONSOLE_BIAS: f64 = 0.35;
/// Precomputed tanh(CONSOLE_BIAS) and 1 / (1 - tanh^2(CONSOLE_BIAS)).
const CONSOLE_TANH_B: f64 = 0.336_375_544_336_332_21;
const CONSOLE_NORM_INV: f64 = 1.0 / (1.0 - CONSOLE_TANH_B * CONSOLE_TANH_B);

/// Transistor exponential drive steepness.
const TRANSISTOR_K: f64 = 1.5;

#[inline(always)]
fn flush_denormal(x: f64) -> f64 {
    if x.abs() < ANTI_DENORMAL {
        0.0
    } else {
        x
    }
}

/// The 5 analog-inspired saturation circuits.
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitType {
    #[name = "Tube"]
    Tube,
    #[name = "Tape"]
    Tape,
    #[name = "Console"]
    Console,
    #[name = "Transistor"]
    Transistor,
    #[name = "Hard Clip"]
    HardClip,
}

/// Numerically stable ln(cosh(u)) = |u| + ln(1 + exp(-2|u|)) - ln(2).
/// Prevents overflow for large |u| while remaining exact to machine precision.
#[inline(always)]
fn log_cosh(u: f64) -> f64 {
    let abs_u = u.abs();
    // For |u| > 20, exp(-2|u|) < 4.2e-18, so ln(1 + exp(-2|u|)) == 0 in f64.
    if abs_u > 20.0 {
        abs_u - std::f64::consts::LN_2
    } else {
        abs_u + (-2.0 * abs_u).exp().ln_1p() - std::f64::consts::LN_2
    }
}

/// Evaluates the instantaneous waveshaper f(x) for the given circuit.
#[inline(always)]
pub fn eval_waveshaper(circuit: CircuitType, x: f64) -> f64 {
    match circuit {
        CircuitType::Tube => {
            // Biased triode-style tanh normalized for unity small-signal gain at x = 0:
            // f(x) = (tanh(x + b) - tanh(b)) / (1 - tanh^2(b))
            ((x + TUBE_BIAS).tanh() - TUBE_TANH_B) * TUBE_NORM_INV
        }
        CircuitType::Tape => {
            // Smooth algebraic soft-clipper with gentle knee and subtle odd harmonics:
            // f(x) = x / sqrt(1 + x^2)
            x / (1.0 + x * x).sqrt()
        }
        CircuitType::Console => {
            // Transformer-style blend: 75% symmetric tanh (3rd harmonic) + 25% biased tanh (2nd harmonic)
            let sym = x.tanh();
            let asym = ((x + CONSOLE_BIAS).tanh() - CONSOLE_TANH_B) * CONSOLE_NORM_INV;
            0.75 * sym + 0.25 * asym
        }
        CircuitType::Transistor => {
            // Gritty solid-state diode/transistor clipper with strong odd harmonics:
            // f(x) = sgn(x) * (1 - exp(-k * |x|)) / k  (unity small-signal gain at x = 0)
            let abs_x = x.abs();
            x.signum() * (1.0 - (-TRANSISTOR_K * abs_x).exp()) / TRANSISTOR_K
        }
        CircuitType::HardClip => {
            // Sharp peak-limiting hard clipper:
            // f(x) = clamp(x, -1, 1)
            x.clamp(-1.0, 1.0)
        }
    }
}

/// Evaluates the exact analytical first antiderivative F(x) = integral of f(x) dx.
#[inline(always)]
pub fn eval_antiderivative(circuit: CircuitType, x: f64) -> f64 {
    match circuit {
        CircuitType::Tube => {
            // F(x) = (ln(cosh(x + b)) - x * tanh(b)) / (1 - tanh^2(b))
            (log_cosh(x + TUBE_BIAS) - x * TUBE_TANH_B) * TUBE_NORM_INV
        }
        CircuitType::Tape => {
            // F(x) = sqrt(1 + x^2)
            (1.0 + x * x).sqrt()
        }
        CircuitType::Console => {
            // F(x) = 0.75 * ln(cosh(x)) + 0.25 * (ln(cosh(x + b)) - x * tanh(b)) / (1 - tanh^2(b))
            let f_sym = log_cosh(x);
            let f_asym = (log_cosh(x + CONSOLE_BIAS) - x * CONSOLE_TANH_B) * CONSOLE_NORM_INV;
            0.75 * f_sym + 0.25 * f_asym
        }
        CircuitType::Transistor => {
            // F(x) = (|x| + (exp(-k * |x|) - 1) / k) / k
            let abs_x = x.abs();
            (abs_x + ((-TRANSISTOR_K * abs_x).exp() - 1.0) / TRANSISTOR_K) / TRANSISTOR_K
        }
        CircuitType::HardClip => {
            // Continuous antiderivative of clamp(x, -1, 1):
            //   -x - 0.5   for x < -1
            //   0.5 * x^2  for -1 <= x <= 1
            //    x - 0.5   for x > 1
            if x < -1.0 {
                -x - 0.5
            } else if x > 1.0 {
                x - 0.5
            } else {
                0.5 * x * x
            }
        }
    }
}

/// Per-channel 1st-Order Antiderivative Anti-Aliasing (ADAA) waveshaper state.
#[derive(Debug, Clone)]
pub struct AdaaWaveshaper {
    x_prev: f64,
    f_prev: f64,
    last_circuit: CircuitType,
    /// Envelope follower state used for Tape hysteresis-style dynamic compression.
    tape_env: f64,
    env_attack_coeff: f64,
    env_release_coeff: f64,
}

impl AdaaWaveshaper {
    pub fn new(sample_rate: f64) -> Self {
        let mut instance = Self {
            x_prev: 0.0,
            f_prev: eval_antiderivative(CircuitType::Tube, 0.0),
            last_circuit: CircuitType::Tube,
            tape_env: 0.0,
            env_attack_coeff: 0.0,
            env_release_coeff: 0.0,
        };
        instance.set_sample_rate(sample_rate);
        instance
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sr = sample_rate.max(1.0);
        // Fast attack (~2 ms) and smooth release (~60 ms) for tape hysteresis-style compression
        self.env_attack_coeff = (-1.0 / (0.002 * sr)).exp();
        self.env_release_coeff = (-1.0 / (0.060 * sr)).exp();
    }

    pub fn reset(&mut self, circuit: CircuitType) {
        self.x_prev = 0.0;
        self.last_circuit = circuit;
        self.f_prev = eval_antiderivative(circuit, 0.0);
        self.tape_env = 0.0;
    }

    /// Processes a single sample using 1st-order ADAA with ill-conditioned fallback.
    #[inline(always)]
    pub fn process(&mut self, circuit: CircuitType, input: f64) -> f64 {
        // Keep F_prev consistent if the user switched circuits between samples
        if circuit != self.last_circuit {
            self.f_prev = eval_antiderivative(circuit, self.x_prev);
            self.last_circuit = circuit;
        }

        // Tape hysteresis-style dynamic compression: gently increases effective drive
        // based on signal envelope while softly compressing transients.
        let x = if circuit == CircuitType::Tape {
            let abs_in = input.abs() + ANTI_DENORMAL;
            let coeff = if abs_in > self.tape_env {
                self.env_attack_coeff
            } else {
                self.env_release_coeff
            };
            self.tape_env = flush_denormal(coeff * self.tape_env + (1.0 - coeff) * abs_in);
            // Subtle program-dependent saturation compression
            input / (1.0 + 0.25 * self.tape_env)
        } else {
            input
        };

        let f_curr = eval_antiderivative(circuit, x);
        let diff = x - self.x_prev;

        let out = if diff.abs() < ADAA_EPSILON {
            // Ill-conditioned fallback: evaluate waveshaper at midpoint
            eval_waveshaper(circuit, 0.5 * (x + self.x_prev))
        } else {
            (f_curr - self.f_prev) / diff
        };

        self.x_prev = x;
        self.f_prev = f_curr;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_CIRCUITS: [CircuitType; 5] = [
        CircuitType::Tube,
        CircuitType::Tape,
        CircuitType::Console,
        CircuitType::Transistor,
        CircuitType::HardClip,
    ];

    #[test]
    fn zero_input_gives_zero_output() {
        for &circuit in &ALL_CIRCUITS {
            let y = eval_waveshaper(circuit, 0.0);
            assert!(
                y.abs() < 1.0e-12,
                "Expected f(0) == 0 for {circuit:?}, got {y}"
            );
        }
    }

    #[test]
    fn antiderivatives_match_waveshapers() {
        let h = 1.0e-6;
        let test_points = [-3.5, -1.2, -0.4, -0.05, 0.05, 0.4, 1.2, 3.5];

        for &circuit in &ALL_CIRCUITS {
            for &x in &test_points {
                let numerical_deriv =
                    (eval_antiderivative(circuit, x + h) - eval_antiderivative(circuit, x - h))
                        / (2.0 * h);
                let analytical = eval_waveshaper(circuit, x);
                assert!(
                    (numerical_deriv - analytical).abs() < 1.0e-5,
                    "Antiderivative mismatch for {circuit:?} at x={x}: {numerical_deriv} vs {analytical}"
                );
            }
        }
    }

    #[test]
    fn adaa_fallback_handles_near_identical_samples() {
        for &circuit in &ALL_CIRCUITS {
            let mut shaper = AdaaWaveshaper::new(48000.0);
            let _ = shaper.process(circuit, 0.5);
            // Delta = 1e-8 < ADAA_EPSILON (1e-5) -> triggers midpoint fallback
            let out = shaper.process(circuit, 0.5 + 1.0e-8);
            assert!(out.is_finite(), "Non-finite output for {circuit:?}");
            let expected = eval_waveshaper(circuit, 0.5 + 0.5e-8);
            if circuit != CircuitType::Tape {
                assert!(
                    (out - expected).abs() < 1.0e-12,
                    "Fallback mismatch for {circuit:?}: {out} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn precomputed_bias_constants_are_exact() {
        assert!((TUBE_TANH_B - TUBE_BIAS.tanh()).abs() < 1.0e-15);
        assert!((CONSOLE_TANH_B - CONSOLE_BIAS.tanh()).abs() < 1.0e-15);
    }

    #[test]
    fn extreme_drive_and_silence_decay_stay_finite_and_denormal_free() {
        for &circuit in &ALL_CIRCUITS {
            let mut shaper = AdaaWaveshaper::new(48000.0);
            for &x in &[-1000.0, 1000.0, -50.0, 50.0, 0.0, 1.0e-30, -1.0e-30] {
                let y = shaper.process(circuit, x);
                assert!(y.is_finite(), "Non-finite output for {circuit:?} at x={x}");
            }
            for _ in 0..20000 {
                let y = shaper.process(circuit, 0.0);
                assert!(y.is_finite());
            }
            assert!(
                shaper.tape_env == 0.0 || shaper.tape_env.abs() >= ANTI_DENORMAL,
                "Tape envelope entered subnormal range: {}",
                shaper.tape_env
            );
        }
    }
}
