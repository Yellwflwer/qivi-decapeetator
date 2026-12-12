pub mod circuits;
pub mod filters;
pub mod routing;
pub mod transient;

use circuits::{AdaaWaveshaper, CircuitType};
use filters::{OnePoleFilter, SilkFilter, SvfFilter};
use transient::TransientBodySplitter;

/// Per-channel DSP processing chain supporting stereo and M/S split orchestration.
///
/// Signal flow stages on each channel:
/// - `process_pre_tone`: Step 2 (Pre-Saturation HPF & LPF) — runs in L/R domain.
/// - `process_saturation_core`: Steps 4, 5, 6 (Transient/Body Split, ADAA Core + Tape Roll-Off + DC Blocker, Silk De-Harsh) — runs in L/R or M/S domain.
#[derive(Debug, Clone)]
pub struct ChannelProcessor {
    hpf: SvfFilter,
    lpf: SvfFilter,
    transient_splitter: TransientBodySplitter,
    waveshaper_transient: AdaaWaveshaper,
    waveshaper_body: AdaaWaveshaper,
    tape_rolloff: OnePoleFilter,
    dc_blocker: OnePoleFilter,
    silk: SilkFilter,
}

impl ChannelProcessor {
    pub fn new(sample_rate: f64) -> Self {
        let mut hpf = SvfFilter::new(sample_rate);
        hpf.set_cutoff(20.0);

        let mut lpf = SvfFilter::new(sample_rate);
        lpf.set_cutoff(20000.0);

        let mut tape_rolloff = OnePoleFilter::new();
        tape_rolloff.set_cutoff(11500.0, sample_rate);

        let mut dc_blocker = OnePoleFilter::new();
        dc_blocker.set_cutoff(8.0, sample_rate);

        Self {
            hpf,
            lpf,
            transient_splitter: TransientBodySplitter::new(sample_rate),
            waveshaper_transient: AdaaWaveshaper::new(sample_rate),
            waveshaper_body: AdaaWaveshaper::new(sample_rate),
            tape_rolloff,
            dc_blocker,
            silk: SilkFilter::new(sample_rate),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.hpf.set_sample_rate(sample_rate);
        self.lpf.set_sample_rate(sample_rate);
        self.transient_splitter.set_sample_rate(sample_rate);
        self.waveshaper_transient.set_sample_rate(sample_rate);
        self.waveshaper_body.set_sample_rate(sample_rate);
        self.tape_rolloff.set_cutoff(11500.0, sample_rate);
        self.dc_blocker.set_cutoff(8.0, sample_rate);
        self.silk.set_sample_rate(sample_rate);
    }

    pub fn reset(&mut self, circuit: CircuitType) {
        self.hpf.reset();
        self.lpf.reset();
        self.transient_splitter.reset();
        self.waveshaper_transient.reset(circuit);
        self.waveshaper_body.reset(circuit);
        self.tape_rolloff.reset();
        self.dc_blocker.reset();
        self.silk.reset();
    }

    /// Step 2: Pre-Tone Shaping (smoothed pre-saturation High-Pass and Low-Pass filters).
    #[inline(always)]
    pub fn process_pre_tone(&mut self, input: f64, hpf_hz: f32, lpf_hz: f32) -> f64 {
        let mut shaped = input;

        self.hpf.set_cutoff(hpf_hz as f64);
        if hpf_hz > 20.5 {
            shaped = self.hpf.process_highpass(shaped);
        } else {
            let _ = self.hpf.process_highpass(shaped);
        }

        self.lpf.set_cutoff(lpf_hz as f64);
        if lpf_hz < 19950.0 {
            shaped = self.lpf.process_lowpass(shaped);
        } else {
            let _ = self.lpf.process_lowpass(shaped);
        }

        shaped
    }

    /// Steps 4, 5, 6: Transient/Body Split, ADAA Saturation Core (with Tape roll-off & DC blocker),
    /// and Smart De-Harsh (`Silk`) dynamic peaking filter.
    ///
    /// Receives precomputed `(transient_gain, body_gain)` so split drive `exp()` math is hoisted
    /// once per frame (shared across stereo L/R or M/S) and skipped when parameters are steady.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub fn process_saturation_core(
        &mut self,
        shaped: f64,
        circuit: CircuitType,
        total_drive_db: f64,
        transient_gain: f64,
        body_gain: f64,
        silk_amount: f64,
    ) -> f64 {
        // 4. Transient / Body Split
        let split = self.transient_splitter.process(shaped);

        // 5. ADAA Saturation Core (independent Transient & Body paths)
        let sat_transient = self
            .waveshaper_transient
            .process(circuit, split.transient * transient_gain);
        let sat_body = self
            .waveshaper_body
            .process(circuit, split.body * body_gain);
        let mut wet = sat_transient + sat_body;

        // Tape-specific gentle high-end roll-off
        if circuit == CircuitType::Tape {
            wet = self.tape_rolloff.process_lowpass(wet);
        } else {
            let _ = self.tape_rolloff.process_lowpass(wet);
        }

        // Remove DC offset introduced by asymmetric circuits (Tube, Console)
        wet = self.dc_blocker.process_highpass(wet);

        // 6. Smart De-Harsh ("Silk") dynamic 2.5-5.5 kHz peaking filter
        self.silk.process(wet, silk_amount, total_drive_db)
    }
}
