---
name: qivi-decapeetator-architect
description: Architecture map, locked plugin metadata (QIVI DecaPEEtator), DSP invariants, UI contract, and strict anti-regression rules for this Rust nih-plug Saturator/Distortion VST3/CLAP plugin. ALWAYS read and obey this skill before creating, editing, or refactoring any file in src/ or Cargo.toml.
---

# QIVI DecaPEEtator - Architecture & Anti-Regression Guardrails

## 1. Locked Plugin Identity & Metadata (NEVER CHANGE)
Keep these exact identifiers consistent across `Cargo.toml`, `srclib.rs`, `srcuimod.rs`, and `xtask` builds so DAW project recall never breaks

- Plugin Display Name (`PluginNAME`) `QIVI DecaPEEtator`
- Rust Crate  Binary Name (`Cargo.toml`) `qivi_decapeetator`
- Vendor (`PluginVENDOR`) `QIVI`
- CLAP ID (`ClapPluginCLAP_ID`) `com.qivi.decapeetator`
- VST3 Class ID (`Vst3PluginVST3_CLASS_ID`) `bQIVIDecaPEEtator` (exact 16-byte ASCII identifier, never alter)
- Release Bundle Command `cargo xtask bundle qivi_decapeetator --release`

## 2. Anti-Memory-Loss File Ownership Map
Never dump all logic into `srclib.rs` and never rewrite an entire file from memory. Respect these strict module boundaries

- `srclib.rs` Main `QiviDecaPEEtator` struct, `#[derive(Params)]` parameter declarations, `initialize()`, `process()` top-level orchestration, `editor()` entry point, and `nih_export_clap!`  `nih_export_vst3!`.
- `srcdspcircuits.rs` The 5 analog saturation models (`Tube`, `Tape`, `Console`, `Transistor`, `HardClip`) and the 1st-Order ADAA engine (`f(x)` + antiderivative `F1(x)` with ill-conditioned fallback).
- `srcdspfilters.rs` Prepost High-Pass & Low-Pass tone filters, plus the Smart De-Harsh (`Silk`) dynamic biquad peaking filter (`2.5 kHz - 5.5 kHz`).
- `srcdsptransient.rs` Dual-envelope follower (`~0.5 ms` fast attack vs. `~25 ms` slow attack, matched release) splitting audio into `Transient` and `Body` streams (`x = x_transient + x_body`).
- `srcdsprouting.rs` Asymmetric MidSide encoder-decoder, Perceptual Auto-Gain tracker, and True Delta (`wet - dry`) phase-aligned subtraction.
- `srcmetering.rs` Lock-free `AtomicF32` bridge sending InputOutput peak-RMS and Crest Factor Reduction (`Crest_in - Crest_out`) from the audio thread to the GUI.
- `srcuimod.rs` Custom `nih_plug_egui` vector `Painter` GUI, knobs, switches, circuit selectors, and meters.

## 3. Immutable DSP Signal Chain Order
When modifying `process()` or any DSP module, preserve this exact signal flow order so gain staging, phase alignment, and metering never break

1. Input Capture & Metering Record pre-FX input peakRMS + Crest Factor, and store the clean `dry` sample for later mixdelta.
2. Pre-Tone Shaping Apply smoothed pre-saturation High-Pass and Low-Pass filters.
3. MS Encoding (Conditional) If `MS Mode` is enabled, encode LR to Mid and Side; otherwise process LR in Stereo.
4. Transient  Body Split Split signal into `x_transient` and `x_body` and apply `Punch  Body` drive scaling (`-1.0` to `+1.0`).
5. ADAA Saturation Core Apply `Drive` (`0..36 dB`) + `Punish` (`+18 dB` boost) through the selected circuit (`Tube`, `Tape`, `Console`, `Transistor`, `HardClip`) using 1st-Order ADAA. Route Mid through the primary circuit and Side through `Side Circuit` when `MS Mode` is active.
6. Smart De-Harsh (`Silk`) When enabled, dynamically attenuate `2.5 kHz - 5.5 kHz` resonances proportional to active `Drive` and `Punish` intensity while preserving `10 kHz+` air.
7. MS Decoding (Conditional) If `MS Mode` was enabled in Step 3, decode MidSide cleanly back to LR.
8. Perceptual Auto-Gain Apply slewed loudness-matched makeupattenuation gain (clamped safely to `[-24 dB, +24 dB]`, gated during silence to avoid noise-floor pumping).
9. Output Stage (`Delta` vs. `Mix`)
   - If `Delta` is ON Output `wet - gain_matched_dry` (100% harmonicsartifacts audition).
   - If `Delta` is OFF Blend `dry` and `wet` via `Mix`, then apply `Output Trim`.
10. Safety Guard & Output Metering Flush denormals, guard against `NaN``Inf`, and push output peakRMS + Crest Factor Reduction to `srcmetering.rs`.

## 4. Non-Negotiable Engineering Invariants
- Strict Real-Time Audio Safety ZERO heap allocations (`Vec`, `Box`, `String`, `format!`), ZERO mutexeslocks, and ZERO blocking IO inside `process()`. Pre-allocate all statebuffers in `initialize()`.
- Zero Zipper Noise Every continuous parameter (`Drive`, `Mix`, `Output`, `PunchBody`, filter cutoffs, auto-gain) MUST use `Smoother`.
- Immutable DAW State IDs NEVER rename, remove, or reuse existing `#[id = ...]` strings in `#[derive(Params)]` once written, or saved DAW presetsprojects will break. Only add new `#[id = ...]` fields.
- Zero Latency Keep `latency_samples = 0` so DryWet blending and True Delta subtraction stay phase-accurate without comb filtering.
- ADAA Numerical Stability Every ADAA waveshaper MUST check `if (x_n - x_prev).abs()  1e-5` and fall back to `f(0.5  (x_n + x_prev))` to prevent division-by-zero blowups.
- Denormal Protection Add tiny anti-denormal offset (`1e-24`) or `flush_denormals` inside all IIR filter and envelope-follower feedback loops.

## 5. GUI Design Contract (`nih_plug_egui`)
Do not replace the custom interface with generic default `egui` widgets when updating UI code:
- Window Proportions: Wide vintage rackmount chassis (`860 x 440` logical px).
- Hardware Chassis Theme: Deep mahogany/walnut wood trim (`#3E2014` to `#26120A` with procedural woodgrain and inner drop shadows) framing a matte charcoal/gunmetal brushed faceplate (`#1E2023` to `#141517`), 4 slotted metallic corner screws, and a recessed `72px` darker footer bar separated by a metallic horizontal seam.
- Branding: Bold tracked-out uppercase vintage title `— DECAPEETATOR —` in the top-right faceplate and crisp off-white `QIVI` logo on the bottom-left footer strip.
- Custom Procedural Vector Controls (`egui::Painter`):
  - Upper Row: Large fluted black bakelite `DRIVE` knob (`0`–`10` arched scale) linked by a white corner leader line to a recessed square backlit `PUNISH` (`ON`) button (`#FF6E4A`/`#D43B1F` glow when active); central rounded glossy-black vintage analog `ATTITUDE` VU meter (warm ivory `#F4EFE4` face, spring-damped pivoting needle, and integrated bottom inner-rim `PUNCH` Crest Factor Reduction segmented bar); top-right `OUTPUT` fluted knob plus realistic brushed-metal `AUTO` (Auto-Gain) and `DELTA` toggle switches.
  - Lower Knob Row: 4 evenly spaced medium fluted bakelite knobs (`LOW CUT`, `PUNCH / BODY` with 12 o'clock detent, `HIGH CUT` paired with an upper-right brushed-metal `SILK` toggle switch, and `MIX`). All knobs support vertical drag, Shift/Ctrl fine control, mouse wheel, double-click reset, and hover/drag value tooltips.
  - Footer `STYLE` Strip: 5 recessed square backlit vintage push-buttons (`TB`/`TP`/`CS`/`TR`/`CL` for Tube, Tape, Console, Transistor, HardClip) connected by horizontal white lines ending in `——— STYLE` plus a brushed-metal `M/S` toggle switch. In Stereo mode (`M/S` OFF), active style glows warm vintage orange-red (`#FF7852`/`#E04A2B`); in Asymmetric M/S mode (`M/S` ON), each button splits horizontally into independently clickable Mid (upper, `#FF4A5A`) and Side (lower, `#00E5FF`) backlit halves.

## 6. Anti-Regression Execution Protocol
Follow these steps on EVERY task
1. Inspect Before Editing Read the target file(s) first to verify existing structs, imports, and function signatures before making changes.
2. Surgical Edits Only Modify only the functionssections needed for the current request. Never delete or stub out working features from earlier phases.
3. Mandatory Verification Run `cargo check` (and `cargo test` if tests exist) after every code change. Fix all compiler errors and warnings before reporting completion.