pub mod dsp;
pub mod metering;
pub mod ui;

use dsp::circuits::CircuitType;
use dsp::routing::{
    compute_output_sample, decode_ms, encode_ms, sanitize_input, sanitize_output,
    PerceptualAutoGain,
};
use dsp::transient::compute_split_drive_gains;
use dsp::ChannelProcessor;
use metering::{MeteringBridge, MeteringTracker};
use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use std::sync::Arc;

/// Main plugin state for QIVI DecaPEEtator.
pub struct QiviDecaPeetator {
    params: Arc<QiviDecaPeetatorParams>,
    /// Pre-allocated per-channel DSP processors (allocated in `initialize()`).
    channels: Vec<ChannelProcessor>,
    /// Stereo-linked K-weighted RMS Perceptual Auto-Gain tracker.
    auto_gain: PerceptualAutoGain,
    /// Audio-thread peak/RMS/Crest Factor Reduction tracker.
    meter_tracker: MeteringTracker,
    /// Lock-free atomic metering bridge shared with the GUI.
    metering: Arc<MeteringBridge>,
    /// Cached sample rate from `initialize()` for manual smoothers.
    sample_rate: f32,
    /// Smoothed Punish boost in dB (0.0 dB when off, +18.0 dB when on).
    punish_db_smoother: Smoother<f32>,
    last_punish_state: bool,
    /// Smoothed Silk de-harsh enable amount (0.0 when off, 1.0 when on).
    silk_smoother: Smoother<f32>,
    last_silk_state: bool,
    /// Smoothed Perceptual Auto-Gain enable amount (0.0 when off, 1.0 when on).
    auto_gain_smoother: Smoother<f32>,
    last_auto_gain_state: bool,
    /// Smoothed True Delta audition blend (0.0 when off, 1.0 when on).
    delta_smoother: Smoother<f32>,
    last_delta_state: bool,
    /// Cached per-frame gain conversions to skip redundant `exp`/`powf` when smoothers settle.
    cached_drive_db: f64,
    cached_punch_body: f64,
    cached_transient_gain: f64,
    cached_body_gain: f64,
    cached_output_trim_db: f32,
    cached_output_gain: f64,
}

#[derive(Params)]
pub struct QiviDecaPeetatorParams {
    /// Persisted editor window state.
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,

    #[id = "circuit"]
    pub circuit: EnumParam<CircuitType>,

    #[id = "ms_mode"]
    pub ms_mode: BoolParam,

    #[id = "side_circuit"]
    pub side_circuit: EnumParam<CircuitType>,

    #[id = "drive"]
    pub drive_db: FloatParam,

    #[id = "punish"]
    pub punish: BoolParam,

    #[id = "punch_body"]
    pub punch_body: FloatParam,

    #[id = "silk"]
    pub silk: BoolParam,

    #[id = "auto_gain"]
    pub auto_gain: BoolParam,

    #[id = "delta"]
    pub delta: BoolParam,

    #[id = "hpf"]
    pub high_pass_hz: FloatParam,

    #[id = "lpf"]
    pub low_pass_hz: FloatParam,

    #[id = "output"]
    pub output_trim_db: FloatParam,

    #[id = "mix"]
    pub mix: FloatParam,
}

impl Default for QiviDecaPeetator {
    fn default() -> Self {
        Self {
            params: Arc::new(QiviDecaPeetatorParams::default()),
            channels: Vec::new(),
            auto_gain: PerceptualAutoGain::new(44100.0),
            meter_tracker: MeteringTracker::new(44100.0),
            metering: Arc::new(MeteringBridge::new()),
            sample_rate: 44100.0,
            punish_db_smoother: Smoother::new(SmoothingStyle::Linear(10.0)),
            last_punish_state: false,
            silk_smoother: Smoother::new(SmoothingStyle::Linear(10.0)),
            last_silk_state: false,
            auto_gain_smoother: Smoother::new(SmoothingStyle::Linear(15.0)),
            last_auto_gain_state: false,
            delta_smoother: Smoother::new(SmoothingStyle::Linear(10.0)),
            last_delta_state: false,
            cached_drive_db: f64::NAN,
            cached_punch_body: f64::NAN,
            cached_transient_gain: 1.0,
            cached_body_gain: 1.0,
            cached_output_trim_db: f32::NAN,
            cached_output_gain: 1.0,
        }
    }
}

impl Default for QiviDecaPeetatorParams {
    fn default() -> Self {
        Self {
            editor_state: ui::default_state(),

            circuit: EnumParam::new("Circuit", CircuitType::Tube),

            ms_mode: BoolParam::new("M/S Mode", false),

            side_circuit: EnumParam::new("Side Circuit", CircuitType::Tape),

            drive_db: FloatParam::new(
                "Drive",
                6.0,
                FloatRange::Linear {
                    min: 0.0,
                    max: 36.0,
                },
            )
            .with_smoother(SmoothingStyle::Linear(10.0))
            .with_unit(" dB")
            .with_step_size(0.1),

            punish: BoolParam::new("Punish", false),

            punch_body: FloatParam::new(
                "Punch / Body",
                0.0,
                FloatRange::Linear {
                    min: -1.0,
                    max: 1.0,
                },
            )
            .with_smoother(SmoothingStyle::Linear(10.0))
            .with_step_size(0.01),

            silk: BoolParam::new("Silk", false),

            auto_gain: BoolParam::new("Auto-Gain", false),

            delta: BoolParam::new("Delta", false),

            high_pass_hz: FloatParam::new(
                "High-Pass",
                20.0,
                FloatRange::Skewed {
                    min: 20.0,
                    max: 500.0,
                    factor: FloatRange::skew_factor(-2.0),
                },
            )
            .with_smoother(SmoothingStyle::Logarithmic(15.0))
            .with_value_to_string(formatters::v2s_f32_hz_then_khz(0))
            .with_string_to_value(formatters::s2v_f32_hz_then_khz()),

            low_pass_hz: FloatParam::new(
                "Low-Pass",
                20000.0,
                FloatRange::Skewed {
                    min: 1000.0,
                    max: 20000.0,
                    factor: FloatRange::skew_factor(-2.0),
                },
            )
            .with_smoother(SmoothingStyle::Logarithmic(15.0))
            .with_value_to_string(formatters::v2s_f32_hz_then_khz(1))
            .with_string_to_value(formatters::s2v_f32_hz_then_khz()),

            output_trim_db: FloatParam::new(
                "Output Trim",
                0.0,
                FloatRange::Linear {
                    min: -24.0,
                    max: 24.0,
                },
            )
            .with_smoother(SmoothingStyle::Linear(10.0))
            .with_unit(" dB")
            .with_step_size(0.1),

            mix: FloatParam::new(
                "Dry/Wet Mix",
                1.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_smoother(SmoothingStyle::Linear(10.0))
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
        }
    }
}

impl Plugin for QiviDecaPeetator {
    const NAME: &'static str = "QIVI DecaPEEtator";
    const VENDOR: &'static str = "QIVI";
    const URL: &'static str = "https://qiviaudio.com";
    const EMAIL: &'static str = "support@qiviaudio.com";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::None;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        ui::create(
            self.params.clone(),
            self.metering.clone(),
            self.params.editor_state.clone(),
        )
    }

    fn initialize(
        &mut self,
        audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl InitContext<Self>,
    ) -> bool {
        // Explicitly report zero latency for phase-accurate Dry/Wet and True Delta
        context.set_latency_samples(0);

        let num_channels = audio_io_layout
            .main_output_channels
            .map(|c| c.get() as usize)
            .unwrap_or(2);
        self.sample_rate = buffer_config.sample_rate;
        let sample_rate = self.sample_rate as f64;

        // Pre-allocate all per-channel DSP state in initialize() — never in process()
        self.channels.clear();
        self.channels.reserve_exact(num_channels);
        for _ in 0..num_channels {
            self.channels.push(ChannelProcessor::new(sample_rate));
        }

        self.auto_gain.set_sample_rate(sample_rate);
        self.auto_gain.reset();
        self.meter_tracker.set_sample_rate(sample_rate);
        self.meter_tracker.reset();
        self.metering.reset();

        let punish_on = self.params.punish.value();
        self.last_punish_state = punish_on;
        self.punish_db_smoother
            .reset(if punish_on { 18.0 } else { 0.0 });

        let silk_on = self.params.silk.value();
        self.last_silk_state = silk_on;
        self.silk_smoother.reset(if silk_on { 1.0 } else { 0.0 });

        let auto_gain_on = self.params.auto_gain.value();
        self.last_auto_gain_state = auto_gain_on;
        self.auto_gain_smoother
            .reset(if auto_gain_on { 1.0 } else { 0.0 });

        let delta_on = self.params.delta.value();
        self.last_delta_state = delta_on;
        self.delta_smoother.reset(if delta_on { 1.0 } else { 0.0 });

        true
    }

    fn reset(&mut self) {
        let circuit = self.params.circuit.value();
        let side_circuit = self.params.side_circuit.value();
        let ms_mode = self.params.ms_mode.value();
        for (idx, ch) in self.channels.iter_mut().enumerate() {
            let ch_circuit = if ms_mode && idx == 1 {
                side_circuit
            } else {
                circuit
            };
            ch.reset(ch_circuit);
        }

        self.auto_gain.reset();
        self.meter_tracker.reset();
        self.metering.reset();

        let punish_on = self.params.punish.value();
        self.last_punish_state = punish_on;
        self.punish_db_smoother
            .reset(if punish_on { 18.0 } else { 0.0 });

        let silk_on = self.params.silk.value();
        self.last_silk_state = silk_on;
        self.silk_smoother.reset(if silk_on { 1.0 } else { 0.0 });

        let auto_gain_on = self.params.auto_gain.value();
        self.last_auto_gain_state = auto_gain_on;
        self.auto_gain_smoother
            .reset(if auto_gain_on { 1.0 } else { 0.0 });

        let delta_on = self.params.delta.value();
        self.last_delta_state = delta_on;
        self.delta_smoother.reset(if delta_on { 1.0 } else { 0.0 });
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let circuit = self.params.circuit.value();
        let ms_mode = self.params.ms_mode.value();
        let side_circuit = self.params.side_circuit.value();

        let punish_on = self.params.punish.value();
        if punish_on != self.last_punish_state {
            self.last_punish_state = punish_on;
            self.punish_db_smoother
                .set_target(self.sample_rate, if punish_on { 18.0 } else { 0.0 });
        }

        let silk_on = self.params.silk.value();
        if silk_on != self.last_silk_state {
            self.last_silk_state = silk_on;
            self.silk_smoother
                .set_target(self.sample_rate, if silk_on { 1.0 } else { 0.0 });
        }

        let auto_gain_on = self.params.auto_gain.value();
        if auto_gain_on != self.last_auto_gain_state {
            self.last_auto_gain_state = auto_gain_on;
            self.auto_gain_smoother
                .set_target(self.sample_rate, if auto_gain_on { 1.0 } else { 0.0 });
        }

        let delta_on = self.params.delta.value();
        if delta_on != self.last_delta_state {
            self.last_delta_state = delta_on;
            self.delta_smoother
                .set_target(self.sample_rate, if delta_on { 1.0 } else { 0.0 });
        }

        let num_samples = buffer.samples();
        let slices = buffer.as_slice();

        if slices.len() >= 2 && self.channels.len() >= 2 {
            let (left_slice, right_rest) = slices.split_at_mut(1);
            let left = &mut left_slice[0];
            let right = &mut right_rest[0];

            let (ch0_slice, ch1_rest) = self.channels.split_at_mut(1);
            let ch0 = &mut ch0_slice[0];
            let ch1 = &mut ch1_rest[0];

            let (circuit_0, circuit_1) = if ms_mode {
                (circuit, side_circuit)
            } else {
                (circuit, circuit)
            };

            for i in 0..num_samples {
                let drive_db = self.params.drive_db.smoothed.next();
                let punish_db = self.punish_db_smoother.next();
                let total_drive_db = (drive_db + punish_db) as f64;

                let punch_body_balance = self.params.punch_body.smoothed.next() as f64;
                if (total_drive_db - self.cached_drive_db).abs() > 1.0e-6
                    || (punch_body_balance - self.cached_punch_body).abs() > 1.0e-6
                {
                    self.cached_drive_db = total_drive_db;
                    self.cached_punch_body = punch_body_balance;
                    let (t_gain, b_gain) =
                        compute_split_drive_gains(total_drive_db, punch_body_balance);
                    self.cached_transient_gain = t_gain;
                    self.cached_body_gain = b_gain;
                }
                let transient_gain = self.cached_transient_gain;
                let body_gain = self.cached_body_gain;

                let silk_amount = self.silk_smoother.next() as f64;
                let auto_gain_amount = self.auto_gain_smoother.next() as f64;
                let delta_amount = self.delta_smoother.next() as f64;
                let hpf_hz = self.params.high_pass_hz.smoothed.next();
                let lpf_hz = self.params.low_pass_hz.smoothed.next();

                let output_trim_db = self.params.output_trim_db.smoothed.next();
                if (output_trim_db - self.cached_output_trim_db).abs() > 1.0e-5 {
                    self.cached_output_trim_db = output_trim_db;
                    self.cached_output_gain = util::db_to_gain(output_trim_db) as f64;
                }
                let output_gain = self.cached_output_gain;
                let mix = self.params.mix.smoothed.next() as f64;

                // 1. Input Capture & Metering (guarded against upstream NaN/Inf)
                let dry_l = sanitize_input(left[i]);
                let dry_r = sanitize_input(right[i]);
                self.meter_tracker.push_input_stereo(dry_l, dry_r);

                // 2. Pre-Tone Shaping (L/R pre-saturation HPF & LPF)
                let shaped_l = ch0.process_pre_tone(dry_l, hpf_hz, lpf_hz);
                let shaped_r = ch1.process_pre_tone(dry_r, hpf_hz, lpf_hz);

                // 3. M/S Encoding (Conditional)
                let (core_in_0, core_in_1) = if ms_mode {
                    encode_ms(shaped_l, shaped_r)
                } else {
                    (shaped_l, shaped_r)
                };

                // 4. Transient/Body Split, 5. ADAA Saturation Core, 6. Smart De-Harsh ("Silk")
                let core_out_0 = ch0.process_saturation_core(
                    core_in_0,
                    circuit_0,
                    total_drive_db,
                    transient_gain,
                    body_gain,
                    silk_amount,
                );
                let core_out_1 = ch1.process_saturation_core(
                    core_in_1,
                    circuit_1,
                    total_drive_db,
                    transient_gain,
                    body_gain,
                    silk_amount,
                );

                // 7. M/S Decoding (Conditional)
                let (wet_l_raw, wet_r_raw) = if ms_mode {
                    decode_ms(core_out_0, core_out_1)
                } else {
                    (core_out_0, core_out_1)
                };

                // 8. Perceptual Auto-Gain
                let ag = self.auto_gain.process_stereo(
                    dry_l,
                    dry_r,
                    wet_l_raw,
                    wet_r_raw,
                    auto_gain_amount,
                    delta_amount > 1.0e-5,
                );
                let wet_l = wet_l_raw * ag.applied_gain;
                let wet_r = wet_r_raw * ag.applied_gain;

                // 9. Output Stage (Delta vs. Mix + Output Trim)
                let out_l = compute_output_sample(
                    dry_l,
                    wet_l,
                    ag.dry_match_gain,
                    mix,
                    output_gain,
                    delta_amount,
                );
                let out_r = compute_output_sample(
                    dry_r,
                    wet_r,
                    ag.dry_match_gain,
                    mix,
                    output_gain,
                    delta_amount,
                );

                // 10. Safety Guard & Output Metering
                let safe_l = sanitize_output(out_l);
                let safe_r = sanitize_output(out_r);
                self.meter_tracker
                    .push_output_stereo(safe_l as f64, safe_r as f64);
                left[i] = safe_l;
                right[i] = safe_r;
            }
            self.meter_tracker.publish(&self.metering);
        } else if !slices.is_empty() && !self.channels.is_empty() {
            let mono = &mut slices[0];
            let ch0 = &mut self.channels[0];

            for sample in mono.iter_mut().take(num_samples) {
                let drive_db = self.params.drive_db.smoothed.next();
                let punish_db = self.punish_db_smoother.next();
                let total_drive_db = (drive_db + punish_db) as f64;

                let punch_body_balance = self.params.punch_body.smoothed.next() as f64;
                if (total_drive_db - self.cached_drive_db).abs() > 1.0e-6
                    || (punch_body_balance - self.cached_punch_body).abs() > 1.0e-6
                {
                    self.cached_drive_db = total_drive_db;
                    self.cached_punch_body = punch_body_balance;
                    let (t_gain, b_gain) =
                        compute_split_drive_gains(total_drive_db, punch_body_balance);
                    self.cached_transient_gain = t_gain;
                    self.cached_body_gain = b_gain;
                }
                let transient_gain = self.cached_transient_gain;
                let body_gain = self.cached_body_gain;

                let silk_amount = self.silk_smoother.next() as f64;
                let auto_gain_amount = self.auto_gain_smoother.next() as f64;
                let delta_amount = self.delta_smoother.next() as f64;
                let hpf_hz = self.params.high_pass_hz.smoothed.next();
                let lpf_hz = self.params.low_pass_hz.smoothed.next();

                let output_trim_db = self.params.output_trim_db.smoothed.next();
                if (output_trim_db - self.cached_output_trim_db).abs() > 1.0e-5 {
                    self.cached_output_trim_db = output_trim_db;
                    self.cached_output_gain = util::db_to_gain(output_trim_db) as f64;
                }
                let output_gain = self.cached_output_gain;
                let mix = self.params.mix.smoothed.next() as f64;

                // 1. Input Capture & Metering (guarded against upstream NaN/Inf)
                let dry = sanitize_input(*sample);
                self.meter_tracker.push_input_mono(dry);

                // 2. Pre-Tone Shaping
                let shaped = ch0.process_pre_tone(dry, hpf_hz, lpf_hz);

                // 4-6. Transient/Body Split, ADAA Saturation Core, Silk
                let wet_raw = ch0.process_saturation_core(
                    shaped,
                    circuit,
                    total_drive_db,
                    transient_gain,
                    body_gain,
                    silk_amount,
                );

                // 8. Perceptual Auto-Gain
                let ag = self.auto_gain.process_mono(
                    dry,
                    wet_raw,
                    auto_gain_amount,
                    delta_amount > 1.0e-5,
                );
                let wet = wet_raw * ag.applied_gain;

                // 9. Output Stage (Delta vs. Mix + Output Trim)
                let out = compute_output_sample(
                    dry,
                    wet,
                    ag.dry_match_gain,
                    mix,
                    output_gain,
                    delta_amount,
                );

                // 10. Safety Guard & Output Metering
                let safe = sanitize_output(out);
                self.meter_tracker.push_output_mono(safe as f64);
                *sample = safe;
            }
            self.meter_tracker.publish(&self.metering);
        }

        ProcessStatus::Normal
    }
}

impl ClapPlugin for QiviDecaPeetator {
    const CLAP_ID: &'static str = "com.qivi.decapeetator";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Zero-latency analog-style saturator and distortion");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Distortion,
        ClapFeature::Stereo,
        ClapFeature::Mono,
    ];
}

impl Vst3Plugin for QiviDecaPeetator {
    const VST3_CLASS_ID: [u8; 16] = *b"QIVIDecaPEEtator";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Fx, Vst3SubCategory::Distortion];
}

nih_export_clap!(QiviDecaPeetator);
nih_export_vst3!(QiviDecaPeetator);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_plugin_metadata_matches_contract() {
        assert_eq!(QiviDecaPeetator::NAME, "QIVI DecaPEEtator");
        assert_eq!(QiviDecaPeetator::VENDOR, "QIVI");
        assert_eq!(QiviDecaPeetator::CLAP_ID, "com.qivi.decapeetator");
        assert_eq!(QiviDecaPeetator::VST3_CLASS_ID, *b"QIVIDecaPEEtator");
    }

    #[test]
    fn full_chain_stress_test_handles_extreme_settings_and_nan_injection() {
        let sr = 48000.0;
        let mut ch0 = ChannelProcessor::new(sr);
        let mut ch1 = ChannelProcessor::new(sr);
        let mut auto_gain = PerceptualAutoGain::new(sr);
        let mut meter = MeteringTracker::new(sr);
        let bridge = MeteringBridge::new();

        let circuits = [
            CircuitType::Tube,
            CircuitType::Tape,
            CircuitType::Console,
            CircuitType::Transistor,
            CircuitType::HardClip,
        ];

        for (idx, &mid_circuit) in circuits.iter().enumerate() {
            let side_circuit = circuits[(idx + 1) % circuits.len()];
            for sample_i in 0..4096 {
                let raw_l: f32 = if sample_i == 100 {
                    f32::NAN
                } else if sample_i == 200 {
                    f32::INFINITY
                } else if sample_i > 2048 {
                    0.0
                } else {
                    0.8 * ((sample_i as f32) * 0.17).sin()
                };
                let raw_r: f32 = if sample_i == 150 {
                    f32::NEG_INFINITY
                } else if sample_i > 2048 {
                    0.0
                } else {
                    0.6 * ((sample_i as f32) * 0.23).cos()
                };

                let dry_l = sanitize_input(raw_l);
                let dry_r = sanitize_input(raw_r);
                meter.push_input_stereo(dry_l, dry_r);

                let shaped_l = ch0.process_pre_tone(dry_l, 80.0, 12000.0);
                let shaped_r = ch1.process_pre_tone(dry_r, 80.0, 12000.0);
                let (m_in, s_in) = encode_ms(shaped_l, shaped_r);

                // Extreme Drive (36 dB) + Punish (+18 dB) = 54 dB, Silk ON, Punch/Body swept
                let balance = -1.0 + 2.0 * (sample_i as f64 / 4096.0);
                let (m_tg, m_bg) = compute_split_drive_gains(54.0, balance);
                let (s_tg, s_bg) = compute_split_drive_gains(54.0, -balance);
                let m_out = ch0.process_saturation_core(m_in, mid_circuit, 54.0, m_tg, m_bg, 1.0);
                let s_out = ch1.process_saturation_core(s_in, side_circuit, 54.0, s_tg, s_bg, 1.0);
                let (wet_l_raw, wet_r_raw) = decode_ms(m_out, s_out);

                let delta_amt = if idx % 2 == 0 { 0.0 } else { 1.0 };
                let ag = auto_gain.process_stereo(
                    dry_l,
                    dry_r,
                    wet_l_raw,
                    wet_r_raw,
                    1.0,
                    delta_amt > 1.0e-5,
                );
                let out_l = compute_output_sample(
                    dry_l,
                    wet_l_raw * ag.applied_gain,
                    ag.dry_match_gain,
                    0.75,
                    1.0,
                    delta_amt,
                );
                let out_r = compute_output_sample(
                    dry_r,
                    wet_r_raw * ag.applied_gain,
                    ag.dry_match_gain,
                    0.75,
                    1.0,
                    delta_amt,
                );

                let safe_l = sanitize_output(out_l);
                let safe_r = sanitize_output(out_r);
                assert!(safe_l.is_finite(), "Non-finite L output on {mid_circuit:?}");
                assert!(safe_r.is_finite(), "Non-finite R output on {side_circuit:?}");
                meter.push_output_stereo(safe_l as f64, safe_r as f64);
            }
            meter.publish(&bridge);
            let snap = bridge.read_snapshot();
            assert!(snap.input_peak_db.is_finite());
            assert!(snap.output_peak_db.is_finite());
            assert!(snap.crest_reduction_db.is_finite());
        }
    }
}
