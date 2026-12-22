//! Pure layout metrics for Dash page overlays (no paint).
//!
//! Guarantees: deterministic from DashState / constants; no I/O.

use super::*;

/// Settings left-pane rail width and horizontal gap to the content board.
pub(super) const SETTINGS_LEFT_W: f32 = 200.0;
pub(super) const SETTINGS_PANE_GAP: f32 = 12.0;
/// Readable maximum width for centered Dash page bodies on ultrawide viewports (s-979).
pub(crate) const PAGE_BODY_MAX_W: f32 = 1200.0;
/// Shared narrow-layout breakpoint matching `alchemy_ui_core::Breakpoint::Base` (s-979).
pub(crate) const NARROW_BREAKPOINT_W: f32 = 640.0;
/// Narrow Settings detail view top header height (Back button + active category title · s-979).
pub(crate) const SETTINGS_NARROW_HEADER_H: f32 = 44.0;

/// True when a Dash page board uses single-column / back-header narrow presentation (s-979).
#[inline]
pub(crate) fn is_narrow_panel(width: f32) -> bool {
    width < NARROW_BREAKPOINT_W
}

/// True when Settings switches from 2-pane rail+detail to 1-pane list↔detail with Back (s-979).
#[inline]
pub(crate) fn settings_is_narrow(panel: Rect) -> bool {
    is_narrow_panel(panel.w)
}

/// Content height for the narrow Settings category list view (s-979).
pub(crate) fn settings_list_content_height() -> f32 {
    // top pad(16) + heading(32) + 8 categories * (34 + 6) + bottom pad(16)
    16.0 + 32.0 + (SettingsCategory::ALL.len() as f32) * 40.0 + 16.0
}

/// Split Settings panel into `(left_rail, right_content)`.
pub(crate) fn settings_split_rects(panel: Rect) -> (Rect, Rect) {
    let left_w = SETTINGS_LEFT_W.min((panel.w * 0.30).max(120.0));
    let left = Rect::new(panel.x, panel.y, left_w, panel.h);
    let right_x = panel.x + left_w + SETTINGS_PANE_GAP;
    let right_w = (panel.w - left_w - SETTINGS_PANE_GAP).max(1.0);
    let right = Rect::new(right_x, panel.y, right_w, panel.h);
    (left, right)
}

/// Active scrollable content rect for Settings across wide 2-pane and narrow 1-pane modes (s-979).
pub(crate) fn settings_active_scroll_rect(state: &DashState) -> Rect {
    let panel = page_body_rect(state);
    if settings_is_narrow(panel) {
        if state.settings_narrow_detail {
            let h = (panel.h - SETTINGS_NARROW_HEADER_H).max(1.0);
            Rect::new(panel.x, panel.y + SETTINGS_NARROW_HEADER_H, panel.w, h)
        } else {
            panel
        }
    } else {
        settings_split_rects(panel).1
    }
}

/// Settings Laser layout (single SSoT for rebuild + content height - x00ee).
/// Offset from Laser section top to first float row (title + hint + ShowInDesktop + gap).
pub(super) const SETTINGS_LASER_ROWS_TOP: f32 = 80.0;
pub(super) const SETTINGS_LASER_ROW_H: f32 = 54.0;
pub(super) const SETTINGS_LASER_PAD_AFTER: f32 = 12.0;

/// Settings Connection profile block (x0129).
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

/// Height of Connection profile section from its local y=0 (title → edit → pad).
/// Keep in sync with [`super::settings::build_settings_view`] Connection profile offsets.
pub(super) fn settings_connection_profile_block_h(state: &DashState) -> f32 {
    let recent_n = state
        .connection
        .connection_profiles
        .len()
        .min(crate::prefs::operator::RECENT_PROFILE_UI_SLOTS) as f32;
    // title(+26) + hint(+36) + Current(+22) + name(+20) + summary(+36) + Switch(+20)
    let before_rows = 26.0 + 36.0 + 22.0 + 20.0 + 36.0 + 20.0;
    let frick = SETTINGS_CONN_SWITCH_ROW_H + SETTINGS_CONN_SWITCH_GAP;
    let recent = recent_n * (SETTINGS_CONN_SWITCH_ROW_H + SETTINGS_CONN_SWITCH_GAP);
    let edit_header = 24.0;
    let edit_body = if state.connection.custom_advanced_open {
        let manual_note = if state.connection.custom_endpoints_manual {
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

/// Organizing body content height (from body top). Keep in sync with
/// [`build_main_hub_organizing_view`] offsets (My worlds header + list/state card + Host + Create).
pub(super) fn organizing_content_height(state: &DashState) -> f32 {
    let row_h = super::worlds::ORGANIZING_ROW_H;
    let gap = super::worlds::ORGANIZING_ROW_GAP;
    let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
    let list_h = if super::worlds::organizing_shows_rows(state) {
        let shown = state.room.worlds_rooms.len().min(visible).max(1);
        8.0 + shown as f32 * (row_h + gap) + 4.0
    } else {
        super::worlds::ORGANIZING_STATE_CARD_H
    };
    if matches!(
        state.room.worlds_catalog_state,
        crate::system_ui::WorldsCatalogState::AuthExpired
    ) {
        return 28.0 + list_h + 12.0;
    }
    // My worlds header (28), list/state card, list->Host gap (8), Host row (48), Create (44), bottom pad (12).
    28.0 + list_h + 8.0 + 48.0 + 44.0 + 12.0
}

/// Local content height for the active Settings category (from content board top).
pub(super) fn settings_content_height(state: &DashState) -> f32 {
    let panel = page_body_rect(state);
    if settings_is_narrow(panel) && !state.settings_narrow_detail {
        return settings_list_content_height();
    }
    const TOP_PAD: f32 = 16.0;
    match state.settings_category {
        // Last row: hotswitch toggle at y0+168, 40px tall; y0 already includes TOP_PAD.
        SettingsCategory::Locomotion => TOP_PAD + 168.0 + 40.0 + 16.0,
        SettingsCategory::Interface => TOP_PAD + super::settings::SETTINGS_INTERFACE_H + 16.0,
        SettingsCategory::Laser => TOP_PAD + settings_laser_block_h() + 12.0,
        SettingsCategory::Voice => TOP_PAD + settings_voice_h(state) + 16.0,
        SettingsCategory::Connection => TOP_PAD + settings_connection_profile_block_h(state) + 12.0,
        SettingsCategory::ServerOperator => {
            let status_h =
                if state.session_shell_active() && !state.connection.home_status.is_empty() {
                    36.0
                } else {
                    0.0
                };
            TOP_PAD + 68.0 + 40.0 + status_h + 24.0
        }
        SettingsCategory::Safety => TOP_PAD + SETTINGS_SAFETY_H + 16.0,
        SettingsCategory::Debug => {
            let content_w =
                (settings_active_scroll_rect(state).w - SETTINGS_SCROLLBAR_GUTTER).max(0.0);
            let row_w = (content_w - 48.0).max(0.0);
            let stacked_extra = if row_w < 356.0 { 48.0 } else { 0.0 };
            // Advanced room (title/hint/field/buttons/status) + pad.
            TOP_PAD + 108.0 + 48.0 + stacked_extra + 18.0 + 16.0
        }
    }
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
    let float = state.connection.shell.float_chrome_bars();
    let top_gap = if float {
        CHROME_EDGE + TOP_H + CHROME_STACK_GAP
    } else {
        TOP_H + 24.0
    };
    let bot_gap = if !state.connection.shell.shows_bottom_tabs() {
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
    // Float shells cap readable width on ultrawide viewports and stay centered (s-979).
    let (cx, cw) = if float {
        let cw = (w - 2.0 * CHROME_EDGE).clamp(1.0, PAGE_BODY_MAX_W);
        let cx = ((w - cw) * 0.5).max(CHROME_EDGE);
        (cx, cw)
    } else {
        (w * 0.12, w * 0.76)
    };
    Rect::new(cx, cy0, cw, ch)
}

/// Outer floating glass board for Step1 / Federation stub (x0135 · widened x0138 · responsive s-977).
/// Width is bounded to a readable maximum (960dp) and centered on ultrawide viewports.
pub(super) fn step1_float_shell_rect(state: &DashState) -> Rect {
    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    let pw = (w - 2.0 * CHROME_EDGE).clamp(1.0, 960.0);
    let top_gap = CHROME_EDGE + TOP_H + CHROME_STACK_GAP;
    let bot_gap = if state.connection.shell.shows_bottom_tabs() {
        CHROME_EDGE + BOTTOM_H + CHROME_STACK_GAP
    } else {
        28.0
    };
    let avail = (h - top_gap - bot_gap).max(80.0);
    let ph = avail.min(640.0).max(avail.min(300.0));
    let px = ((w - pw) * 0.5).max(CHROME_EDGE);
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
/// Right gutter reserved whenever a scrollbar is shown so controls never sit under the thumb.
pub(crate) const SETTINGS_SCROLLBAR_GUTTER: f32 =
    SETTINGS_SCROLLBAR_W + SETTINGS_SCROLLBAR_MARGIN * 2.0;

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

/// Responsive layout rectangles for the primary Welcome screen (s-976).
///
/// Guarantees:
/// - Below `640dp` (`Breakpoint::Base`), places `garden` on top and `card` below.
/// - At or above `640dp`, places `card` on the left (bounded max width) and `garden` on the right.
/// - `utility_bar`, `card`, and `garden` never overlap and stay inside `[0, canvas_w] × [0, canvas_h]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WelcomeLayout {
    /// Compact top-right utility bar area (locale toggle + Exit).
    pub utility_bar: Rect,
    /// Welcome card shell rect (brand, primary CTA, connection info, secondary button, warnings).
    pub card: Rect,
    /// Unobstructed garden interactive region (top on narrow <640dp, right on wide >=640dp).
    pub garden: Rect,
    /// True when stacked vertically (`canvas_w < 640.0`).
    pub narrow: bool,
}

/// Compute responsive Welcome layout rectangles for any logical canvas size (dp).
pub(crate) fn welcome_layout_rects(canvas_w: f32, canvas_h: f32) -> WelcomeLayout {
    use alchemy_ui_core::Breakpoint;

    let w = canvas_w.max(1.0);
    let h = canvas_h.max(1.0);
    let edge = CHROME_EDGE.min(w * 0.25).min(h * 0.25);
    let inner_w = (w - 2.0 * edge).max(0.0);
    let utility_h = 36.0_f32.min((h - 2.0 * edge).max(0.0));
    let utility_w = 248.0_f32.min(inner_w);
    let utility_bar = Rect::new((w - edge - utility_w).max(edge), edge, utility_w, utility_h);

    let top_y = (edge + utility_h + 8.0).min(h - edge);
    let avail_h = (h - top_y - edge).max(0.0);
    let gap = 16.0_f32.min(avail_h * 0.25);
    let narrow = Breakpoint::from_width(w) == Breakpoint::Base;

    if narrow {
        let card_w = inner_w.min(460.0);
        let card_x = ((w - card_w) * 0.5).max(edge);
        let card_h = (avail_h * 0.56).clamp(260.0, 380.0).min(avail_h);
        let garden_h = (avail_h - card_h - gap).max(0.0);
        let garden = Rect::new(edge, top_y, inner_w, garden_h);
        let card = Rect::new(card_x, (h - edge - card_h).max(top_y), card_w, card_h);
        WelcomeLayout {
            utility_bar,
            card,
            garden,
            narrow: true,
        }
    } else {
        let card_w = (inner_w * 0.44).clamp(320.0, 440.0).min(inner_w);
        let card_h = avail_h.min(440.0);
        let card_y = top_y + (avail_h - card_h) * 0.5;
        let card = Rect::new(edge, card_y, card_w, card_h);
        let h_gap = 16.0_f32.min((inner_w - card_w).max(0.0));
        let garden_x = (card.x + card.w + h_gap).min(w - edge);
        let garden_w = (w - edge - garden_x).max(0.0);
        let garden = Rect::new(garden_x, top_y, garden_w, avail_h);
        WelcomeLayout {
            utility_bar,
            card,
            garden,
            narrow: false,
        }
    }
}
