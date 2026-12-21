//! G0 glass helpers — token SSoT is `alchemy_ui_core::Theme` (foundation F1 / x00f7).
//!
//! Guarantees: payload / inset / LOD2 WGSL sync helpers for Spatial Lens.
//! Non-guarantees: owning color/radius constants (those live in ui-core Theme);
//! backdrop blur / scene sampling for frost (foundation §3.1 — smoke + SDF + glow only).

#![forbid(unsafe_code)]

use alchemy_ui_core::{legacy, Color};

use super::prim::rounded_box_payload;

/// Linear RGBA alias — same type as ui-core [`Color`].
pub type GlassColor = Color;

// --- Role tokens (re-export Theme SSoT; names kept for extract / dash call sites) ---

pub use legacy::{
    ACCENT, CARD_BORDER_T, CARD_FILL, CARD_RADIUS, CHROME_FILL, CONTROL_BORDER_T, CONTROL_CLOSE,
    CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, CONTROL_RADIUS, DANGER, FIELD_FOCUS, FIELD_IDLE,
    FIELD_SELECT, LOD2_SHELL, MUTED, ROW_SELECT, SHELL_BORDER, SHELL_BORDER_T, SHELL_FILL,
    SHELL_GLOW_ACTIVE, SHELL_GLOW_IDLE, SHELL_GLOW_PAD_SCALE, SHELL_RADIUS, SUCCESS, TAB_ON, TEXT,
};

// Theme SSoT keep-alive: dash Close chrome retired (x0140) but token stays public.
#[cfg(not(test))]
const _: GlassColor = CONTROL_CLOSE;
// Tab-on fill now comes from Theme in UiBuilder chrome; keep re-export live for extract.
#[cfg(not(test))]
const _: GlassColor = TAB_ON;
// Success badge tone (ui-core Theme); keep re-export live for extract / glass sync.
#[cfg(not(test))]
const _: GlassColor = SUCCESS;

#[inline]
pub fn shell_glow(active: bool) -> f32 {
    if active {
        SHELL_GLOW_ACTIVE
    } else {
        SHELL_GLOW_IDLE
    }
}

/// Soft-edge reach in px — same as WGSL `glow_w = border_t + SCALE * glow`.
#[inline]
pub fn shell_glow_extent(glow: f32) -> f32 {
    if glow > 0.0 {
        SHELL_BORDER_T + SHELL_GLOW_PAD_SCALE * glow
    } else {
        0.0
    }
}

/// Board inset pad: always sized for **active** glow so hover does not jump the shell rect.
#[inline]
pub fn shell_board_inset_pad() -> f32 {
    shell_glow_extent(SHELL_GLOW_ACTIVE)
}

/// Shell fill rect inset so outer soft glow stays inside the panel clip (board UV).
#[inline]
pub fn shell_rect_inset(width_px: f32, height_px: f32) -> [f32; 4] {
    let pad = shell_board_inset_pad();
    let w = (width_px - 2.0 * pad).max(1.0);
    let h = (height_px - 2.0 * pad).max(1.0);
    [pad, pad, w, h]
}

/// Exact WGSL **statement** that computes soft-edge reach (not a comment).
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "synced to instanced_prim via gpu tests")
)]
pub fn shell_glow_extent_wgsl_stmt() -> String {
    format!(
        "let glow_w = select(0.0, border_t + {:.1} * glow, glow > 0.0);",
        SHELL_GLOW_PAD_SCALE
    )
}

#[inline]
pub fn shell_payload(active: bool) -> [u32; 4] {
    rounded_box_payload(SHELL_RADIUS, SHELL_BORDER_T, shell_glow(active))
}

#[inline]
pub fn card_payload() -> [u32; 4] {
    rounded_box_payload(CARD_RADIUS, CARD_BORDER_T, 0.0)
}

/// Step1 selected card: same radius, thicker border for VR / small sizes (x0130).
#[inline]
pub fn card_selected_payload() -> [u32; 4] {
    rounded_box_payload(CARD_RADIUS, CARD_BORDER_T * 2.0, 0.0)
}

#[inline]
pub fn control_payload() -> [u32; 4] {
    rounded_box_payload(CONTROL_RADIUS, CONTROL_BORDER_T, 0.0)
}

/// Step1 selection **edge** (cyan). Not Theme `ROW_SELECT` fill (Hierarchy row wash).
/// feel §4.4 content overlay; Theme SSoT for select-edge is a later unify (x0130).
pub const SELECT_RING: GlassColor = GlassColor::new(0.45, 0.85, 0.95, 1.0);

#[inline]
pub fn select_ring_border_packed() -> u32 {
    SELECT_RING.packed()
}

/// Exact `vec4(...)` fragment expected in `instanced_prim.wgsl` for LOD2.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "synced to instanced_prim via gpu tests")
)]
pub fn lod2_wgsl_vec4_literal() -> String {
    let c = LOD2_SHELL.rgba;
    format!("vec4({:.2}, {:.2}, {:.2}, {:.2})", c[0], c[1], c[2], c[3])
}

#[cfg(test)]
mod tests {
    use super::super::prim::pack_rgba8;
    use super::*;

    const ALL_TOKENS: &[GlassColor] = &[
        SHELL_FILL,
        SHELL_BORDER,
        CHROME_FILL,
        CARD_FILL,
        CONTROL_IDLE,
        CONTROL_HOT,
        CONTROL_CLOSE,
        CONTROL_DANGER,
        TAB_ON,
        ROW_SELECT,
        FIELD_IDLE,
        FIELD_FOCUS,
        FIELD_SELECT,
        ACCENT,
        SUCCESS,
        DANGER,
        TEXT,
        MUTED,
        LOD2_SHELL,
    ];

    #[test]
    fn shell_fill_alpha_near_092() {
        assert!((SHELL_FILL.rgba[3] - 0.92).abs() < 0.001);
        assert_eq!(SHELL_FILL.packed(), pack_rgba8(15, 18, 23, 235));
    }

    #[test]
    fn packed_matches_rgba_for_all_tokens() {
        for c in ALL_TOKENS {
            let expected = pack_rgba8(
                (c.rgba[0] * 255.0).round() as u8,
                (c.rgba[1] * 255.0).round() as u8,
                (c.rgba[2] * 255.0).round() as u8,
                (c.rgba[3] * 255.0).round() as u8,
            );
            assert_eq!(c.packed(), expected, "rgba={:?}", c.rgba);
        }
    }

    #[test]
    fn accent_is_mock_teal() {
        // x0133 Theme SSoT ≈ #4FD1C5; must stay distinct from SELECT_RING cyan edge.
        assert_eq!(ACCENT.rgba, [0.31, 0.82, 0.77, 1.0]);
        assert_eq!(ACCENT.packed(), pack_rgba8(79, 209, 196, 255));
        assert_ne!(ACCENT.packed(), SELECT_RING.packed());
    }

    #[test]
    fn field_select_washes_accent_rgb() {
        // x0134: select-all soft fill shares Accent RGB, lower α — not CTA opaque.
        assert_eq!(
            FIELD_SELECT.rgba,
            [ACCENT.rgba[0], ACCENT.rgba[1], ACCENT.rgba[2], 0.38]
        );
        assert_ne!(FIELD_SELECT.packed(), ACCENT.packed());
    }

    #[test]
    fn select_ring_border_derives_from_select_ring() {
        assert_eq!(select_ring_border_packed(), SELECT_RING.packed());
        assert_ne!(
            card_selected_payload(),
            card_payload(),
            "selected border_t is thicker"
        );
        assert_eq!(
            card_selected_payload()[0],
            card_payload()[0],
            "selected keeps card radius word"
        );
    }

    #[test]
    fn shell_payload_active_uses_higher_glow() {
        let idle = shell_payload(false);
        let active = shell_payload(true);
        assert_eq!(idle[0], SHELL_RADIUS.to_bits());
        assert_eq!(idle[1], SHELL_BORDER_T.to_bits());
        assert_eq!(idle[2], SHELL_GLOW_IDLE.to_bits());
        assert_eq!(idle[3], 0);
        assert_eq!(active[2], SHELL_GLOW_ACTIVE.to_bits());
    }

    #[test]
    fn shell_glow_extent_includes_border_t() {
        let glow = SHELL_GLOW_ACTIVE;
        let extent = shell_glow_extent(glow);
        assert!((extent - (SHELL_BORDER_T + SHELL_GLOW_PAD_SCALE * glow)).abs() < 1e-5);
        assert!(extent > SHELL_GLOW_PAD_SCALE * glow);
    }

    #[test]
    fn shell_rect_inset_stable_and_covers_active_extent() {
        let pad = shell_board_inset_pad();
        let rect = shell_rect_inset(420.0, 520.0);
        assert!((rect[0] - pad).abs() < 1e-5);
        assert!((rect[1] - pad).abs() < 1e-5);
        assert!((rect[0] + rect[2] + pad - 420.0).abs() < 1e-3);
        assert!((rect[1] + rect[3] + pad - 520.0).abs() < 1e-3);
        assert_eq!(
            shell_glow_extent_wgsl_stmt(),
            "let glow_w = select(0.0, border_t + 6.0 * glow, glow > 0.0);"
        );
    }

    #[test]
    fn lod2_matches_shell_rgb() {
        assert_eq!(LOD2_SHELL.rgba[0], SHELL_FILL.rgba[0]);
        assert_eq!(LOD2_SHELL.rgba[1], SHELL_FILL.rgba[1]);
        assert_eq!(LOD2_SHELL.rgba[2], SHELL_FILL.rgba[2]);
        const { assert!(LOD2_SHELL.rgba[3] < SHELL_FILL.rgba[3]) };
        assert_eq!(lod2_wgsl_vec4_literal(), "vec4(0.06, 0.07, 0.09, 0.85)");
    }

    #[test]
    fn shell_radius_follows_theme_xl() {
        assert!((SHELL_RADIUS - 12.0).abs() < 1e-5);
    }
}
