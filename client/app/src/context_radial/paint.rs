//! Paint view builder for [`ContextRadialState`] (ring backdrop, item buttons, status, crosshair).

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

use super::state::{ContextRadialState, INNER_RATIO, OUTER_RATIO, RING_DIAMETER};

fn item_button_rect(idx: usize, n_items: usize, w: f32, h: f32) -> Rect {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let max_r = RING_DIAMETER * 0.5;
    let inner = max_r * INNER_RATIO;
    let outer = max_r * OUTER_RATIO;
    let n = n_items.max(1);
    let sector = std::f32::consts::TAU / n as f32;
    let mid = -std::f32::consts::FRAC_PI_2 + (idx as f32 + 0.5) * sector;
    let rr = (inner + outer) * 0.5;
    let bx = cx + mid.cos() * rr;
    let by = cy + mid.sin() * rr;
    let bw = 110.0;
    let bh = 44.0;
    Rect::new(bx - bw * 0.5, by - bh * 0.5, bw, bh)
}

/// Fill an [`AdaptedLayout`] with radial visuals centered in `state.canvas_*` (x0100).
pub fn build_context_view(out: &mut AdaptedLayout, state: &ContextRadialState) {
    let mut view = AdaptedViewBuilder::new(out);
    let w = state.canvas_w;
    let h = state.canvas_h;
    let cx = w * 0.5;
    let cy = h * 0.5;
    let max_r = RING_DIAMETER * 0.5;
    let inner = max_r * INNER_RATIO;
    let outer = max_r * OUTER_RATIO;

    // Dim backdrop disk (approx square).
    view.push_rect(
        Rect::new(cx - outer, cy - outer, outer * 2.0, outer * 2.0),
        Color::rgba(0.08, 0.09, 0.12, 0.85),
    );

    let n = state.items.len().max(1);
    for (i, item) in state.items.iter().enumerate() {
        let hovered = state.hover == Some(i);
        let color = if !item.enabled {
            Color::rgba(0.25, 0.25, 0.28, 0.9)
        } else if hovered {
            Color::rgba(0.25, 0.55, 0.85, 0.95)
        } else {
            Color::rgba(0.18, 0.32, 0.48, 0.95)
        };
        let rect = item_button_rect(i, n, w, h);
        view.push_rect(rect, color);
        view.push_label(
            Rect::new(rect.x + 8.0, rect.y + 10.0, rect.w - 16.0, rect.h - 12.0),
            item.label,
            Color::rgba(0.95, 0.95, 0.98, 1.0),
            2.0,
        );
    }

    view.push_rect(
        Rect::new(cx - inner, cy - inner, inner * 2.0, inner * 2.0),
        Color::rgba(0.35, 0.38, 0.45, 0.95),
    );

    if !state.status.is_empty() {
        view.push_label(
            Rect::new(24.0, h - 48.0, w - 48.0, 32.0),
            state.status.clone(),
            Color::rgba(0.9, 0.85, 0.6, 1.0),
            2.0,
        );
    }

    if let Some((px, py)) = state.pointer {
        push_pointer_cross(&mut view, px, py);
    }
}

/// Resonite-style crosshair (white arms + cyan tip) for look-capture / XR.
fn push_pointer_cross(view: &mut AdaptedViewBuilder<'_>, px: f32, py: f32) {
    let arm = 10.0;
    let thick = 3.0;
    let tip = 6.0;
    let white = Color::rgba(1.0, 1.0, 1.0, 0.95);
    let tip_c = Color::rgba(89.0 / 255.0, 217.0 / 255.0, 1.0, 1.0);
    view.push_rect(
        Rect::new(px - arm, py - thick * 0.5, arm * 2.0, thick),
        white,
    );
    view.push_rect(
        Rect::new(px - thick * 0.5, py - arm, thick, arm * 2.0),
        white,
    );
    view.push_rect(Rect::new(px - tip * 0.5, py - tip * 0.5, tip, tip), tip_c);
}
