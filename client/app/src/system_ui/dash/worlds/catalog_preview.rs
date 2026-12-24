//! Catalog row preview formatting, lazy thumbnail slot, and clipped paint helpers (s-991 / s-992).
//!
//! Guarantees:
//! - Renders optional `display_name` and `description` when present while falling back cleanly
//!   to `"{room_id} - {visibility}"` for older servers or missing/blank preview fields.
//! - Re-sanitizes preview strings (defense in depth against control/BiDi characters) and clamps
//!   displayed length to the row's width budget inside a per-row clip rect so long or control-laden
//!   values never overflow or overlap adjacent rows.
//! - Renders a ready catalog thumbnail (`ImageQuad`, `@binding(8)`) when `(room_id, thumbnail_uri)`
//!   is present in `state.room.worlds_thumbnail_uvs`, or a neutral placeholder otherwise, without
//!   ever blocking row hit registration or Join interaction.
//! - Exposes single-source row height/gap constants shared with layout metrics and scroll math.
//!
//! Non-guarantees:
//! - Network fetching or PNG decoding (see `api::assets_fetch` / `system_ui::catalog_thumbnails`);
//!   server-side visibility or age-rating enforcement.

use super::super::*;
use crate::api::world::{
    sanitize_catalog_preview_text, CATALOG_DESCRIPTION_MAX_CHARS, CATALOG_DISPLAY_NAME_MAX_CHARS,
};
use crate::system_ui::WorldsCatalogRow;

/// Participation catalog row height and vertical gap (shared with `scroll.rs`).
pub(in super::super) const PUBLIC_ROW_H: f32 = 48.0;
pub(in super::super) const PUBLIC_ROW_GAP: f32 = 4.0;

/// Organizing "My worlds" row height and vertical gap (shared with `metrics.rs`).
pub(in super::super) const ORGANIZING_ROW_H: f32 = 44.0;
pub(in super::super) const ORGANIZING_ROW_GAP: f32 = 4.0;

/// Formatted single- or two-line text for one catalog row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CatalogRowDisplay {
    pub title: String,
    pub subtitle: Option<String>,
}

/// Conservative width-based character budget for the primary title line.
pub(super) fn title_char_budget(row_w: f32) -> usize {
    (((row_w - 16.0).max(40.0)) / 7.5).floor().clamp(12.0, 72.0) as usize
}

/// Conservative width-based character budget for the secondary description/ID line.
pub(super) fn subtitle_char_budget(row_w: f32) -> usize {
    (((row_w - 16.0).max(40.0)) / 6.5)
        .floor()
        .clamp(16.0, 120.0) as usize
}

/// Format a catalog row's title and optional subtitle with control-char stripping and width clamping.
pub(super) fn format_catalog_row(
    row: &WorldsCatalogRow,
    max_title_chars: usize,
    max_sub_chars: usize,
) -> CatalogRowDisplay {
    let display_name =
        sanitize_catalog_preview_text(row.display_name.as_deref(), CATALOG_DISPLAY_NAME_MAX_CHARS);
    let description =
        sanitize_catalog_preview_text(row.description.as_deref(), CATALOG_DESCRIPTION_MAX_CHARS);

    let suffix = format!(" - {}", row.visibility);
    let suffix_chars = suffix.chars().count();

    let (title, subtitle) = match display_name {
        Some(name) => {
            let name_budget = max_title_chars.saturating_sub(suffix_chars).max(4);
            let fitted_name = sanitize_catalog_preview_text(Some(&name), name_budget)
                .unwrap_or_else(|| row.room_id.clone());
            let title = format!("{fitted_name}{suffix}");
            let sub = match description {
                Some(desc) => sanitize_catalog_preview_text(Some(&desc), max_sub_chars),
                None => {
                    let id_line = format!("ID: {}", row.room_id);
                    sanitize_catalog_preview_text(Some(&id_line), max_sub_chars)
                }
            };
            (title, sub)
        }
        None => {
            let raw_title = format!("{}{suffix}", row.room_id);
            let title = sanitize_catalog_preview_text(Some(&raw_title), max_title_chars)
                .unwrap_or(raw_title);
            let sub = description
                .as_deref()
                .and_then(|d| sanitize_catalog_preview_text(Some(d), max_sub_chars));
            (title, sub)
        }
    };

    CatalogRowDisplay { title, subtitle }
}

/// Paint one catalog row clipped strictly to `rect` with thumbnail slot and hit registration.
pub(super) fn paint_catalog_row(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    id: WidgetId,
    rect: Rect,
    row: &WorldsCatalogRow,
    selected: bool,
    title_scale: f32,
) {
    let base = if selected { ACCENT } else { BTN };
    view.push_rect(rect, state.interact(id, base));

    let thumb_size = (rect.h - 8.0).clamp(24.0, 40.0);
    let thumb_rect = Rect::new(
        rect.x + 6.0,
        rect.y + (rect.h - thumb_size) * 0.5,
        thumb_size,
        thumb_size,
    );
    let text_x = thumb_rect.x + thumb_rect.w + 8.0;
    let text_w = (rect.x + rect.w - text_x - 8.0).max(0.0);

    let ready_uv = row
        .thumbnail_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|uri| {
            state
                .room
                .worlds_thumbnail_uvs
                .get(&row.room_id)
                .filter(|(stored_uri, _)| stored_uri == uri)
                .map(|(_, uv)| *uv)
        });

    let display = format_catalog_row(
        row,
        title_char_budget(text_w + 16.0),
        subtitle_char_budget(text_w + 16.0),
    );

    view.with_clip(rect, |view| {
        if let Some(uv) = ready_uv {
            view.push_thumbnail(thumb_rect, uv);
        } else {
            // Neutral placeholder when thumbnail is absent, loading, failed, or rejected (s-992).
            view.push_rect(thumb_rect, Color::rgba(0.16, 0.18, 0.22, 1.0));
        }
        if let Some(sub) = display.subtitle.as_deref() {
            view.push_label(
                Rect::new(text_x, rect.y + 6.0, text_w, 16.0),
                display.title,
                TEXT,
                title_scale,
            );
            view.push_label(
                Rect::new(text_x, rect.y + 24.0, text_w, 14.0),
                sub,
                MUTED,
                0.9,
            );
        } else {
            let title_y = rect.y + (rect.h - 16.0).max(0.0) * 0.5;
            view.push_label(
                Rect::new(text_x, title_y, text_w, 16.0),
                display.title,
                TEXT,
                title_scale,
            );
        }
    });
    view.register_hit(id, rect);
}

/// Subtitle for the Home resume card: prefers `display_name (room_id)` when available, else `room_id`.
pub(super) fn format_resume_room_subtitle(state: &DashState, room_id: &str, text_w: f32) -> String {
    let budget = subtitle_char_budget(text_w + 16.0);
    let display_name = state
        .room
        .worlds_rooms
        .iter()
        .find(|row| row.room_id == room_id)
        .and_then(|row| {
            sanitize_catalog_preview_text(
                row.display_name.as_deref(),
                CATALOG_DISPLAY_NAME_MAX_CHARS,
            )
        });

    match display_name {
        Some(name) => {
            let id_suffix = format!(" ({room_id})");
            let name_budget = budget.saturating_sub(id_suffix.chars().count()).max(4);
            let fitted = sanitize_catalog_preview_text(Some(&name), name_budget)
                .unwrap_or_else(|| room_id.to_string());
            format!("{fitted}{id_suffix}")
        }
        None => sanitize_catalog_preview_text(Some(room_id), budget)
            .unwrap_or_else(|| room_id.to_string()),
    }
}
