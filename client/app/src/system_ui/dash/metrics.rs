//! Pure layout metrics for Dash page overlays (no paint).
//!
//! Guarantees: deterministic from DashState / constants; no I/O.

use super::*;

/// Settings Laser layout (single SSoT for rebuild + content height - x00ee).
pub(super) const SETTINGS_LASER_Y: f32 = 236.0;
/// Offset from `SETTINGS_LASER_Y` to first float row (title + ShowInDesktop + gap).
pub(super) const SETTINGS_LASER_ROWS_TOP: f32 = 80.0;
pub(super) const SETTINGS_LASER_ROW_H: f32 = 54.0;
pub(super) const SETTINGS_LASER_PAD_AFTER: f32 = 12.0;

/// Settings Connection profile block (x0129) — between Laser and Server Operator.
pub(super) const SETTINGS_CONN_PAD_AFTER: f32 = 16.0;
pub(super) const SETTINGS_CONN_SWITCH_ROW_H: f32 = 40.0;
pub(super) const SETTINGS_CONN_SWITCH_GAP: f32 = 8.0;

pub(super) fn settings_laser_block_h() -> f32 {
    SETTINGS_LASER_ROWS_TOP
        + (LaserFloatParam::ALL.len() as f32) * SETTINGS_LASER_ROW_H
        + SETTINGS_LASER_PAD_AFTER
}

/// ShowInDesktop / Reset widths for one Settings row. Never panics; never overflows `row_w`.
pub(super) fn laser_show_reset_widths(row_w: f32) -> (f32, f32, f32) {
    let gap = 12.0_f32;
    if row_w <= 0.0 {
        return (0.0, gap, 0.0);
    }
    if row_w < gap + 40.0 {
        return (row_w, gap, 0.0);
    }
    let mut reset_w = if row_w < 200.0 {
        // Prefer ≤72 without `clamp(72, cap)` (cap may be <72 on narrow rows).
        (row_w * 0.4).min(72.0)
    } else {
        (row_w * 0.35).clamp(120.0, 168.0)
    };
    reset_w = reset_w.min(row_w - gap).max(0.0);
    let show_w = (row_w - reset_w - gap).clamp(0.0, 360.0);
    debug_assert!(show_w + gap + reset_w <= row_w + 1e-3);
    (show_w, gap, reset_w)
}

pub(super) fn settings_connection_profile_y() -> f32 {
    SETTINGS_LASER_Y + settings_laser_block_h()
}

/// Height of Connection profile section from its local y=0 (title → edit → pad).
/// Keep in sync with [`super::settings::build_settings_view`] Connection profile offsets.
pub(super) fn settings_connection_profile_block_h(state: &DashState) -> f32 {
    let recent_n = state
        .connection_profiles
        .len()
        .min(crate::operator_prefs::RECENT_PROFILE_UI_SLOTS) as f32;
    // title(+26) + hint(+36) + Current(+22) + name(+20) + summary(+36) + Switch(+20)
    let before_rows = 26.0 + 36.0 + 22.0 + 20.0 + 36.0 + 20.0;
    let frick = SETTINGS_CONN_SWITCH_ROW_H + SETTINGS_CONN_SWITCH_GAP;
    let recent = recent_n * (SETTINGS_CONN_SWITCH_ROW_H + SETTINGS_CONN_SWITCH_GAP);
    let edit_header = 24.0;
    let edit_body = if state.custom_advanced_open {
        let manual_note = if state.custom_endpoints_manual {
            18.0
        } else {
            0.0
        };
        // host+Apply row + Advanced toggle + 4 fields + optional note
        44.0 + 26.0 + 4.0 * 34.0 + manual_note
    } else {
        // host+Apply + Advanced toggle + compact preview
        44.0 + 26.0 + 20.0
    };
    before_rows + frick + recent + edit_header + edit_body + SETTINGS_CONN_PAD_AFTER
}

pub(super) fn settings_server_operator_y(state: &DashState) -> f32 {
    settings_connection_profile_y() + settings_connection_profile_block_h(state)
}

/// Organizing body content height (from body top). Keep in sync with
/// [`build_main_hub_organizing_view`] offsets (Popular + My worlds window + Host + Create).
pub(super) fn organizing_content_height(state: &DashState) -> f32 {
    const ROW_H: f32 = 32.0;
    const GAP: f32 = 4.0;
    let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
    let shown = state.worlds_rooms.len().min(visible).max(1);
    let list_h = 8.0 + shown as f32 * (ROW_H + GAP) + 4.0;
    // Popular title+card, My worlds header, list, Host row gap, Create, bottom pad.
    24.0 + 68.0 + 28.0 + list_h + 48.0 + 44.0 + 12.0
}

/// Local content height for Settings (from panel top). Derived from layout offsets -
/// includes optional in-session status banner under Server Operator.
pub(super) fn settings_content_height(state: &DashState) -> f32 {
    let so = settings_server_operator_y(state);
    let adv = if state.session_shell_active() && !state.home_status.is_empty() {
        so + 152.0
    } else {
        so + 124.0
    };
    let btn = adv + 108.0;
    let hier_rows = if state.hierarchy_rows.is_empty() {
        1.0
    } else {
        state.hierarchy_rows.len().min(8) as f32
    };
    let hierarchy = 36.0 + 32.0 + (hier_rows * 29.0) + 8.0;
    let xray = if state.epoch_xray_text.is_empty() {
        0.0
    } else {
        120.0
    };
    // join/start row + status + Safety (x0154) + Voice (x0152) + Hierarchy + optional X-Ray + bottom pad
    btn + 48.0 + 18.0 + SETTINGS_SAFETY_H + settings_voice_h(state) + hierarchy + xray + 12.0
}

/// Settings Safety block (title + report button + hint), placed under the Join / Start status.
pub(super) const SETTINGS_SAFETY_H: f32 = 100.0;

/// Shared with Settings Voice paint (`paint_settings_voice`) so scroll height cannot drift.
pub(super) const SETTINGS_VOICE_TITLE_H: f32 = 28.0;
pub(super) const SETTINGS_VOICE_TOGGLE_H: f32 = 44.0;
pub(super) const SETTINGS_VOICE_SECTION_LABEL_H: f32 = 22.0;
pub(super) const SETTINGS_VOICE_DEFAULT_ROW_H: f32 = 32.0;
pub(super) const SETTINGS_VOICE_DEVICE_ROW_H: f32 = 28.0;
pub(super) const SETTINGS_VOICE_SECTION_GAP: f32 = 8.0;

/// Settings Voice block height (talk mode, mic test, device lists) under Safety (x0152 Phase 2).
/// Must match [`super::settings`] paint: title + 2 toggles + default rows + painted device rows.
pub(super) fn settings_voice_h(state: &DashState) -> f32 {
    use crate::system_ui::voice_ui::MAX_SETTINGS_DEVICE_ROWS;
    let n_in = state
        .voice
        .devices
        .inputs
        .len()
        .min(MAX_SETTINGS_DEVICE_ROWS) as f32;
    let n_out = state
        .voice
        .devices
        .outputs
        .len()
        .min(MAX_SETTINGS_DEVICE_ROWS) as f32;
    SETTINGS_VOICE_TITLE_H
        + SETTINGS_VOICE_TOGGLE_H
        + SETTINGS_VOICE_TOGGLE_H
        + SETTINGS_VOICE_SECTION_LABEL_H
        + SETTINGS_VOICE_DEFAULT_ROW_H
        + n_in * SETTINGS_VOICE_DEVICE_ROW_H
        + SETTINGS_VOICE_SECTION_GAP
        + SETTINGS_VOICE_SECTION_LABEL_H
        + SETTINGS_VOICE_DEFAULT_ROW_H
        + n_out * SETTINGS_VOICE_DEVICE_ROW_H
}

/// Center body metrics for Dash page overlays (Settings / Home / Exit /
/// MainHub / Room / Inventory). Step1 / Federation stub use
/// [`step1_float_shell_rect`] instead (x0135).
/// Sign in (`Step2Auth`) uses floating chrome reserves (x0142).
pub(super) fn page_body_rect(state: &DashState) -> Rect {
    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    let float = state.shell.float_chrome_bars();
    let top_gap = if float {
        CHROME_EDGE + TOP_H + CHROME_STACK_GAP
    } else {
        TOP_H + 24.0
    };
    let bot_gap = if !state.shell.shows_bottom_tabs() {
        if float {
            CHROME_EDGE + CHROME_STACK_GAP
        } else {
            24.0
        }
    } else if float {
        CHROME_EDGE + BOTTOM_H + CHROME_STACK_GAP
    } else {
        BOTTOM_H + 24.0
    };
    let cy0 = top_gap;
    let cy1 = h - bot_gap;
    let ch = (cy1 - cy0).max(80.0);
    // Float shells match top/bottom chrome bar width (x0142 follow-up).
    let (cx, cw) = if float {
        let cw = (w - 2.0 * CHROME_EDGE).max(1.0);
        (CHROME_EDGE, cw)
    } else {
        (w * 0.12, w * 0.76)
    };
    Rect::new(cx, cy0, cw, ch)
}

/// Outer floating glass board for Step1 / Federation stub (x0135 · widened x0138).
/// Width matches floating top/bottom chrome bars (`CHROME_EDGE` · x0142).
/// Reserves floating chrome bars + stack gap (x0142; was TOP_H+20 / BOTTOM_H+4).
pub(super) fn step1_float_shell_rect(state: &DashState) -> Rect {
    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    let pw = (w - 2.0 * CHROME_EDGE).max(1.0);
    let top_gap = CHROME_EDGE + TOP_H + CHROME_STACK_GAP;
    let bot_gap = if state.shell.shows_bottom_tabs() {
        CHROME_EDGE + BOTTOM_H + CHROME_STACK_GAP
    } else {
        28.0
    };
    let avail = (h - top_gap - bot_gap).max(80.0);
    let ph = avail.min(560.0).max(avail.min(300.0));
    let px = CHROME_EDGE;
    let py = top_gap + (avail - ph) * 0.35;
    Rect::new(px, py, pw, ph)
}

/// Content inset inside [`step1_float_shell_rect`] (x0135).
/// Tighter than 28 so one Recent row still fits under the bottom bar at 540p (x0139).
pub(super) const STEP1_SHELL_PAD: f32 = 12.0;

/// Settings Resonite-style scrollbar (track + pill thumb) — paint / pointer / click SSoT.
pub(crate) const SETTINGS_SCROLLBAR_W: f32 = 14.0;
pub(crate) const SETTINGS_SCROLLBAR_MARGIN: f32 = 8.0;
pub(crate) const SETTINGS_SCROLLBAR_MIN_THUMB_H: f32 = 32.0;

/// Track + thumb geometry for Settings body overflow.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SettingsScrollbarGeom {
    pub track: Rect,
    pub thumb: Rect,
    pub max_scroll: f32,
    /// Vertical room the thumb can travel (`track.h - thumb.h`).
    pub travel: f32,
}

/// `None` when content fits the panel (no bar).
pub(crate) fn settings_scrollbar_geom(
    panel: Rect,
    content_h: f32,
    scroll: f32,
) -> Option<SettingsScrollbarGeom> {
    let max_scroll = (content_h - panel.h).max(0.0);
    if max_scroll <= 1.0 {
        return None;
    }
    let track_h = (panel.h - 2.0 * SETTINGS_SCROLLBAR_MARGIN).max(1.0);
    let track = Rect::new(
        panel.x + panel.w - SETTINGS_SCROLLBAR_MARGIN - SETTINGS_SCROLLBAR_W,
        panel.y + SETTINGS_SCROLLBAR_MARGIN,
        SETTINGS_SCROLLBAR_W,
        track_h,
    );
    let visible_ratio = (panel.h / content_h.max(1.0)).clamp(0.0, 1.0);
    let thumb_h = (track.h * visible_ratio)
        .max(SETTINGS_SCROLLBAR_MIN_THUMB_H)
        .min(track.h);
    let travel = (track.h - thumb_h).max(0.0);
    let t = if max_scroll > 0.0 {
        (scroll / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let thumb = Rect::new(track.x, track.y + t * travel, track.w, thumb_h);
    Some(SettingsScrollbarGeom {
        track,
        thumb,
        max_scroll,
        travel,
    })
}

/// Map pointer Y to scroll using grab offset from the thumb's top edge.
/// `None` when the thumb cannot travel (degenerate track).
pub(crate) fn settings_scroll_from_pointer_y(
    geom: &SettingsScrollbarGeom,
    py: f32,
    grab_offset_y: f32,
) -> Option<f32> {
    if geom.travel <= 0.0 || geom.max_scroll <= 0.0 {
        return None;
    }
    let thumb_top = py - grab_offset_y;
    let t = ((thumb_top - geom.track.y) / geom.travel).clamp(0.0, 1.0);
    Some(t * geom.max_scroll)
}

pub(super) fn step1_content_rect(shell: Rect) -> Rect {
    let p = STEP1_SHELL_PAD;
    Rect::new(
        shell.x + p,
        shell.y + p,
        (shell.w - 2.0 * p).max(1.0),
        (shell.h - 2.0 * p).max(1.0),
    )
}
