//! Pure layout metrics, scroll content height, and recent-row windowing for Step1 picker (s-977).
//!
//! Guarantees: deterministic from `DashState` and layout constants; zero allocation in height /
//! viewport / slot-base queries.

use super::super::super::*;
use crate::system_ui::dash::metrics::{SETTINGS_SCROLLBAR_MARGIN, SETTINGS_SCROLLBAR_W};

/// Number of `OperatorRecentConnect*` / `OperatorRecentDelete*` WidgetId slots.
pub(crate) const STEP1_RECENT_WINDOW_SLOTS: usize = 8;

/// Fixed top header height inside `step1_content_rect` (brand + title/back + subtitle/warning).
pub(super) const STEP1_HEADER_H: f32 = 104.0;

/// Width below which picker rows stack vertically and Advanced uses 1×4 instead of 2×2.
pub(super) const STEP1_NARROW_BREAKPOINT: f32 = 540.0;

/// Horizontal space reserved on the right edge when the Step1 scrollbar is visible.
pub(super) const STEP1_SCROLLBAR_RESERVE: f32 =
    SETTINGS_SCROLLBAR_W + SETTINGS_SCROLLBAR_MARGIN + 4.0;

/// Vertical gap between top-level sections inside the Step1 scroll body (`Theme::DEFAULT.space[2]`).
pub(super) const STEP1_SECTION_GAP: f32 = 8.0;

/// Scrollable body viewport inside the Step1 floating shell.
pub(crate) fn step1_scroll_viewport_rect(state: &DashState) -> Rect {
    let shell = step1_float_shell_rect(state);
    let body = step1_content_rect(shell);
    let header_h = STEP1_HEADER_H.min((body.h - 48.0).max(0.0));
    Rect::new(
        body.x,
        body.y + header_h,
        body.w,
        (body.h - header_h).max(48.0),
    )
}

#[inline]
pub(super) fn step1_is_narrow(list_w: f32) -> bool {
    list_w < STEP1_NARROW_BREAKPOINT
}

/// Fixed height of the mismatch banner container (matches painted container in `view.rs`).
#[inline]
pub(super) fn mismatch_card_height() -> f32 {
    76.0
}

/// Height of the mismatch banner when active, including trailing gap.
fn mismatch_block_h(state: &DashState) -> f32 {
    if matches!(
        state.connection.home_affiliation,
        crate::api::auth::AffiliationState::OperatorMismatch { .. }
    ) {
        mismatch_card_height() + STEP1_SECTION_GAP
    } else {
        0.0
    }
}

/// Fixed height of the connection-status banner container (s-993).
#[inline]
pub(super) fn status_card_height(can_retry: bool) -> f32 {
    if can_retry {
        126.0
    } else {
        86.0
    }
}

/// Height of the connection-status banner when active, including trailing gap.
fn connection_status_block_h(state: &DashState) -> f32 {
    if super::status::banner_is_visible(state) {
        status_card_height(state.connection.connection_status.can_retry()) + STEP1_SECTION_GAP
    } else {
        0.0
    }
}

/// Height of one recent profile card without a status chip (must stay >= painted card height).
#[inline]
pub(super) fn recent_row_height(narrow: bool) -> f32 {
    if narrow {
        100.0
    } else {
        64.0
    }
}

/// Extra height added by the single selected recent profile row when it displays a status chip.
fn selected_recent_chip_extra_h(state: &DashState) -> f32 {
    if state.connection.operator != OperatorKind::Custom {
        return 0.0;
    }
    let has_chip = state.connection.connection_profiles.iter().any(|p| {
        let selected = state.connection.custom_auth_url == p.auth_url
            && state.connection.custom_world_url == p.world_url
            && state.connection.custom_assets_url == p.assets_url
            && state.connection.custom_zenoh_connect == p.zenoh_connect;
        super::status::recent_row_has_status_chip(state, p, selected)
    });
    if has_chip {
        24.0
    } else {
        0.0
    }
}

/// Height of the preset (`FRICK public`) card.
#[inline]
pub(super) fn preset_row_height(narrow: bool, has_status: bool) -> f32 {
    match (narrow, has_status) {
        (true, true) => 122.0,
        (true, false) => 96.0,
        (false, true) => 74.0,
        (false, false) => 48.0,
    }
}

/// Y offset of the first recent profile card inside the scroll body.
fn recent_list_top_y(state: &DashState, narrow: bool) -> f32 {
    let preset_has_chip = super::status::preset_has_status_chip(state);
    let mut y = mismatch_block_h(state) + connection_status_block_h(state);
    // "Connections" section label (~16) + gap(4) + FRICK public card + section gap(8)
    y += 16.0 + 4.0 + preset_row_height(narrow, preset_has_chip) + STEP1_SECTION_GAP;
    // "Recent" section label (~16) + gap(8)
    y += 16.0 + STEP1_SECTION_GAP;
    y
}

fn direct_block_h(state: &DashState, narrow: bool) -> f32 {
    if !state.connection.custom_direct_open {
        return 48.0;
    }
    let base = if narrow { 132.0 } else { 92.0 };
    if state.connection.custom_advanced_open {
        let adv = if narrow { 128.0 } else { 68.0 };
        base + adv
    } else {
        base
    }
}

fn content_height_for_width(state: &DashState, list_w: f32) -> f32 {
    let narrow = step1_is_narrow(list_w);
    let preset_has_chip = super::status::preset_has_status_chip(state);
    let mut h = mismatch_block_h(state) + connection_status_block_h(state);
    // Connections heading + FRICK public preset
    h += 16.0 + 4.0 + preset_row_height(narrow, preset_has_chip) + STEP1_SECTION_GAP;

    let recent_n = state.connection.connection_profiles.len();
    if recent_n > 0 {
        let row_h = recent_row_height(narrow);
        h += 16.0 + STEP1_SECTION_GAP;
        h += recent_n as f32 * row_h + (recent_n.saturating_sub(1) as f32) * STEP1_SECTION_GAP;
        h += selected_recent_chip_extra_h(state);
        h += STEP1_SECTION_GAP;
    }

    h += direct_block_h(state, narrow);
    // Bottom breathing room so the final control never hugs the clip edge.
    h + 16.0
}

/// Effective list width inside the Step1 scroll viewport (shrinks when scrollbar is active).
pub(super) fn step1_scroll_list_width(state: &DashState) -> (f32, f32) {
    let viewport = step1_scroll_viewport_rect(state);
    let h_full = content_height_for_width(state, viewport.w);
    if h_full > viewport.h + 1.0 {
        let list_w = (viewport.w - STEP1_SCROLLBAR_RESERVE).max(120.0);
        let h_narrowed = content_height_for_width(state, list_w);
        (list_w, h_narrowed)
    } else {
        (viewport.w, h_full)
    }
}

/// Total scrollable content height of the Step1 connection picker body.
pub(crate) fn step1_scroll_content_height(state: &DashState) -> f32 {
    step1_scroll_list_width(state).1
}

/// Base profile index mapped to `OperatorRecentConnect0` / `OperatorRecentDelete0` for the
/// current scroll offset. Guarantees all stored profiles (up to `RECENT_PROFILE_STORE_CAP`)
/// become reachable by scrolling without adding 32 WidgetId variants.
pub(crate) fn step1_recent_slot_base(state: &DashState) -> usize {
    let len = state.connection.connection_profiles.len();
    if len <= STEP1_RECENT_WINDOW_SLOTS {
        return 0;
    }
    let (list_w, content_h) = step1_scroll_list_width(state);
    let viewport = step1_scroll_viewport_rect(state);
    let max_scroll = (content_h - viewport.h).max(0.0);
    let scroll = state.step1_scroll.clamp(0.0, max_scroll);
    let narrow = step1_is_narrow(list_w);
    let top_y = recent_list_top_y(state, narrow);
    if scroll <= top_y {
        return 0;
    }
    let stride = recent_row_height(narrow) + STEP1_SECTION_GAP;
    let first_visible = ((scroll - top_y) / stride).floor() as usize;
    first_visible.min(len.saturating_sub(STEP1_RECENT_WINDOW_SLOTS))
}

/// Truncate long hostnames / display names with ASCII `"..."` so labels stay inside their card
/// column and never collide with trailing buttons.
pub(super) fn truncate_display_text(text: &str, max_chars: usize) -> String {
    let cap = max_chars.max(8);
    let count = text.chars().count();
    if count <= cap {
        return text.to_string();
    }
    let keep = cap.saturating_sub(3);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str("...");
    out
}
