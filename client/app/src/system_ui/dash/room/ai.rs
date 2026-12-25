//! Room → AI sub-tab (Optional Profile · s-998 / s-1001, `ai-experimental` feature only).
//!
//! # Guarantees
//! - Compiled only under `#[cfg(feature = "ai-experimental")]` (omitted from standard builds).
//! - Renders the pre-send confirmation preview strictly from `state.ai_summary.preview_lines`
//!   (derived from the same frozen `PendingConfirmationSnapshot` that is transmitted).
//! - Strictly separates local observed facts (`local_fact_lines`) from the verified
//!   read-only model-selected explanation (`response_title` / `response_lines`).
//!
//! # Non-guarantees
//! - Free-form text input, voice prompts, or world editing controls.

use super::super::*;

const LINE_H: f32 = 20.0;
const BTN_H: f32 = 34.0;
const GAP: f32 = 8.0;

pub(super) fn ai_content_height(state: &DashState, _cw: f32) -> f32 {
    let mut h = 24.0 + BTN_H + GAP + 26.0 + BTN_H + GAP + 22.0 + BTN_H + GAP;
    if !state.ai_summary.preview_lines.is_empty() {
        h += 24.0 + (state.ai_summary.preview_lines.len() as f32) * LINE_H + GAP + BTN_H + GAP;
    }
    if !state.ai_summary.box_row_preview_lines.is_empty() {
        h += 24.0
            + (state.ai_summary.box_row_preview_lines.len() as f32) * LINE_H
            + GAP
            + BTN_H
            + GAP;
    }
    if !state.ai_summary.box_row_outcome_text.is_empty() {
        h += LINE_H + GAP;
    }
    if !state.ai_summary.local_fact_lines.is_empty() {
        h += 24.0 + (state.ai_summary.local_fact_lines.len() as f32) * LINE_H + GAP;
    }
    if !state.ai_summary.response_title.is_empty() {
        h += 26.0 + (state.ai_summary.response_lines.len() as f32) * LINE_H + GAP;
    }
    h + 16.0
}

pub(super) fn build_room_ai_view(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
) {
    let mut y = cy0;
    view.push_label(
        Rect::new(cx, y, cw, 18.0),
        "Local AI Assistant (experimental, local preview only, default OFF)",
        TEXT,
        1.1,
    );
    y += 24.0;

    let toggle_label = if state.ai_summary.user_consent_on {
        "AI Assistance: ON (click to turn OFF & stop process)"
    } else {
        "AI Assistance: OFF (click to enable)"
    };
    let toggle_rect = Rect::new(cx, y, cw.min(360.0), BTN_H);
    let toggle_base = if state.ai_summary.user_consent_on {
        Color::rgba(0.20, 0.42, 0.30, 0.95)
    } else {
        BTN
    };
    view.push_rect(
        toggle_rect,
        state.interact(WidgetId::RoomAiToggleConsent, toggle_base),
    );
    view.push_label(
        Rect::new(
            toggle_rect.x + 10.0,
            toggle_rect.y + 8.0,
            (toggle_rect.w - 20.0).max(1.0),
            16.0,
        ),
        toggle_label,
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::RoomAiToggleConsent, toggle_rect);
    y += BTN_H + GAP;

    view.push_label(
        Rect::new(cx, y, cw, 20.0),
        &state.ai_summary.status_text,
        MUTED,
        1.0,
    );
    y += 26.0;

    let preview_rect = Rect::new(cx, y, cw.min(260.0), BTN_H);
    let preview_enabled = state.ai_summary.user_consent_on && !state.ai_summary.in_flight;
    let preview_base = if preview_enabled {
        state.interact(WidgetId::RoomAiPreview, BTN)
    } else {
        Color::rgba(0.18, 0.18, 0.22, 0.65)
    };
    view.push_rect(preview_rect, preview_base);
    view.push_label(
        Rect::new(
            preview_rect.x + 10.0,
            preview_rect.y + 8.0,
            (preview_rect.w - 20.0).max(1.0),
            16.0,
        ),
        "Preview selected box",
        if preview_enabled { TEXT } else { MUTED },
        1.0,
    );
    if preview_enabled {
        view.register_hit(WidgetId::RoomAiPreview, preview_rect);
    }
    y += BTN_H + GAP;

    view.push_label(
        Rect::new(cx, y, cw, 18.0),
        &state.ai_summary.box_row_anchor_label,
        MUTED,
        0.95,
    );
    y += 22.0;

    let half_w = ((cw - GAP) * 0.5).clamp(120.0, 220.0);
    let anchor_rect = Rect::new(cx, y, half_w, BTN_H);
    let anchor_base = if preview_enabled {
        state.interact(WidgetId::RoomAiSetBoxRowAnchor, BTN)
    } else {
        Color::rgba(0.18, 0.18, 0.22, 0.65)
    };
    view.push_rect(anchor_rect, anchor_base);
    view.push_label(
        Rect::new(
            anchor_rect.x + 10.0,
            anchor_rect.y + 8.0,
            (anchor_rect.w - 20.0).max(1.0),
            16.0,
        ),
        "Set anchor in front",
        if preview_enabled { TEXT } else { MUTED },
        1.0,
    );
    if preview_enabled {
        view.register_hit(WidgetId::RoomAiSetBoxRowAnchor, anchor_rect);
    }

    let box_row_rect = Rect::new(cx + half_w + GAP, y, half_w, BTN_H);
    let box_row_base = if preview_enabled {
        state.interact(WidgetId::RoomAiPreviewBoxRow, BTN)
    } else {
        Color::rgba(0.18, 0.18, 0.22, 0.65)
    };
    view.push_rect(box_row_rect, box_row_base);
    view.push_label(
        Rect::new(
            box_row_rect.x + 10.0,
            box_row_rect.y + 8.0,
            (box_row_rect.w - 20.0).max(1.0),
            16.0,
        ),
        "Propose 3 red boxes",
        if preview_enabled { TEXT } else { MUTED },
        1.0,
    );
    if preview_enabled {
        view.register_hit(WidgetId::RoomAiPreviewBoxRow, box_row_rect);
    }
    y += BTN_H + GAP;

    if !state.ai_summary.preview_lines.is_empty() {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Pre-send confirmation (exact payload):",
            TEXT,
            1.05,
        );
        y += 24.0;
        for line in &state.ai_summary.preview_lines {
            view.push_label(
                Rect::new(cx + 8.0, y, (cw - 8.0).max(1.0), 18.0),
                line,
                TEXT,
                1.0,
            );
            y += LINE_H;
        }
        y += GAP;

        let confirm_rect = Rect::new(cx, y, cw.min(280.0), BTN_H);
        let confirm_enabled = state.ai_summary.can_confirm_send;
        let confirm_base = if confirm_enabled {
            state.interact(
                WidgetId::RoomAiConfirmSend,
                Color::rgba(0.22, 0.36, 0.52, 0.95),
            )
        } else {
            Color::rgba(0.18, 0.18, 0.22, 0.65)
        };
        view.push_rect(confirm_rect, confirm_base);
        view.push_label(
            Rect::new(
                confirm_rect.x + 10.0,
                confirm_rect.y + 8.0,
                (confirm_rect.w - 20.0).max(1.0),
                16.0,
            ),
            "Confirm & ask Local AI (read-only)",
            if confirm_enabled { TEXT } else { MUTED },
            1.0,
        );
        if confirm_enabled {
            view.register_hit(WidgetId::RoomAiConfirmSend, confirm_rect);
        }
        y += BTN_H + GAP;
    }

    if !state.ai_summary.box_row_preview_lines.is_empty() {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Local 3-box row preview (not yet applied):",
            Color::rgba(0.95, 0.60, 0.55, 1.0),
            1.05,
        );
        y += 24.0;
        for line in &state.ai_summary.box_row_preview_lines {
            view.push_label(
                Rect::new(cx + 8.0, y, (cw - 8.0).max(1.0), 18.0),
                line,
                TEXT,
                1.0,
            );
            y += LINE_H;
        }
        y += GAP;

        let act_w = ((cw - GAP) * 0.5).clamp(130.0, 220.0);
        let discard_rect = Rect::new(cx, y, act_w, BTN_H);
        let discard_enabled = state.ai_summary.can_discard_box_row;
        let discard_base = if discard_enabled {
            state.interact(WidgetId::RoomAiDiscardBoxRow, BTN)
        } else {
            Color::rgba(0.18, 0.18, 0.22, 0.65)
        };
        view.push_rect(discard_rect, discard_base);
        view.push_label(
            Rect::new(
                discard_rect.x + 10.0,
                discard_rect.y + 8.0,
                (discard_rect.w - 20.0).max(1.0),
                16.0,
            ),
            "Discard preview",
            if discard_enabled { TEXT } else { MUTED },
            1.0,
        );
        if discard_enabled {
            view.register_hit(WidgetId::RoomAiDiscardBoxRow, discard_rect);
        }

        let approve_rect = Rect::new(cx + act_w + GAP, y, act_w, BTN_H);
        let approve_enabled = state.ai_summary.can_approve_box_row;
        let approve_base = if approve_enabled {
            state.interact(
                WidgetId::RoomAiApproveBoxRow,
                Color::rgba(0.24, 0.48, 0.30, 0.95),
            )
        } else {
            Color::rgba(0.18, 0.18, 0.22, 0.65)
        };
        view.push_rect(approve_rect, approve_base);
        view.push_label(
            Rect::new(
                approve_rect.x + 10.0,
                approve_rect.y + 8.0,
                (approve_rect.w - 20.0).max(1.0),
                16.0,
            ),
            "Approve & propose",
            if approve_enabled { TEXT } else { MUTED },
            1.0,
        );
        if approve_enabled {
            view.register_hit(WidgetId::RoomAiApproveBoxRow, approve_rect);
        }
        y += BTN_H + GAP;
    }

    if !state.ai_summary.box_row_outcome_text.is_empty() {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            &state.ai_summary.box_row_outcome_text,
            MUTED,
            0.95,
        );
        y += LINE_H + GAP;
    }

    if !state.ai_summary.local_fact_lines.is_empty() {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Observed facts (local client):",
            Color::rgba(0.65, 0.80, 0.95, 1.0),
            1.05,
        );
        y += 24.0;
        for line in &state.ai_summary.local_fact_lines {
            view.push_label(
                Rect::new(cx + 8.0, y, (cw - 8.0).max(1.0), 18.0),
                line,
                TEXT,
                1.0,
            );
            y += LINE_H;
        }
        y += GAP;
    }

    if !state.ai_summary.response_title.is_empty() {
        view.push_label(
            Rect::new(cx, y, cw, 20.0),
            &state.ai_summary.response_title,
            Color::rgba(0.55, 0.85, 0.55, 1.0),
            1.05,
        );
        y += 26.0;
        for line in &state.ai_summary.response_lines {
            view.push_label(
                Rect::new(cx + 8.0, y, (cw - 8.0).max(1.0), 18.0),
                line,
                TEXT,
                1.0,
            );
            y += LINE_H;
        }
    }
}
