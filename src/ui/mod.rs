use crate::dsp::circuits::CircuitType;
use crate::metering::{MeterSnapshot, MeteringBridge, METER_FLOOR_DB};
use crate::QiviDecaPeetatorParams;
use nih_plug::prelude::{BoolParam, Editor, EnumParam, Param, ParamSetter};
use nih_plug_egui::egui::{
    self, Align2, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Vec2,
};
use nih_plug_egui::{create_egui_editor, EguiState};
use std::f32::consts::{PI, TAU};
use std::fmt::Write as _;
use std::sync::Arc;

pub const WINDOW_WIDTH: u32 = 860;
pub const WINDOW_HEIGHT: u32 = 440;

// ---------------------------------------------------------------------------
// Vintage Rackmount Hardware Palette (Decapitator-inspired)
// ---------------------------------------------------------------------------
const WOOD_LIGHT: Color32 = Color32::from_rgb(0x46, 0x25, 0x17);
const WOOD_MID: Color32 = Color32::from_rgb(0x36, 0x1B, 0x10);
const WOOD_DARK: Color32 = Color32::from_rgb(0x22, 0x10, 0x09);

const FACE_CENTER: Color32 = Color32::from_rgb(0x22, 0x25, 0x29);
const FACE_MID: Color32 = Color32::from_rgb(0x1B, 0x1D, 0x20);
const FACE_EDGE: Color32 = Color32::from_rgb(0x12, 0x13, 0x15);
const FOOTER_TOP: Color32 = Color32::from_rgb(0x17, 0x19, 0x1B);
const FOOTER_BOTTOM: Color32 = Color32::from_rgb(0x11, 0x13, 0x15);

const SILK_WHITE: Color32 = Color32::from_rgb(0xEA, 0xEC, 0xF0);
const SILK_MUTED: Color32 = Color32::from_rgb(0xA6, 0xAC, 0xB6);
const SILK_DIM: Color32 = Color32::from_rgb(0x70, 0x76, 0x80);

const PUNISH_CORE: Color32 = Color32::from_rgb(0xFF, 0x72, 0x4C);
const PUNISH_EDGE: Color32 = Color32::from_rgb(0xD4, 0x3B, 0x1F);
const STYLE_ORANGE_CORE: Color32 = Color32::from_rgb(0xFF, 0x78, 0x52);
const STYLE_ORANGE_EDGE: Color32 = Color32::from_rgb(0xE0, 0x4A, 0x2B);
const MID_RED_CORE: Color32 = Color32::from_rgb(0xFF, 0x58, 0x66);
const MID_RED_EDGE: Color32 = Color32::from_rgb(0xC8, 0x26, 0x36);
const SIDE_CYAN_CORE: Color32 = Color32::from_rgb(0x22, 0xEB, 0xFF);
const SIDE_CYAN_EDGE: Color32 = Color32::from_rgb(0x00, 0x9E, 0xB8);
const LED_AMBER: Color32 = Color32::from_rgb(0xFF, 0xB8, 0x4D);
const LED_GREEN: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x80);
const LED_RED: Color32 = Color32::from_rgb(0xFF, 0x4A, 0x5A);

const VU_CREAM_CENTER: Color32 = Color32::from_rgb(0xF6, 0xF1, 0xE6);
const VU_CREAM_EDGE: Color32 = Color32::from_rgb(0xD8, 0xCC, 0xB4);
const VU_INK: Color32 = Color32::from_rgb(0x1E, 0x1C, 0x19);
const VU_RED: Color32 = Color32::from_rgb(0xC6, 0x28, 0x24);

/// Static labels for the 0..10 DRIVE scale (avoids 11 `format!` allocations per frame).
const DRIVE_SCALE_LABELS: [&str; 11] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];

/// Static circuit button metadata (avoids 10 `format!` allocations per frame in M/S mode).
struct StyleButtonMeta {
    circuit: CircuitType,
    short: &'static str,
    mid_label: &'static str,
    side_label: &'static str,
    name: &'static str,
}

const STYLE_BUTTONS: [StyleButtonMeta; 5] = [
    StyleButtonMeta {
        circuit: CircuitType::Tube,
        short: "TB",
        mid_label: "M·TB",
        side_label: "S·TB",
        name: "TUBE",
    },
    StyleButtonMeta {
        circuit: CircuitType::Tape,
        short: "TP",
        mid_label: "M·TP",
        side_label: "S·TP",
        name: "TAPE",
    },
    StyleButtonMeta {
        circuit: CircuitType::Console,
        short: "CS",
        mid_label: "M·CS",
        side_label: "S·CS",
        name: "CONS",
    },
    StyleButtonMeta {
        circuit: CircuitType::Transistor,
        short: "TR",
        mid_label: "M·TR",
        side_label: "S·TR",
        name: "TRAN",
    },
    StyleButtonMeta {
        circuit: CircuitType::HardClip,
        short: "CL",
        mid_label: "M·CL",
        side_label: "S·CL",
        name: "CLIP",
    },
];

/// Precomputed unit-circle vertices for a flat-top/point-top hex mounting nut.
const HEX_UNIT: [(f32, f32); 6] = [
    (0.866_025_4, 0.5),
    (0.0, 1.0),
    (-0.866_025_4, 0.5),
    (-0.866_025_4, -0.5),
    (0.0, -1.0),
    (0.866_025_4, -0.5),
];

/// Cached static vector geometry rebuilt only when the window rect changes (zero per-frame allocs).
struct CachedGeometry {
    cached_rect: Rect,
    wood_grain_strokes: Vec<(Vec<Pos2>, Color32)>,
    vu_dark_arc: Vec<Pos2>,
    vu_red_arc: Vec<Pos2>,
}

impl Default for CachedGeometry {
    fn default() -> Self {
        Self {
            cached_rect: Rect::NOTHING,
            wood_grain_strokes: Vec::new(),
            vu_dark_arc: Vec::new(),
            vu_red_arc: Vec::new(),
        }
    }
}

impl CachedGeometry {
    fn ensure_up_to_date(&mut self, full_rect: Rect, panel_rect: Rect, vu_rect: Rect) {
        if self.cached_rect == full_rect {
            return;
        }
        self.cached_rect = full_rect;
        self.wood_grain_strokes.clear();

        // Cache procedural woodgrain polylines for left & right mahogany cheeks
        let left_cheek =
            Rect::from_min_max(full_rect.min, Pos2::new(panel_rect.min.x, full_rect.max.y));
        let right_cheek =
            Rect::from_min_max(Pos2::new(panel_rect.max.x, full_rect.min.y), full_rect.max);

        for (side_idx, cheek) in [left_cheek, right_cheek].iter().enumerate() {
            let seed_shift = (side_idx as f32) * 3.7;
            for g in 0..9 {
                let t = (g as f32 + 0.5) / 9.0;
                let base_x = cheek.min.x + t * cheek.width();
                let mut pts = Vec::with_capacity(18);
                for s in 0..=17 {
                    let fy = s as f32 / 17.0;
                    let y = cheek.min.y + fy * cheek.height();
                    let wave = ((fy * 5.2 + seed_shift + g as f32 * 0.9).sin() * 1.4
                        + (fy * 11.0 + g as f32).cos() * 0.5)
                        .clamp(-2.5, 2.5);
                    let x = (base_x + wave).clamp(cheek.min.x + 1.0, cheek.max.x - 1.0);
                    pts.push(Pos2::new(x, y));
                }
                let col = if g % 2 == 0 {
                    Color32::from_rgba_unmultiplied(16, 6, 3, 72)
                } else {
                    Color32::from_rgba_unmultiplied(112, 62, 38, 36)
                };
                self.wood_grain_strokes.push((pts, col));
            }
        }

        // Cache static VU scale arc polylines
        let face_rect = vu_face_rect(vu_rect);
        let pivot = vu_pivot(face_rect);
        let arc_r = VU_ARC_RADIUS;
        let zero_norm = vu_db_to_norm(0.0);

        self.vu_dark_arc = build_arc_points(pivot, arc_r, vu_angle(0.0), vu_angle(zero_norm), 28);
        self.vu_red_arc =
            build_arc_points(pivot, arc_r + 1.2, vu_angle(zero_norm), vu_angle(1.0), 14);
    }
}

/// GUI-only animation state, cached static geometry, and reusable scratch buffers
/// so 60 FPS repainting stays buttery smooth with minimal heap traffic.
struct UiAnimState {
    vu_pos: f32,
    vu_vel: f32,
    cfr_display: f32,
    cache: CachedGeometry,
    cfr_text_buf: String,
    tooltip_buf: String,
    tooltip_anchor: Option<Pos2>,
}

impl Default for UiAnimState {
    fn default() -> Self {
        Self {
            vu_pos: 0.0,
            vu_vel: 0.0,
            cfr_display: 0.0,
            cache: CachedGeometry::default(),
            cfr_text_buf: String::with_capacity(16),
            tooltip_buf: String::with_capacity(48),
            tooltip_anchor: None,
        }
    }
}

impl UiAnimState {
    fn step(&mut self, snapshot: MeterSnapshot, dt: f32) {
        let clamped_dt = dt.clamp(1.0 / 240.0, 0.05);

        // Drive VU needle from output RMS + peak punch, calibrated around -14 dBFS = 0 VU
        let meter_db = if snapshot.output_rms_db <= METER_FLOOR_DB + 0.5
            && snapshot.output_peak_db <= METER_FLOOR_DB + 0.5
        {
            -36.0
        } else {
            0.72 * snapshot.output_rms_db + 0.28 * snapshot.output_peak_db
        };

        let vu_db = (meter_db + 14.0).clamp(-20.0, 3.0);
        let target = vu_db_to_norm(vu_db);

        // Frame-rate-independent sub-stepped moving-coil spring-damper physics
        let substeps = 2;
        let sub_dt = clamped_dt / (substeps as f32);
        let stiffness = 175.0_f32;
        let damping = 22.5_f32;
        for _ in 0..substeps {
            let accel = stiffness * (target - self.vu_pos) - damping * self.vu_vel;
            self.vu_vel += accel * sub_dt;
            self.vu_pos = (self.vu_pos + self.vu_vel * sub_dt).clamp(0.0, 1.02);
            if self.vu_pos <= 0.0 && self.vu_vel < 0.0 {
                self.vu_vel = 0.0;
            }
        }

        // Frame-rate-independent exponential smoothing for the Punch (CFR) LED strip
        let target_cfr = snapshot.crest_reduction_db.clamp(0.0, 12.0);
        let alpha = 1.0 - (-12.0 * clamped_dt).exp();
        self.cfr_display += (target_cfr - self.cfr_display) * alpha;
    }

    fn set_tooltip(&mut self, anchor: Pos2, label: &str, value_display: &impl std::fmt::Display, suffix: &str) {
        self.tooltip_buf.clear();
        let _ = write!(&mut self.tooltip_buf, "{label}: {value_display}{suffix}");
        self.tooltip_anchor = Some(anchor);
    }
}

#[inline(always)]
fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

#[inline(always)]
fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t) as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t) as u8,
    )
}

// VU meter geometric constants shared between cache and painter
const VU_ARC_RADIUS: f32 = 122.0;
const VU_ANGLE_MIN: f32 = -PI * 0.5 - 0.68;
const VU_ANGLE_MAX: f32 = -PI * 0.5 + 0.68;

#[inline(always)]
fn vu_face_rect(vu_rect: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(vu_rect.min.x + 10.0, vu_rect.min.y + 10.0),
        Pos2::new(vu_rect.max.x - 10.0, vu_rect.max.y - 30.0),
    )
}

#[inline(always)]
fn vu_pivot(face_rect: Rect) -> Pos2 {
    Pos2::new(face_rect.center().x, face_rect.max.y + 48.0)
}

#[inline(always)]
fn vu_angle(norm: f32) -> f32 {
    VU_ANGLE_MIN + norm * (VU_ANGLE_MAX - VU_ANGLE_MIN)
}

fn build_arc_points(
    center: Pos2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    segments: usize,
) -> Vec<Pos2> {
    let segs = segments.max(4);
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let a = start_angle + t * (end_angle - start_angle);
        pts.push(Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius));
    }
    pts
}

/// Maps VU scale dB `[-20 .. +3]` to classic non-linear VU needle norm `[0.0 .. 1.0]`.
fn vu_db_to_norm(vu_db: f32) -> f32 {
    const POINTS: [(f32, f32); 11] = [
        (-20.0, 0.00),
        (-10.0, 0.16),
        (-7.0, 0.28),
        (-5.0, 0.40),
        (-3.0, 0.53),
        (-2.0, 0.61),
        (-1.0, 0.69),
        (0.0, 0.77),
        (1.0, 0.85),
        (2.0, 0.93),
        (3.0, 1.00),
    ];

    if vu_db <= POINTS[0].0 {
        return 0.0;
    }
    for win in POINTS.windows(2) {
        let (db0, n0) = win[0];
        let (db1, n1) = win[1];
        if vu_db <= db1 {
            let t = (vu_db - db0) / (db1 - db0);
            return n0 + t * (n1 - n0);
        }
    }
    1.0
}

pub fn default_state() -> Arc<EguiState> {
    EguiState::from_size(WINDOW_WIDTH, WINDOW_HEIGHT)
}

pub fn create(
    params: Arc<QiviDecaPeetatorParams>,
    metering: Arc<MeteringBridge>,
    editor_state: Arc<EguiState>,
) -> Option<Box<dyn Editor>> {
    create_egui_editor(
        editor_state,
        UiAnimState::default(),
        |egui_ctx, _| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = WOOD_DARK;
            visuals.window_fill = WOOD_DARK;
            egui_ctx.set_visuals(visuals);
        },
        move |egui_ctx, setter, anim_state| {
            egui_ctx.request_repaint();

            let dt = egui_ctx.input(|i| i.stable_dt);
            let snapshot = metering.read_snapshot();
            anim_state.step(snapshot, dt);
            anim_state.tooltip_anchor = None;

            let ms_active = params.ms_mode.value();
            let punish_active = params.punish.value();

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(egui_ctx, |ui| {
                    let full_rect = ui.max_rect();

                    let wood_x = 20.0;
                    let wood_y = 12.0;
                    let panel_rect = Rect::from_min_max(
                        Pos2::new(full_rect.min.x + wood_x, full_rect.min.y + wood_y),
                        Pos2::new(full_rect.max.x - wood_x, full_rect.max.y - wood_y),
                    );
                    let footer_h = 72.0;
                    let footer_rect = Rect::from_min_max(
                        Pos2::new(panel_rect.min.x, panel_rect.max.y - footer_h),
                        panel_rect.max,
                    );
                    let main_rect = Rect::from_min_max(
                        panel_rect.min,
                        Pos2::new(panel_rect.max.x, footer_rect.min.y),
                    );
                    let vu_w = 276.0;
                    let vu_h = 158.0;
                    let vu_rect = Rect::from_min_size(
                        Pos2::new(main_rect.center().x - vu_w * 0.5, main_rect.min.y + 20.0),
                        Vec2::new(vu_w, vu_h),
                    );

                    // Rebuild cached chassis & VU arc geometry only if window size changed
                    anim_state.cache.ensure_up_to_date(full_rect, panel_rect, vu_rect);

                    // 1. Chassis: Wood Frame, Brushed Gunmetal Faceplate, Recessed Footer & 4 Corner Screws
                    draw_wood_frame(ui.painter(), full_rect, panel_rect, &anim_state.cache);
                    draw_metal_faceplate(ui.painter(), main_rect, footer_rect);
                    draw_corner_screws(ui.painter(), panel_rect);

                    // 2. Upper Row: DRIVE + PUNISH | Analog VU + Punch Strip | Title + OUTPUT + AUTO/DELTA
                    draw_upper_row(
                        ui,
                        main_rect,
                        vu_rect,
                        &params,
                        setter,
                        anim_state,
                        punish_active,
                    );

                    // 3. Middle-Lower Row: 4 Medium Fluted Knobs (LOW CUT, PUNCH/BODY, HIGH CUT + SILK, MIX)
                    draw_lower_knob_row(ui, main_rect, &params, setter, anim_state);

                    // 4. Bottom Recessed Footer: QIVI Logo + 5 Illuminated STYLE Buttons + M/S Toggle
                    draw_footer_strip(ui, footer_rect, &params, setter, ms_active);

                    // 5. Render active hover/drag value tooltip cleanly on top
                    if let Some(anchor) = anim_state.tooltip_anchor {
                        draw_value_tooltip(
                            ui.painter(),
                            anchor,
                            &anim_state.tooltip_buf,
                            panel_rect,
                        );
                    }
                });
        },
    )
}

// ---------------------------------------------------------------------------
// 1. Vintage Chassis: Wood Trim, Brushed Gunmetal Faceplate & Corner Screws
// ---------------------------------------------------------------------------

fn draw_wood_frame(
    painter: &egui::Painter,
    full_rect: Rect,
    panel_rect: Rect,
    cache: &CachedGeometry,
) {
    let mut mesh = Mesh::default();
    let mid_y = full_rect.center().y;
    mesh.colored_vertex(full_rect.min, WOOD_LIGHT);
    mesh.colored_vertex(Pos2::new(full_rect.max.x, full_rect.min.y), WOOD_MID);
    mesh.colored_vertex(Pos2::new(full_rect.max.x, mid_y), WOOD_LIGHT);
    mesh.colored_vertex(Pos2::new(full_rect.min.x, mid_y), WOOD_MID);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);

    mesh.colored_vertex(Pos2::new(full_rect.min.x, mid_y), WOOD_MID);
    mesh.colored_vertex(Pos2::new(full_rect.max.x, mid_y), WOOD_LIGHT);
    mesh.colored_vertex(full_rect.max, WOOD_DARK);
    mesh.colored_vertex(Pos2::new(full_rect.min.x, full_rect.max.y), WOOD_DARK);
    mesh.add_triangle(4, 5, 6);
    mesh.add_triangle(4, 6, 7);
    painter.add(Shape::mesh(mesh));

    // Cached procedural mahogany woodgrain polylines
    for (pts, col) in &cache.wood_grain_strokes {
        painter.add(Shape::line(pts.clone(), stroke(1.1, *col)));
    }

    // Horizontal grain lines along top & bottom wood rails
    let rail_h = panel_rect.min.y - full_rect.min.y;
    for (rail_idx, rail_y_start) in [full_rect.min.y, panel_rect.max.y].iter().enumerate() {
        for g in 0..5 {
            let y = rail_y_start + (g as f32 + 0.5) * (rail_h / 5.0);
            let col = if (g + rail_idx) % 2 == 0 {
                Color32::from_rgba_unmultiplied(14, 5, 2, 70)
            } else {
                Color32::from_rgba_unmultiplied(108, 60, 36, 32)
            };
            painter.line_segment(
                [Pos2::new(full_rect.min.x + 4.0, y), Pos2::new(full_rect.max.x - 4.0, y)],
                stroke(1.0, col),
            );
        }
    }

    // Outer/inner wood bevel lines
    let bevel_hi = Color32::from_rgba_unmultiplied(140, 86, 56, 75);
    let bevel_lo = Color32::from_rgba_unmultiplied(10, 4, 2, 165);
    painter.rect_stroke(
        full_rect.shrink(0.5),
        CornerRadius::same(0),
        stroke(1.2, bevel_lo),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            Pos2::new(full_rect.min.x + 1.5, full_rect.min.y + 1.5),
            Pos2::new(full_rect.max.x - 1.5, full_rect.min.y + 1.5),
        ],
        stroke(1.0, bevel_hi),
    );
    painter.rect_stroke(
        panel_rect.expand(1.5),
        CornerRadius::same(2),
        stroke(1.8, Color32::from_rgba_unmultiplied(12, 5, 2, 190)),
        StrokeKind::Outside,
    );
    painter.line_segment(
        [
            Pos2::new(panel_rect.min.x, panel_rect.max.y + 1.5),
            Pos2::new(panel_rect.max.x, panel_rect.max.y + 1.5),
        ],
        stroke(1.0, bevel_hi),
    );
}

fn draw_metal_faceplate(painter: &egui::Painter, main_rect: Rect, footer_rect: Rect) {
    let center = Pos2::new(main_rect.center().x, main_rect.min.y + main_rect.height() * 0.42);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, FACE_CENTER);
    let ring = [
        (main_rect.min, FACE_EDGE),
        (Pos2::new(center.x, main_rect.min.y), FACE_MID),
        (Pos2::new(main_rect.max.x, main_rect.min.y), FACE_EDGE),
        (Pos2::new(main_rect.max.x, center.y), FACE_MID),
        (main_rect.max, FACE_EDGE),
        (Pos2::new(center.x, main_rect.max.y), FACE_MID),
        (Pos2::new(main_rect.min.x, main_rect.max.y), FACE_EDGE),
        (Pos2::new(main_rect.min.x, center.y), FACE_MID),
    ];
    for (p, c) in ring {
        mesh.colored_vertex(p, c);
    }
    for i in 0..8_u32 {
        let next = if i == 7 { 1 } else { i + 2 };
        mesh.add_triangle(0, i + 1, next);
    }
    painter.add(Shape::mesh(mesh));

    // Recessed darker footer panel gradient
    let mut fmesh = Mesh::default();
    fmesh.colored_vertex(footer_rect.min, FOOTER_TOP);
    fmesh.colored_vertex(Pos2::new(footer_rect.max.x, footer_rect.min.y), FOOTER_TOP);
    fmesh.colored_vertex(footer_rect.max, FOOTER_BOTTOM);
    fmesh.colored_vertex(Pos2::new(footer_rect.min.x, footer_rect.max.y), FOOTER_BOTTOM);
    fmesh.add_triangle(0, 1, 2);
    fmesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(fmesh));

    // Subtle horizontal brushed-metal micro-texture across full metal faceplate
    let full_metal = main_rect.union(footer_rect);
    let mut y = full_metal.min.y + 2.0;
    let mut toggle = false;
    while y < full_metal.max.y {
        let col = if toggle {
            Color32::from_rgba_unmultiplied(255, 255, 255, 4)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 7)
        };
        painter.line_segment(
            [Pos2::new(full_metal.min.x, y), Pos2::new(full_metal.max.x, y)],
            stroke(1.0, col),
        );
        toggle = !toggle;
        y += 3.0;
    }

    // Soft cast shadow from wood frame inward onto the metal faceplate
    for step in 0..6 {
        let inset = step as f32 * 1.6;
        let alpha = (75 - step * 12).max(0) as u8;
        let sh = Color32::from_rgba_unmultiplied(0, 0, 0, alpha);
        painter.line_segment(
            [
                Pos2::new(full_metal.min.x + inset, full_metal.min.y),
                Pos2::new(full_metal.min.x + inset, full_metal.max.y),
            ],
            stroke(1.8, sh),
        );
        painter.line_segment(
            [
                Pos2::new(full_metal.max.x - inset, full_metal.min.y),
                Pos2::new(full_metal.max.x - inset, full_metal.max.y),
            ],
            stroke(1.8, sh),
        );
        painter.line_segment(
            [
                Pos2::new(full_metal.min.x, full_metal.min.y + inset),
                Pos2::new(full_metal.max.x, full_metal.min.y + inset),
            ],
            stroke(1.8, sh),
        );
    }

    // Sharp recessed horizontal metallic groove / seam separating upper faceplate & footer
    let seam_y = footer_rect.min.y;
    painter.line_segment(
        [Pos2::new(full_metal.min.x, seam_y - 1.5), Pos2::new(full_metal.max.x, seam_y - 1.5)],
        stroke(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
    );
    painter.line_segment(
        [Pos2::new(full_metal.min.x, seam_y), Pos2::new(full_metal.max.x, seam_y)],
        stroke(2.2, Color32::from_rgb(7, 8, 10)),
    );
    painter.line_segment(
        [Pos2::new(full_metal.min.x, seam_y + 1.8), Pos2::new(full_metal.max.x, seam_y + 1.8)],
        stroke(1.0, Color32::from_rgba_unmultiplied(190, 200, 215, 24)),
    );
}

fn draw_corner_screws(painter: &egui::Painter, panel_rect: Rect) {
    let inset_x = 15.0;
    let inset_y = 14.0;
    let screws = [
        (Pos2::new(panel_rect.min.x + inset_x, panel_rect.min.y + inset_y), 0.42_f32),
        (Pos2::new(panel_rect.max.x - inset_x, panel_rect.min.y + inset_y), -0.68_f32),
        (Pos2::new(panel_rect.min.x + inset_x, panel_rect.max.y - inset_y), 1.15_f32),
        (Pos2::new(panel_rect.max.x - inset_x, panel_rect.max.y - inset_y), -0.25_f32),
    ];

    for (center, angle) in screws {
        let r = 6.8_f32;
        painter.circle_filled(
            Pos2::new(center.x + 0.8, center.y + 1.2),
            r + 1.2,
            Color32::from_rgba_unmultiplied(0, 0, 0, 165),
        );
        painter.circle_filled(center, r, Color32::from_rgb(86, 90, 98));
        painter.circle_filled(
            Pos2::new(center.x - 1.0, center.y - 1.0),
            r * 0.72,
            Color32::from_rgb(122, 128, 138),
        );
        painter.circle_stroke(center, r, stroke(1.0, Color32::from_rgb(42, 45, 50)));

        let dx = angle.cos() * (r * 0.76);
        let dy = angle.sin() * (r * 0.76);
        let p0 = Pos2::new(center.x - dx, center.y - dy);
        let p1 = Pos2::new(center.x + dx, center.y + dy);
        painter.line_segment([p0, p1], stroke(2.1, Color32::from_rgb(20, 22, 25)));
        painter.line_segment(
            [Pos2::new(p0.x, p0.y + 1.0), Pos2::new(p1.x, p1.y + 1.0)],
            stroke(0.7, Color32::from_rgba_unmultiplied(215, 222, 232, 85)),
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Upper Row: DRIVE + PUNISH | Analog VU + Punch | Title + OUTPUT + AUTO/DELTA
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_upper_row(
    ui: &mut egui::Ui,
    main_rect: Rect,
    vu_rect: Rect,
    params: &QiviDecaPeetatorParams,
    setter: &ParamSetter,
    anim_state: &mut UiAnimState,
    punish_active: bool,
) {
    // --- Top-Left: Large DRIVE Knob + Recessed PUNISH Button ---
    let drive_center = Pos2::new(main_rect.min.x + 108.0, main_rect.min.y + 118.0);
    let drive_radius = 44.0_f32;
    let punish_center = Pos2::new(main_rect.min.x + 224.0, main_rect.min.y + 58.0);

    // Classic crisp white silkscreen corner leader line connecting PUNISH to DRIVE
    // Routed cleanly outside the 0..10 scale numerals (zero text overlap)
    {
        let p = ui.painter();
        let line_col = Color32::from_rgba_unmultiplied(228, 232, 238, 175);
        let corner = Pos2::new(punish_center.x - 36.0, punish_center.y);
        p.line_segment([Pos2::new(punish_center.x - 22.0, punish_center.y), corner], stroke(1.1, line_col));
        p.line_segment(
            [corner, Pos2::new(drive_center.x + 68.0, drive_center.y - 46.0)],
            stroke(1.1, line_col),
        );
    }

    draw_drive_knob_with_scale(
        ui,
        drive_center,
        drive_radius,
        main_rect.min.y,
        &params.drive_db,
        setter,
        punish_active,
        anim_state,
    );

    draw_punish_button(ui, punish_center, &params.punish, setter);

    // --- Top-Center: Vintage Analog VU Meter + Integrated PUNCH (CFR) Bar ---
    draw_vintage_vu_meter(ui.painter(), vu_rect, anim_state);

    // --- Top-Right: Vintage Title + OUTPUT Knob + AUTO / DELTA Toggle Switches ---
    let right_x0 = vu_rect.max.x + 16.0;
    let right_x1 = main_rect.max.x - 24.0;
    let right_cx = 0.5 * (right_x0 + right_x1);

    // Bold tracked-out uppercase vintage title: "— DECAPEETATOR —" with measured flanking lines
    let title_y = main_rect.min.y + 38.0;
    {
        let p = ui.painter();
        let galley = p.layout_no_wrap(
            "D E C A P E E T A T O R".to_owned(),
            FontId::proportional(13.0),
            SILK_WHITE,
        );
        let half_w = galley.size().x * 0.5;
        let text_pos = Pos2::new(right_cx - half_w, title_y - galley.size().y * 0.5);
        p.galley(text_pos, galley, SILK_WHITE);

        let gap = 7.0;
        if right_cx - half_w - gap > right_x0 + 4.0 {
            p.line_segment(
                [Pos2::new(right_x0 + 2.0, title_y), Pos2::new(right_cx - half_w - gap, title_y)],
                stroke(1.2, SILK_MUTED),
            );
            p.line_segment(
                [Pos2::new(right_cx + half_w + gap, title_y), Pos2::new(right_x1 - 2.0, title_y)],
                stroke(1.2, SILK_MUTED),
            );
        }
    }

    // Medium fluted OUTPUT knob
    let out_center = Pos2::new(right_x0 + 54.0, main_rect.min.y + 126.0);
    draw_vintage_fluted_knob(
        ui,
        out_center,
        30.0,
        &params.output_trim_db,
        setter,
        "OUTPUT",
        "-24",
        "+24",
        true,
        anim_state,
    );

    // Brushed-metal toggle switches for AUTO (Auto-Gain) and DELTA
    let auto_center = Pos2::new(right_x0 + 144.0, main_rect.min.y + 124.0);
    let delta_center = Pos2::new(right_x0 + 196.0, main_rect.min.y + 124.0);
    draw_metal_toggle_switch(ui, auto_center, &params.auto_gain, setter, "AUTO", LED_GREEN);
    draw_metal_toggle_switch(ui, delta_center, &params.delta, setter, "DELTA", LED_RED);
}

// ---------------------------------------------------------------------------
// 3. Middle-Lower Row: 4 Medium Fluted Knobs + SILK Metal Toggle
// ---------------------------------------------------------------------------

fn draw_lower_knob_row(
    ui: &mut egui::Ui,
    main_rect: Rect,
    params: &QiviDecaPeetatorParams,
    setter: &ParamSetter,
    anim_state: &mut UiAnimState,
) {
    let div_y = main_rect.min.y + 200.0;
    ui.painter().line_segment(
        [
            Pos2::new(main_rect.min.x + 28.0, div_y),
            Pos2::new(main_rect.max.x - 28.0, div_y),
        ],
        stroke(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
    );

    let knob_y = main_rect.min.y + 276.0;
    let left_margin = main_rect.min.x + 108.0;
    let right_margin = main_rect.max.x - 108.0;
    let spacing = (right_margin - left_margin) / 3.0;

    let x_low_cut = left_margin;
    let x_punch_body = left_margin + spacing;
    let x_high_cut = left_margin + 2.0 * spacing;
    let x_mix = right_margin;

    // 1. LOW CUT (HPF)
    draw_vintage_fluted_knob(
        ui,
        Pos2::new(x_low_cut, knob_y),
        30.0,
        &params.high_pass_hz,
        setter,
        "LOW CUT",
        "20",
        "500",
        false,
        anim_state,
    );

    // 2. PUNCH / BODY (Transient / Body Balance with 12 o'clock center detent dot)
    draw_vintage_fluted_knob(
        ui,
        Pos2::new(x_punch_body, knob_y),
        30.0,
        &params.punch_body,
        setter,
        "PUNCH / BODY",
        "PUNCH",
        "BODY",
        true,
        anim_state,
    );

    // 3. HIGH CUT (LPF) + SILK metal toggle centered in gap to its upper-right
    let high_cut_center = Pos2::new(x_high_cut, knob_y);
    let silk_center = Pos2::new(x_high_cut + 88.0, knob_y - 24.0);
    // Clean non-overlapping silkscreen leader line connecting SILK toggle to HIGH CUT
    ui.painter().line_segment(
        [
            Pos2::new(high_cut_center.x + 41.0, high_cut_center.y - 24.0),
            Pos2::new(silk_center.x - 18.0, silk_center.y),
        ],
        stroke(1.0, Color32::from_rgba_unmultiplied(210, 216, 224, 140)),
    );

    draw_vintage_fluted_knob(
        ui,
        high_cut_center,
        30.0,
        &params.low_pass_hz,
        setter,
        "HIGH CUT",
        "1K",
        "20K",
        false,
        anim_state,
    );
    draw_metal_toggle_switch(ui, silk_center, &params.silk, setter, "SILK", LED_AMBER);

    // 4. MIX (DRY - WET)
    draw_vintage_fluted_knob(
        ui,
        Pos2::new(x_mix, knob_y),
        30.0,
        &params.mix,
        setter,
        "MIX",
        "DRY",
        "WET",
        false,
        anim_state,
    );
}

// ---------------------------------------------------------------------------
// 4. Bottom Footer Strip: QIVI Logo + 5 Illuminated STYLE Buttons + M/S Toggle
// ---------------------------------------------------------------------------

fn draw_footer_strip(
    ui: &mut egui::Ui,
    footer_rect: Rect,
    params: &QiviDecaPeetatorParams,
    setter: &ParamSetter,
    ms_active: bool,
) {
    let cy = footer_rect.center().y - 3.0;

    // Left: Bold clean QIVI brand logo
    {
        let p = ui.painter();
        let logo_x = footer_rect.min.x + 44.0;
        p.text(
            Pos2::new(logo_x, footer_rect.center().y - 5.0),
            Align2::LEFT_CENTER,
            "QIVI",
            FontId::proportional(24.0),
            SILK_WHITE,
        );
        p.text(
            Pos2::new(logo_x + 1.0, footer_rect.center().y + 13.0),
            Align2::LEFT_CENTER,
            "ANALOG AUDIO",
            FontId::proportional(8.2),
            SILK_DIM,
        );
    }

    // Center-Right: 5 Recessed Square Backlit STYLE Push-Buttons connected by horizontal white lines
    let btn_w = 42.0_f32;
    let btn_h = 36.0_f32;
    let btn_gap = 26.0_f32;
    let start_x = footer_rect.min.x + 228.0;
    let line_y = cy;

    {
        let p = ui.painter();
        let line_col = Color32::from_rgba_unmultiplied(226, 230, 236, 175);
        for i in 0..4 {
            let x0 = start_x + (i as f32) * (btn_w + btn_gap) + btn_w + 3.0;
            let x1 = start_x + ((i + 1) as f32) * (btn_w + btn_gap) - 3.0;
            p.line_segment([Pos2::new(x0, line_y), Pos2::new(x1, line_y)], stroke(1.1, line_col));
        }
        let last_right = start_x + 4.0 * (btn_w + btn_gap) + btn_w + 3.0;
        let style_line_end = last_right + 32.0;
        p.line_segment(
            [Pos2::new(last_right, line_y), Pos2::new(style_line_end, line_y)],
            stroke(1.1, line_col),
        );
        p.text(
            Pos2::new(style_line_end + 8.0, line_y),
            Align2::LEFT_CENTER,
            "STYLE",
            FontId::proportional(12.5),
            SILK_WHITE,
        );

        // Compact MID/SIDE color key when M/S Mode is active
        if ms_active {
            let key_x = start_x - 38.0;
            p.circle_filled(Pos2::new(key_x, cy - 8.0), 2.8, MID_RED_CORE);
            p.text(
                Pos2::new(key_x + 6.0, cy - 8.0),
                Align2::LEFT_CENTER,
                "MID",
                FontId::proportional(8.0),
                MID_RED_CORE,
            );
            p.circle_filled(Pos2::new(key_x, cy + 8.0), 2.8, SIDE_CYAN_CORE);
            p.text(
                Pos2::new(key_x + 6.0, cy + 8.0),
                Align2::LEFT_CENTER,
                "SIDE",
                FontId::proportional(8.0),
                SIDE_CYAN_CORE,
            );
        }
    }

    for (idx, meta) in STYLE_BUTTONS.iter().enumerate() {
        let bx = start_x + (idx as f32) * (btn_w + btn_gap);
        let btn_rect = Rect::from_min_size(Pos2::new(bx, cy - btn_h * 0.5), Vec2::new(btn_w, btn_h));
        draw_style_button(
            ui,
            btn_rect,
            meta,
            &params.circuit,
            &params.side_circuit,
            setter,
            ms_active,
        );
    }

    // Vintage metal M/S toggle switch balanced symmetrically to the right of STYLE
    let ms_center = Pos2::new(footer_rect.max.x - 68.0, footer_rect.center().y + 3.0);
    draw_metal_toggle_switch(ui, ms_center, &params.ms_mode, setter, "M/S", SIDE_CYAN_CORE);
}

// ---------------------------------------------------------------------------
// Custom Procedural Hardware Widgets
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_drive_knob_with_scale<P: Param>(
    ui: &mut egui::Ui,
    center: Pos2,
    radius: f32,
    main_top_y: f32,
    param: &P,
    setter: &ParamSetter,
    punish_active: bool,
    anim_state: &mut UiAnimState,
) {
    let hit_rect = Rect::from_center_size(center, Vec2::splat((radius + 14.0) * 2.0));
    let response = handle_knob_interaction(ui, hit_rect, param, setter);

    let norm = param.modulated_normalized_value().clamp(0.0, 1.0);
    let painter = ui.painter();

    let start_angle = 0.75 * PI;
    let sweep = 1.5 * PI;

    for step in 0..=20 {
        let t = step as f32 / 20.0;
        let angle = start_angle + t * sweep;
        let is_major = step % 2 == 0;
        let (sin_a, cos_a) = angle.sin_cos();
        let r0 = radius + 6.0;
        let r1 = radius + if is_major { 11.5 } else { 8.5 };
        let p0 = Pos2::new(center.x + cos_a * r0, center.y + sin_a * r0);
        let p1 = Pos2::new(center.x + cos_a * r1, center.y + sin_a * r1);
        let tick_col = if punish_active && t >= 0.7 {
            PUNISH_CORE
        } else if is_major {
            SILK_WHITE
        } else {
            SILK_DIM
        };
        painter.line_segment([p0, p1], stroke(if is_major { 1.3 } else { 0.9 }, tick_col));

        if is_major {
            let num = step / 2;
            let nr = radius + 21.0;
            let np = Pos2::new(center.x + cos_a * nr, center.y + sin_a * nr);
            painter.text(
                np,
                Align2::CENTER_CENTER,
                DRIVE_SCALE_LABELS[num],
                FontId::proportional(10.0),
                if punish_active && num >= 8 {
                    PUNISH_CORE
                } else {
                    SILK_WHITE
                },
            );
        }
    }

    let value_angle = start_angle + norm * sweep;
    draw_bakelite_fluted_cap(
        painter,
        center,
        radius,
        value_angle,
        10,
        response.hovered() || response.dragged(),
        true,
    );

    painter.text(
        Pos2::new(center.x, center.y + radius + 27.0),
        Align2::CENTER_CENTER,
        "DRIVE",
        FontId::proportional(13.0),
        SILK_WHITE,
    );

    if response.hovered() || response.dragged() {
        let suffix = if punish_active { " (+18 dB)" } else { "" };
        // Place cleanly above the "5" numeral so scale digits are never obscured
        anim_state.set_tooltip(Pos2::new(center.x, main_top_y + 18.0), "DRIVE", param, suffix);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_vintage_fluted_knob<P: Param>(
    ui: &mut egui::Ui,
    center: Pos2,
    radius: f32,
    param: &P,
    setter: &ParamSetter,
    label: &str,
    min_label: &str,
    max_label: &str,
    center_detent: bool,
    anim_state: &mut UiAnimState,
) {
    let hit_rect = Rect::from_center_size(center, Vec2::splat((radius + 10.0) * 2.0));
    let response = handle_knob_interaction(ui, hit_rect, param, setter);

    let norm = param.modulated_normalized_value().clamp(0.0, 1.0);
    let painter = ui.painter();

    let start_angle = 0.75 * PI;
    let sweep = 1.5 * PI;

    let dot_count = 10;
    for i in 0..=dot_count {
        let t = i as f32 / dot_count as f32;
        let angle = start_angle + t * sweep;
        let (sin_a, cos_a) = angle.sin_cos();
        let r = radius + 8.5;
        let pos = Pos2::new(center.x + cos_a * r, center.y + sin_a * r);
        let is_center = center_detent && i == dot_count / 2;
        let dot_r = if is_center {
            2.3
        } else if i == 0 || i == dot_count {
            1.7
        } else {
            1.25
        };
        let col = if is_center { SILK_WHITE } else { SILK_MUTED };
        painter.circle_filled(pos, dot_r, col);
    }

    let value_angle = start_angle + norm * sweep;
    draw_bakelite_fluted_cap(
        painter,
        center,
        radius,
        value_angle,
        8,
        response.hovered() || response.dragged(),
        false,
    );

    painter.text(
        Pos2::new(center.x, center.y - radius - 20.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        SILK_WHITE,
    );

    let bottom_y = center.y + radius + 16.0;
    painter.text(
        Pos2::new(center.x - radius * 0.92, bottom_y),
        Align2::CENTER_CENTER,
        min_label,
        FontId::proportional(9.2),
        SILK_MUTED,
    );
    painter.text(
        Pos2::new(center.x + radius * 0.92, bottom_y),
        Align2::CENTER_CENTER,
        max_label,
        FontId::proportional(9.2),
        SILK_MUTED,
    );

    if response.hovered() || response.dragged() {
        anim_state.set_tooltip(
            Pos2::new(center.x, center.y - radius - 38.0),
            label,
            param,
            "",
        );
    }
}

/// Renders a realistic scalloped / fluted vintage black bakelite knob with drop shadow,
/// top-left studio lighting highlight, inner stepped dome, and crisp white pointer line.
fn draw_bakelite_fluted_cap(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    value_angle: f32,
    flutes: usize,
    highlighted: bool,
    is_large: bool,
) {
    // 1. Directional drop shadow cast onto faceplate
    painter.circle_filled(
        Pos2::new(center.x + 2.5, center.y + 4.5),
        radius + 1.5,
        Color32::from_rgba_unmultiplied(0, 0, 0, 140),
    );
    painter.circle_filled(
        Pos2::new(center.x + 1.2, center.y + 2.2),
        radius + 0.5,
        Color32::from_rgba_unmultiplied(0, 0, 0, 110),
    );

    // 2. Scalloped / fluted outer bakelite skirt rendered via shaded triangle-fan Mesh
    let segments = flutes * 10;
    let flute_amp = radius * 0.068;
    let base_r = radius - flute_amp;
    let inv_segs = 1.0 / (segments as f32);

    let mut mesh = Mesh::default();
    mesh.vertices.reserve(segments + 1);
    mesh.indices.reserve(segments * 3);
    mesh.colored_vertex(center, Color32::from_rgb(38, 40, 44));
    let mut outline = Vec::with_capacity(segments);

    for i in 0..segments {
        let frac = (i as f32) * inv_segs;
        let theta = value_angle + frac * TAU;
        let (sin_t, cos_t) = theta.sin_cos();
        let wave = (frac * (flutes as f32) * TAU).cos();
        let r = base_r + flute_amp * wave;
        let pt = Pos2::new(center.x + cos_t * r, center.y + sin_t * r);
        outline.push(pt);

        let light = ((-cos_t - sin_t) * 0.35 + 0.5).clamp(0.0, 1.0);
        let ridge = (wave * 0.5 + 0.5).clamp(0.0, 1.0);
        let lum = (16.0 + light * 24.0 + ridge * 16.0) as u8;
        mesh.colored_vertex(pt, Color32::from_rgb(lum, lum + 1, lum + 3));
    }

    for i in 0..segments {
        let curr = (i + 1) as u32;
        let next = if i + 1 == segments { 1 } else { (i + 2) as u32 };
        mesh.add_triangle(0, curr, next);
    }
    painter.add(Shape::mesh(mesh));

    let rim_col = if highlighted {
        Color32::from_rgb(130, 136, 146)
    } else {
        Color32::from_rgb(56, 60, 66)
    };
    painter.add(Shape::closed_line(outline, stroke(1.1, rim_col)));

    // 3. Stepped cylindrical inner cap with glossy specular bevel
    let inner_r = radius * 0.70;
    painter.circle_filled(
        Pos2::new(center.x, center.y + 1.2),
        inner_r + 1.0,
        Color32::from_rgba_unmultiplied(0, 0, 0, 140),
    );
    painter.circle_filled(center, inner_r, Color32::from_rgb(24, 26, 29));
    painter.circle_stroke(center, inner_r, stroke(1.2, Color32::from_rgb(66, 70, 78)));

    painter.circle_filled(
        Pos2::new(center.x - inner_r * 0.14, center.y - inner_r * 0.14),
        inner_r * 0.68,
        Color32::from_rgba_unmultiplied(255, 255, 255, 11),
    );

    // 4. Crisp vintage white pointer line
    let (sin_v, cos_v) = value_angle.sin_cos();
    let p_start = Pos2::new(center.x + cos_v * (inner_r * 0.20), center.y + sin_v * (inner_r * 0.20));
    let p_end = Pos2::new(center.x + cos_v * (radius * 0.90), center.y + sin_v * (radius * 0.90));
    let ptr_w = if is_large { 3.2 } else { 2.4 };
    painter.line_segment(
        [
            Pos2::new(p_start.x + 0.8, p_start.y + 0.8),
            Pos2::new(p_end.x + 0.8, p_end.y + 0.8),
        ],
        stroke(ptr_w, Color32::from_rgba_unmultiplied(0, 0, 0, 140)),
    );
    painter.line_segment([p_start, p_end], stroke(ptr_w, SILK_WHITE));
}

fn handle_knob_interaction<P: Param>(
    ui: &mut egui::Ui,
    hit_rect: Rect,
    param: &P,
    setter: &ParamSetter,
) -> egui::Response {
    let response = ui.allocate_rect(hit_rect, Sense::click_and_drag());

    if response.double_clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter_normalized(param, param.default_normalized_value());
        setter.end_set_parameter(param);
    }

    if response.drag_started() {
        setter.begin_set_parameter(param);
    }
    if response.dragged() {
        let dy = -response.drag_delta().y;
        if dy.abs() > 0.0 {
            let fine = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl || i.modifiers.command);
            let sensitivity = if fine { 0.0012 } else { 0.0052 };
            let next = (param.unmodulated_normalized_value() + dy * sensitivity).clamp(0.0, 1.0);
            setter.set_parameter_normalized(param, next);
        }
    }
    if response.drag_stopped() {
        setter.end_set_parameter(param);
    }

    if response.hovered() {
        let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll_y.abs() > 0.0 {
            let fine = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl || i.modifiers.command);
            let step = if fine { 0.0008 } else { 0.0025 };
            let next = (param.unmodulated_normalized_value() + scroll_y * step).clamp(0.0, 1.0);
            setter.begin_set_parameter(param);
            setter.set_parameter_normalized(param, next);
            setter.end_set_parameter(param);
        }
    }

    response
}

fn draw_punish_button(
    ui: &mut egui::Ui,
    center: Pos2,
    param: &BoolParam,
    setter: &ParamSetter,
) {
    let bezel_rect = Rect::from_center_size(center, Vec2::splat(40.0));
    let cap_rect = Rect::from_center_size(center, Vec2::splat(32.0));
    let response = ui.allocate_rect(bezel_rect, Sense::click());
    let active = param.value();

    if response.clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, !active);
        setter.end_set_parameter(param);
    }

    let painter = ui.painter();

    painter.text(
        Pos2::new(center.x, bezel_rect.min.y - 11.0),
        Align2::CENTER_CENTER,
        "PUNISH",
        FontId::proportional(10.5),
        if active { PUNISH_CORE } else { SILK_WHITE },
    );

    if active {
        for layer in 0..4 {
            let expand = 3.0 + (layer as f32) * 3.5;
            let alpha = (56 - layer * 13).max(8) as u8;
            painter.rect_filled(
                bezel_rect.expand(expand),
                CornerRadius::same(6),
                Color32::from_rgba_unmultiplied(0xFF, 0x5C, 0x33, alpha),
            );
        }
    }

    painter.rect_filled(bezel_rect, CornerRadius::same(4), Color32::from_rgb(10, 11, 13));
    painter.rect_stroke(
        bezel_rect,
        CornerRadius::same(4),
        stroke(1.0, Color32::from_rgb(54, 58, 64)),
        StrokeKind::Inside,
    );

    if active {
        painter.rect_filled(cap_rect, CornerRadius::same(3), PUNISH_EDGE);
        painter.rect_filled(cap_rect.shrink(3.5), CornerRadius::same(2), PUNISH_CORE);
        painter.rect_filled(
            cap_rect.shrink(8.0),
            CornerRadius::same(2),
            Color32::from_rgb(0xFF, 0x9C, 0x7A),
        );
        painter.rect_stroke(
            cap_rect,
            CornerRadius::same(3),
            stroke(1.2, Color32::from_rgb(0xFF, 0xA8, 0x85)),
            StrokeKind::Inside,
        );
    } else {
        let cap_col = if response.hovered() {
            Color32::from_rgb(0x66, 0x6A, 0x70)
        } else {
            Color32::from_rgb(0x5A, 0x5D, 0x61)
        };
        painter.rect_filled(cap_rect, CornerRadius::same(3), Color32::from_rgb(0x3D, 0x40, 0x45));
        painter.rect_filled(cap_rect.shrink(2.0), CornerRadius::same(2), cap_col);
        painter.line_segment(
            [
                Pos2::new(cap_rect.min.x + 3.0, cap_rect.min.y + 2.0),
                Pos2::new(cap_rect.max.x - 3.0, cap_rect.min.y + 2.0),
            ],
            stroke(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
        );
    }

    painter.text(
        cap_rect.center(),
        Align2::CENTER_CENTER,
        "ON",
        FontId::proportional(11.0),
        if active {
            Color32::from_rgb(38, 12, 6)
        } else {
            Color32::from_rgb(26, 28, 30)
        },
    );
}

/// Realistic brushed-metal hardware toggle switch (hex mounting nut + bushing + angled silver bat + LED).
fn draw_metal_toggle_switch(
    ui: &mut egui::Ui,
    center: Pos2,
    param: &BoolParam,
    setter: &ParamSetter,
    label: &str,
    led_color: Color32,
) {
    let hit_rect = Rect::from_center_size(center, Vec2::new(36.0, 48.0));
    let response = ui.allocate_rect(hit_rect, Sense::click());
    let active = param.value();

    if response.clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, !active);
        setter.end_set_parameter(param);
    }

    let painter = ui.painter();

    painter.text(
        Pos2::new(center.x, center.y - 24.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(9.8),
        if active { SILK_WHITE } else { SILK_MUTED },
    );

    let led_pos = Pos2::new(center.x, center.y - 14.0);
    painter.circle_filled(led_pos, 3.6, Color32::from_rgb(10, 11, 13));
    if active {
        painter.circle_filled(
            led_pos,
            6.5,
            Color32::from_rgba_unmultiplied(led_color.r(), led_color.g(), led_color.b(), 60),
        );
        painter.circle_filled(led_pos, 2.6, led_color);
        painter.circle_filled(
            Pos2::new(led_pos.x - 0.7, led_pos.y - 0.7),
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 190),
        );
    } else {
        painter.circle_filled(led_pos, 2.3, Color32::from_rgb(44, 48, 54));
    }

    let nut_center = Pos2::new(center.x, center.y + 4.0);

    painter.circle_filled(
        Pos2::new(nut_center.x + 1.0, nut_center.y + 2.0),
        10.5,
        Color32::from_rgba_unmultiplied(0, 0, 0, 145),
    );

    let nut_r = 9.5_f32;
    let hex_pts: Vec<Pos2> = HEX_UNIT
        .iter()
        .map(|&(ux, uy)| Pos2::new(nut_center.x + ux * nut_r, nut_center.y + uy * nut_r))
        .collect();
    let nut_fill = if response.hovered() {
        Color32::from_rgb(144, 150, 158)
    } else {
        Color32::from_rgb(122, 128, 136)
    };
    painter.add(Shape::convex_polygon(
        hex_pts,
        nut_fill,
        stroke(1.0, Color32::from_rgb(56, 60, 66)),
    ));

    painter.circle_filled(nut_center, 5.8, Color32::from_rgb(58, 62, 68));
    painter.circle_stroke(nut_center, 5.8, stroke(1.0, Color32::from_rgb(172, 178, 186)));
    painter.circle_filled(nut_center, 3.6, Color32::from_rgb(18, 20, 23));

    let bat_dir = if active { -1.0_f32 } else { 1.0_f32 };
    let tip = Pos2::new(nut_center.x, nut_center.y + bat_dir * 13.5);

    painter.line_segment(
        [
            Pos2::new(nut_center.x + 2.0, nut_center.y + 2.0),
            Pos2::new(tip.x + 2.5, tip.y + 2.5),
        ],
        stroke(5.0, Color32::from_rgba_unmultiplied(0, 0, 0, 120)),
    );
    painter.line_segment([nut_center, tip], stroke(4.6, Color32::from_rgb(138, 144, 152)));
    painter.line_segment(
        [
            Pos2::new(nut_center.x - 1.0, nut_center.y),
            Pos2::new(tip.x - 1.0, tip.y),
        ],
        stroke(1.8, Color32::from_rgb(220, 226, 234)),
    );
    painter.circle_filled(tip, 3.6, Color32::from_rgb(188, 194, 202));
    painter.circle_filled(
        Pos2::new(tip.x - 1.0, tip.y - 1.0),
        1.6,
        Color32::from_rgb(242, 246, 250),
    );
    painter.circle_stroke(tip, 3.6, stroke(0.8, Color32::from_rgb(76, 80, 88)));
}

/// Glossy black recessed vintage analog VU meter (`ATTITUDE`) with warm cream backlit face,
/// spring-damped black needle, and integrated bottom inner rim PUNCH (Crest Factor Reduction) bar.
fn draw_vintage_vu_meter(painter: &egui::Painter, rect: Rect, anim_state: &mut UiAnimState) {
    let needle_norm = anim_state.vu_pos;
    let cfr_db = anim_state.cfr_display;

    // 1. Outer recessed drop shadow + glossy black bezel
    painter.rect_filled(
        rect.expand(2.0),
        CornerRadius::same(11),
        Color32::from_rgba_unmultiplied(0, 0, 0, 165),
    );
    painter.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(12, 13, 15));
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        stroke(1.5, Color32::from_rgb(52, 56, 62)),
        StrokeKind::Inside,
    );

    // 2. Warm cream/ivory VU window face
    let face_rect = vu_face_rect(rect);

    let fc = Pos2::new(face_rect.center().x, face_rect.min.y + face_rect.height() * 0.52);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(fc, VU_CREAM_CENTER);
    let ring = [
        (face_rect.min, VU_CREAM_EDGE),
        (
            Pos2::new(fc.x, face_rect.min.y),
            lerp_color(VU_CREAM_CENTER, VU_CREAM_EDGE, 0.45),
        ),
        (Pos2::new(face_rect.max.x, face_rect.min.y), VU_CREAM_EDGE),
        (
            Pos2::new(face_rect.max.x, fc.y),
            lerp_color(VU_CREAM_CENTER, VU_CREAM_EDGE, 0.55),
        ),
        (face_rect.max, VU_CREAM_EDGE),
        (
            Pos2::new(fc.x, face_rect.max.y),
            lerp_color(VU_CREAM_CENTER, VU_CREAM_EDGE, 0.35),
        ),
        (Pos2::new(face_rect.min.x, face_rect.max.y), VU_CREAM_EDGE),
        (
            Pos2::new(face_rect.min.x, fc.y),
            lerp_color(VU_CREAM_CENTER, VU_CREAM_EDGE, 0.55),
        ),
    ];
    for (p, c) in ring {
        mesh.colored_vertex(p, c);
    }
    for i in 0..8_u32 {
        let next = if i == 7 { 1 } else { i + 2 };
        mesh.add_triangle(0, i + 1, next);
    }
    painter.add(Shape::mesh(mesh));

    // Inner recessed shadow along top of VU window
    painter.line_segment(
        [
            Pos2::new(face_rect.min.x, face_rect.min.y + 1.0),
            Pos2::new(face_rect.max.x, face_rect.min.y + 1.0),
        ],
        stroke(3.0, Color32::from_rgba_unmultiplied(0, 0, 0, 58)),
    );

    // 3. Arched Vintage VU Scale (using cached arc polylines)
    let pivot = vu_pivot(face_rect);
    let arc_r = VU_ARC_RADIUS;

    painter.add(Shape::line(
        anim_state.cache.vu_dark_arc.clone(),
        stroke(1.4, VU_INK),
    ));
    painter.add(Shape::line(
        anim_state.cache.vu_red_arc.clone(),
        stroke(3.6, VU_RED),
    ));

    const TICKS: [(f32, &str, bool); 11] = [
        (-20.0, "-20", false),
        (-10.0, "10", false),
        (-7.0, "7", false),
        (-5.0, "5", false),
        (-3.0, "3", false),
        (-2.0, "2", false),
        (-1.0, "1", false),
        (0.0, "0", false),
        (1.0, "+1", true),
        (2.0, "+2", true),
        (3.0, "+3", true),
    ];

    for (db, text, is_red) in TICKS {
        let a = vu_angle(vu_db_to_norm(db));
        let (sin_a, cos_a) = a.sin_cos();
        let col = if is_red { VU_RED } else { VU_INK };
        let p0 = Pos2::new(pivot.x + cos_a * (arc_r - 4.0), pivot.y + sin_a * (arc_r - 4.0));
        let p1 = Pos2::new(pivot.x + cos_a * (arc_r + 6.0), pivot.y + sin_a * (arc_r + 6.0));
        painter.line_segment([p0, p1], stroke(1.3, col));

        let tp = Pos2::new(pivot.x + cos_a * (arc_r + 15.5), pivot.y + sin_a * (arc_r + 15.5));
        painter.text(tp, Align2::CENTER_CENTER, text, FontId::proportional(9.5), col);
    }

    painter.text(
        Pos2::new(face_rect.center().x, face_rect.min.y + 68.0),
        Align2::CENTER_CENTER,
        "ATTITUDE",
        FontId::proportional(13.0),
        VU_INK,
    );
    painter.text(
        Pos2::new(face_rect.center().x, face_rect.min.y + 83.0),
        Align2::CENTER_CENTER,
        "VU",
        FontId::proportional(9.0),
        Color32::from_rgb(95, 86, 74),
    );

    // 4. Spring-damped pivoting black needle (clipped cleanly inside VU face)
    let clipped_painter = painter.with_clip_rect(face_rect);
    let needle_angle = vu_angle(needle_norm.clamp(0.0, 1.02));
    let (sin_n, cos_n) = needle_angle.sin_cos();
    let needle_len = arc_r + 11.0;
    let needle_tip = Pos2::new(pivot.x + cos_n * needle_len, pivot.y + sin_n * needle_len);

    clipped_painter.line_segment(
        [
            Pos2::new(pivot.x + 2.0, pivot.y + 1.5),
            Pos2::new(needle_tip.x + 2.0, needle_tip.y + 1.5),
        ],
        stroke(2.0, Color32::from_rgba_unmultiplied(30, 22, 12, 48)),
    );
    clipped_painter.line_segment([pivot, needle_tip], stroke(1.9, Color32::from_rgb(16, 15, 14)));

    clipped_painter.circle_filled(
        Pos2::new(face_rect.center().x, face_rect.max.y + 4.0),
        14.0,
        Color32::from_rgb(16, 17, 19),
    );

    clipped_painter.rect_filled(
        Rect::from_min_max(face_rect.min, Pos2::new(face_rect.max.x, face_rect.min.y + 16.0)),
        CornerRadius::same(0),
        Color32::from_rgba_unmultiplied(255, 255, 255, 18),
    );

    painter.rect_stroke(
        face_rect,
        CornerRadius::same(4),
        stroke(1.4, Color32::from_rgb(8, 9, 10)),
        StrokeKind::Inside,
    );

    // 5. Integrated Bottom Inner Rim PUNCH (Crest Factor Reduction 0..12 dB) Strip
    let strip_rect = Rect::from_min_max(
        Pos2::new(rect.min.x + 12.0, face_rect.max.y + 4.0),
        Pos2::new(rect.max.x - 12.0, rect.max.y - 5.0),
    );
    painter.text(
        Pos2::new(strip_rect.min.x, strip_rect.center().y),
        Align2::LEFT_CENTER,
        "PUNCH",
        FontId::proportional(8.8),
        SILK_MUTED,
    );

    let bar_x0 = strip_rect.min.x + 40.0;
    let bar_x1 = strip_rect.max.x - 42.0;
    let bar_h = 7.0;
    let seg_count = 16_usize;
    let seg_gap = 2.0_f32;
    let seg_w = ((bar_x1 - bar_x0) - seg_gap * ((seg_count - 1) as f32)) / (seg_count as f32);
    let clamped_cfr = cfr_db.clamp(0.0, 12.0);
    let active_segs = ((clamped_cfr / 12.0) * (seg_count as f32)).round() as usize;

    for i in 0..seg_count {
        let sx = bar_x0 + (i as f32) * (seg_w + seg_gap);
        let seg_rect = Rect::from_min_size(
            Pos2::new(sx, strip_rect.center().y - bar_h * 0.5),
            Vec2::new(seg_w, bar_h),
        );
        let lit = i < active_segs;
        let seg_col = if !lit {
            Color32::from_rgb(34, 36, 40)
        } else if i < 6 {
            LED_AMBER
        } else if i < 11 {
            STYLE_ORANGE_CORE
        } else {
            LED_RED
        };
        painter.rect_filled(seg_rect, CornerRadius::same(1), seg_col);
    }

    // Reuse pre-allocated String buffer for CFR readout (zero heap alloc per frame)
    anim_state.cfr_text_buf.clear();
    let _ = write!(&mut anim_state.cfr_text_buf, "{clamped_cfr:.1} dB");
    painter.text(
        Pos2::new(strip_rect.max.x, strip_rect.center().y),
        Align2::RIGHT_CENTER,
        &anim_state.cfr_text_buf,
        FontId::monospace(8.8),
        if cfr_db > 6.0 {
            PUNISH_CORE
        } else if cfr_db > 0.4 {
            LED_AMBER
        } else {
            SILK_DIM
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_style_button(
    ui: &mut egui::Ui,
    rect: Rect,
    meta: &StyleButtonMeta,
    mid_param: &EnumParam<CircuitType>,
    side_param: &EnumParam<CircuitType>,
    setter: &ParamSetter,
    ms_active: bool,
) {
    let mid_selected = mid_param.value() == meta.circuit;
    let side_selected = side_param.value() == meta.circuit;

    let bezel_rect = rect.expand(3.0);

    let (hovered_top, hovered_bottom) = if ms_active {
        let top_rect = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.center().y));
        let bot_rect = Rect::from_min_max(Pos2::new(rect.min.x, rect.center().y), rect.max);

        let r_top = ui.allocate_rect(top_rect, Sense::click());
        let r_bot = ui.allocate_rect(bot_rect, Sense::click());

        if r_top.clicked() {
            setter.begin_set_parameter(mid_param);
            setter.set_parameter(mid_param, meta.circuit);
            setter.end_set_parameter(mid_param);
        }
        if r_bot.clicked() {
            setter.begin_set_parameter(side_param);
            setter.set_parameter(side_param, meta.circuit);
            setter.end_set_parameter(side_param);
        }
        (r_top.hovered(), r_bot.hovered())
    } else {
        let r = ui.allocate_rect(bezel_rect, Sense::click());
        if r.clicked() {
            setter.begin_set_parameter(mid_param);
            setter.set_parameter(mid_param, meta.circuit);
            setter.end_set_parameter(mid_param);
        }
        (r.hovered(), r.hovered())
    };

    let painter = ui.painter();

    if !ms_active && mid_selected {
        painter.rect_filled(
            bezel_rect.expand(4.5),
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(0xFF, 0x6B, 0x3D, 46),
        );
    } else if ms_active {
        if mid_selected {
            let top_glow = Rect::from_min_max(
                Pos2::new(bezel_rect.min.x - 3.0, bezel_rect.min.y - 3.5),
                Pos2::new(bezel_rect.max.x + 3.0, bezel_rect.center().y),
            );
            painter.rect_filled(
                top_glow,
                CornerRadius::same(5),
                Color32::from_rgba_unmultiplied(0xFF, 0x4A, 0x5A, 48),
            );
        }
        if side_selected {
            let bot_glow = Rect::from_min_max(
                Pos2::new(bezel_rect.min.x - 3.0, bezel_rect.center().y),
                Pos2::new(bezel_rect.max.x + 3.0, bezel_rect.max.y + 3.5),
            );
            painter.rect_filled(
                bot_glow,
                CornerRadius::same(5),
                Color32::from_rgba_unmultiplied(0x00, 0xE5, 0xFF, 44),
            );
        }
    }

    painter.rect_filled(bezel_rect, CornerRadius::same(4), Color32::from_rgb(9, 10, 12));
    painter.rect_stroke(
        bezel_rect,
        CornerRadius::same(4),
        stroke(1.0, Color32::from_rgb(48, 52, 58)),
        StrokeKind::Inside,
    );

    if !ms_active {
        if mid_selected {
            painter.rect_filled(rect, CornerRadius::same(3), STYLE_ORANGE_EDGE);
            painter.rect_filled(rect.shrink(3.0), CornerRadius::same(2), STYLE_ORANGE_CORE);
            painter.rect_filled(
                rect.shrink(7.0),
                CornerRadius::same(2),
                Color32::from_rgb(0xFF, 0xA8, 0x82),
            );
            painter.rect_stroke(
                rect,
                CornerRadius::same(3),
                stroke(1.0, Color32::from_rgb(0xFF, 0xB4, 0x90)),
                StrokeKind::Inside,
            );
        } else {
            let fill = if hovered_top {
                Color32::from_rgb(0x52, 0x56, 0x5C)
            } else {
                Color32::from_rgb(0x42, 0x45, 0x4A)
            };
            painter.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(0x2E, 0x31, 0x36));
            painter.rect_filled(rect.shrink(1.8), CornerRadius::same(2), fill);
        }

        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            meta.short,
            FontId::proportional(13.0),
            if mid_selected {
                Color32::from_rgb(36, 12, 6)
            } else {
                Color32::from_rgb(24, 26, 29)
            },
        );
    } else {
        let top_rect = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.center().y - 0.8));
        let bot_rect = Rect::from_min_max(Pos2::new(rect.min.x, rect.center().y + 0.8), rect.max);

        if mid_selected {
            painter.rect_filled(top_rect, CornerRadius::same(2), MID_RED_EDGE);
            painter.rect_filled(top_rect.shrink(2.0), CornerRadius::same(1), MID_RED_CORE);
        } else {
            let fill = if hovered_top {
                Color32::from_rgb(0x56, 0x5A, 0x62)
            } else {
                Color32::from_rgb(0x3F, 0x42, 0x48)
            };
            painter.rect_filled(top_rect, CornerRadius::same(2), fill);
        }

        if side_selected {
            painter.rect_filled(bot_rect, CornerRadius::same(2), SIDE_CYAN_EDGE);
            painter.rect_filled(bot_rect.shrink(2.0), CornerRadius::same(1), SIDE_CYAN_CORE);
        } else {
            let fill = if hovered_bottom {
                Color32::from_rgb(0x56, 0x5A, 0x62)
            } else {
                Color32::from_rgb(0x3F, 0x42, 0x48)
            };
            painter.rect_filled(bot_rect, CornerRadius::same(2), fill);
        }

        painter.line_segment(
            [
                Pos2::new(rect.min.x, rect.center().y),
                Pos2::new(rect.max.x, rect.center().y),
            ],
            stroke(1.4, Color32::from_rgb(12, 13, 15)),
        );

        painter.text(
            top_rect.center(),
            Align2::CENTER_CENTER,
            meta.mid_label,
            FontId::proportional(8.8),
            if mid_selected {
                Color32::from_rgb(36, 8, 12)
            } else {
                Color32::from_rgb(20, 22, 25)
            },
        );
        painter.text(
            bot_rect.center(),
            Align2::CENTER_CENTER,
            meta.side_label,
            FontId::proportional(8.8),
            if side_selected {
                Color32::from_rgb(6, 26, 32)
            } else {
                Color32::from_rgb(20, 22, 25)
            },
        );
    }

    let label_col = if mid_selected || (ms_active && side_selected) {
        SILK_WHITE
    } else {
        SILK_DIM
    };
    painter.text(
        Pos2::new(rect.center().x, bezel_rect.max.y + 9.0),
        Align2::CENTER_CENTER,
        meta.name,
        FontId::proportional(8.5),
        label_col,
    );
}

fn draw_value_tooltip(painter: &egui::Painter, anchor: Pos2, text: &str, bounds: Rect) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::monospace(10.0), SILK_WHITE);
    let w = (galley.size().x + 16.0).max(74.0);
    let h = 20.0;
    let cx = anchor.x.clamp(bounds.min.x + w * 0.5 + 8.0, bounds.max.x - w * 0.5 - 8.0);
    let cy = anchor.y.clamp(bounds.min.y + h * 0.5 + 6.0, bounds.max.y - h * 0.5 - 6.0);
    let rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(w, h));

    painter.rect_filled(
        rect.expand(1.5),
        CornerRadius::same(5),
        Color32::from_rgba_unmultiplied(0, 0, 0, 145),
    );
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 16, 19));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        stroke(1.0, Color32::from_rgb(98, 104, 116)),
        StrokeKind::Inside,
    );
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    painter.galley(text_pos, galley, SILK_WHITE);
}
