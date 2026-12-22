//! Dynamic top-bar HUD overlay: clock, FPS readout, and voice input level meter + sparkline.

use alchemy_ui_core::Theme;
use alchemy_ui_text::measure_line;

use super::super::super::paint::{AdaptedLayout, AdaptedViewBuilder};
use super::super::super::voice_ui::MicVoiceMode;
use super::super::*;
use super::bars::{mode_tint, with_alpha, TopBarHudLayout, ICON_SIDE};

/// Chrome input meter: wide capsule between mic mode and speaker.
pub(crate) const METER_W: f32 = 156.0;
/// ~2× prior thin bar so the pitch sparkline has vertical room.
pub(crate) const METER_H: f32 = 24.0;
/// Reserved width for the top-right FPS readout so the Safe Mode shield never shifts horizontally
/// when FPS digits change (and static chrome does not depend on live FPS text).
pub(super) const FPS_SLOT_W: f32 = 64.0;
/// Light gray track under mode-colored L→R level fill + pitch sparkline.
const METER_TRACK: Color = Color::rgba(0.52, 0.54, 0.58, 0.90);

/// Soft mode wash baked into the gray track so the capsule SDF stays clean.
fn meter_track_color(tint: Color) -> Color {
    Color::rgba(
        METER_TRACK.r * 0.78 + tint.r * 0.22,
        METER_TRACK.g * 0.78 + tint.g * 0.22,
        METER_TRACK.b * 0.78 + tint.b * 0.22,
        METER_TRACK.a,
    )
}

/// Build the dynamic top-bar HUD overlay (clock, FPS, voice input level meter) into `out`.
///
/// Separated from [`build_chrome_view`] so 1 Hz clock/FPS ticks and 10 Hz voice meter
/// updates never rebuild or re-upload the static chrome + page layer (#574).
/// Empty when Dash is closed or while the full-canvas Session Enter modal is active.
pub(crate) fn build_chrome_hud_view(out: &mut AdaptedLayout, state: &DashState) {
    out.clear();
    if !state.open || state.room.session_enter_active || state.step1_shows_welcome() {
        return;
    }
    let hud = TopBarHudLayout::compute(state);
    let mode = MicVoiceMode::from_mic_muted(state.voice.mic_muted);
    let base_dp = Theme::DEFAULT
        .text
        .base
        .max(Theme::DEFAULT.density.min_text_dp());
    let scale = (base_dp / 12.0).max(0.5);

    let mut view = AdaptedViewBuilder::new(out);
    paint_level_meter(
        &mut view,
        hud.meter_rect,
        mode,
        state.voice.input_level_pct,
        &state.meter_wave,
        state.voice.gate_mark_pct,
    );

    if state.show_fps_hud && !state.fps_label.is_empty() {
        let m = measure_line(&state.fps_label, base_dp);
        let fw = m.width.clamp(1.0, FPS_SLOT_W);
        let fh = m.line_height.max(base_dp);
        let fx = (hud.fps_slot_right - fw).max(hud.shield_x + ICON_SIDE + 8.0);
        let fy = hud.edge_dp + (TOP_H - fh) * 0.5;
        view.push_label(Rect::new(fx, fy, fw, fh), &state.fps_label, MUTED, scale);
    }

    if !state.time_label.is_empty() {
        let m = measure_line(&state.time_label, base_dp);
        let tw = m.width.max(1.0);
        let th = m.line_height.max(base_dp);
        let left_end = hud.meter_rect.x + hud.meter_rect.w + 6.0 + ICON_SIDE;
        let min_x = left_end + 8.0;
        let max_right = hud.shield_x - 8.0;
        if max_right - min_x >= tw {
            let tx = ((hud.canvas_w - tw) * 0.5).clamp(min_x, max_right - tw);
            let ty = hud.edge_dp + (TOP_H - th) * 0.5;
            view.push_label(Rect::new(tx, ty, tw, th), &state.time_label, TEXT, scale);
        }
    }
}

/// Wide light-gray rounded track + mode border; L→R RMS fill; pitch sparkline (newest left).
fn paint_level_meter(
    view: &mut AdaptedViewBuilder<'_>,
    meter: Rect,
    mode: MicVoiceMode,
    level_pct: u8,
    wave: &[u8],
    gate_pct: u8,
) {
    let tint = mode_tint(mode);
    let control = crate::spatial_lens::glass::control_payload();
    view.push_rect_styled(
        meter,
        meter_track_color(tint),
        Some(control),
        Some(super::super::super::paint::to_ui_color(tint).packed()),
    );
    // Border-inset span for fill / gate (keeps the mode edge visible; no CONTROL_RADIUS gap).
    // Sparkline uses an extra residual-radius X pad inside this span — see paint_meter_sparkline.
    let inset = crate::spatial_lens::glass::CONTROL_BORDER_T.max(1.0);
    let span = Rect::new(
        meter.x + inset,
        meter.y + inset,
        (meter.w - inset * 2.0).max(1.0),
        (meter.h - inset * 2.0).max(1.0),
    );
    let fill_w = span.w * (f32::from(level_pct) / 100.0).clamp(0.0, 1.0);
    if fill_w > 0.5 {
        // Radius clamped to half-min so a short fill stays a stub, not a full control pill.
        let radius = crate::spatial_lens::glass::CONTROL_RADIUS
            .min(fill_w * 0.5)
            .min(span.h * 0.5);
        view.push_rect_styled(
            Rect::new(span.x, span.y, fill_w, span.h),
            with_alpha(tint, 0.45),
            Some(crate::spatial_lens::prim::rounded_box_payload(
                radius, 0.0, 0.0,
            )),
            None,
        );
    }
    paint_meter_sparkline(view, span, tint, wave);
    // Gate mark (visual only); clamped so the 1.5dp stroke stays inside `span`.
    let gate_half = 0.75;
    let gate_lo = span.x + gate_half;
    let gate_hi = (span.x + span.w - gate_half).max(gate_lo);
    let gate_x = (span.x + span.w * (f32::from(gate_pct.min(100)) / 100.0)).clamp(gate_lo, gate_hi);
    view.push_rect(
        Rect::new(
            gate_x - gate_half,
            span.y + 1.0,
            gate_half * 2.0,
            span.h - 2.0,
        ),
        Color::rgba(0.88, 0.90, 0.93, 0.95),
    );
}

/// Mode-colored pitch contour (sparkline): Y = F0 bin, newest left; unvoiced sits on the floor.
///
/// X is inset by the residual control radius so stamps stay inside the capsule flat; fill/gate
/// keep the wider border-inset span (level % vs F0 contour — different jobs).
/// No line prim: near-flat chords are one thin rect; steeper chords are endpoint dots only.
fn paint_meter_sparkline(view: &mut AdaptedViewBuilder<'_>, span: Rect, tint: Color, wave: &[u8]) {
    let n = wave.len();
    if n == 0 {
        return;
    }
    let thickness = 1.5;
    // Same border inset as fill/gate, then residual control radius for the round caps.
    let inset = crate::spatial_lens::glass::CONTROL_BORDER_T.max(1.0);
    let cap_pad = (crate::spatial_lens::glass::CONTROL_RADIUS - inset).max(thickness);
    let pad_y = 1.0;
    let plot_w = (span.w - cap_pad * 2.0).max(1.0);
    let plot_h = (span.h - pad_y * 2.0).max(1.0);
    let plot_x = span.x + cap_pad;
    let step = plot_w / n as f32;
    let stroke = with_alpha(tint, 0.95);
    let y_at = |pct: u8| {
        let t = (f32::from(pct) / 100.0).clamp(0.0, 1.0);
        // High pitch toward the top of the capsule; silence rides the floor.
        span.y + pad_y + plot_h * (1.0 - t)
    };
    let x_at = |i: usize| plot_x + (i as f32 + 0.5) * step;

    if n == 1 {
        push_line_dot(view, x_at(0), y_at(wave[0]), thickness, stroke);
        return;
    }
    for i in 0..(n - 1) {
        push_line_segment(
            view,
            x_at(i),
            y_at(wave[i]),
            x_at(i + 1),
            y_at(wave[i + 1]),
            thickness,
            stroke,
        );
    }
}

fn push_line_dot(view: &mut AdaptedViewBuilder<'_>, x: f32, y: f32, thickness: f32, color: Color) {
    view.push_rect(
        Rect::new(
            x - thickness * 0.5,
            y - thickness * 0.5,
            thickness,
            thickness,
        ),
        color,
    );
}

/// Chrome-cheap chord: flat → one thin rect; steep → endpoint dots (not a filled stroke).
fn push_line_segment(
    view: &mut AdaptedViewBuilder<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: Color,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.25 {
        push_line_dot(view, x0, y0, thickness, color);
        return;
    }
    // Near-horizontal (silence floor / gentle pitch): one thin rect, O(1) prims.
    if dy.abs() <= thickness {
        let x = x0.min(x1);
        let y = (y0 + y1) * 0.5 - thickness * 0.5;
        view.push_rect(Rect::new(x, y, dx.abs().max(thickness), thickness), color);
        return;
    }
    // Steeper: endpoints only (≤2 prims / chord). Joint dots may overlap — cosmetic only.
    push_line_dot(view, x0, y0, thickness, color);
    push_line_dot(view, x1, y1, thickness, color);
}
