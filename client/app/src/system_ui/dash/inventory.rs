//! Inventory page view with responsive action bar and scrollable Drive / Scene lists (s-979).

use super::metrics::{settings_scrollbar_geom, SETTINGS_SCROLLBAR_GUTTER};
use super::*;

const INVENTORY_ROW_IDS: [WidgetId; 8] = [
    WidgetId::InventoryRow0,
    WidgetId::InventoryRow1,
    WidgetId::InventoryRow2,
    WidgetId::InventoryRow3,
    WidgetId::InventoryRow4,
    WidgetId::InventoryRow5,
    WidgetId::InventoryRow6,
    WidgetId::InventoryRow7,
];

const SCENE_MESH_ROW_IDS: [WidgetId; 4] = [
    WidgetId::SceneMeshRow0,
    WidgetId::SceneMeshRow1,
    WidgetId::SceneMeshRow2,
    WidgetId::SceneMeshRow3,
];

const INV_PAD: f32 = 16.0;
const INV_ROW_H: f32 = 26.0;
const INV_ROW_STEP: f32 = INV_ROW_H + 3.0;

fn inventory_header_height(inner_w: f32) -> f32 {
    // Title(24) + status(22) + action buttons (1 row = 42, or 2x2 = 84) + gap(8).
    let btn_block_h = if inner_w >= 412.0 { 42.0 } else { 84.0 };
    12.0 + 24.0 + 22.0 + btn_block_h + 6.0
}

/// Scrollable list viewport inside the Inventory board (s-979).
pub(crate) fn inventory_scroll_viewport_rect(state: &DashState) -> Rect {
    let body = page_body_rect(state);
    let inner_w = (body.w - INV_PAD * 2.0).max(1.0);
    let header_h = inventory_header_height(inner_w);
    let y = body.y + header_h;
    let h = (body.y + body.h - INV_PAD - y).max(40.0);
    Rect::new(body.x + INV_PAD, y, inner_w, h)
}

/// Content height for Drive + Scene meshes lists (matches paint · s-979).
pub(crate) fn inventory_scroll_content_height(state: &DashState) -> f32 {
    let drive_n = state.inventory_nodes.len().min(INVENTORY_ROW_IDS.len()) as f32;
    let scene_n = state.scene_meshes.len().min(SCENE_MESH_ROW_IDS.len()) as f32;
    // Drive header(16) + drive rows + gap(8) + Scene header(16) + scene rows + bottom pad(12).
    16.0 + drive_n * INV_ROW_STEP + 8.0 + 16.0 + scene_n * INV_ROW_STEP + 12.0
}

pub(crate) fn build_inventory_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, body);

    let cx = body.x + INV_PAD;
    let cy0 = body.y;
    let inner_w = (body.w - INV_PAD * 2.0).max(1.0);

    view.with_clip(body, |view| {
        view.push_label(
            Rect::new(cx, cy0 + 12.0, inner_w, 22.0),
            "Inventory",
            TEXT,
            2.5,
        );
        view.push_label(
            Rect::new(cx, cy0 + 36.0, inner_w, 16.0),
            if state.inventory_status.is_empty() {
                "Live only. Drive->Take out (blob/prefab). Scene multi-select->Put back / Despawn (first)."
            } else {
                &state.inventory_status
            },
            MUTED,
            1.0,
        );

        let buttons = [
            (WidgetId::InventoryRefresh, "Refresh", BTN, TEXT),
            (WidgetId::InventoryTakeOut, "Take out", ACCENT, TEXT),
            (WidgetId::InventoryPutBack, "Put back", ACCENT, TEXT),
            (WidgetId::InventoryDespawn, "Despawn", BTN_DANGER, DANGER),
        ];
        let btn_y0 = cy0 + 58.0;
        let btn_h = 36.0;
        let gap = 8.0;
        if inner_w >= 412.0 {
            let widths = [88.0, 100.0, 100.0, 100.0];
            let mut bx = cx;
            for ((id, label, bg, fg), w) in buttons.into_iter().zip(widths) {
                let rect = Rect::new(bx, btn_y0, w, btn_h);
                view.push_rect(rect, state.interact(id, bg));
                view.push_label(
                    Rect::new(rect.x + 8.0, rect.y + 10.0, (rect.w - 16.0).max(1.0), 18.0),
                    label,
                    fg,
                    1.5,
                );
                view.register_hit(id, rect);
                bx += w + gap;
            }
        } else {
            let col_w = ((inner_w - gap) * 0.5).max(1.0);
            for (i, (id, label, bg, fg)) in buttons.into_iter().enumerate() {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                let rect = Rect::new(
                    cx + col * (col_w + gap),
                    btn_y0 + row * (btn_h + 6.0),
                    col_w,
                    btn_h,
                );
                view.push_rect(rect, state.interact(id, bg));
                view.push_label(
                    Rect::new(rect.x + 8.0, rect.y + 10.0, (rect.w - 16.0).max(1.0), 18.0),
                    label,
                    fg,
                    1.3,
                );
                view.register_hit(id, rect);
            }
        }
    });

    let viewport = inventory_scroll_viewport_rect(state);
    let content_h = inventory_scroll_content_height(state);
    let max_scroll = (content_h - viewport.h).max(0.0);
    let scroll = state.page_scroll.clamp(0.0, max_scroll);
    let bar = settings_scrollbar_geom(viewport, content_h, scroll);
    let list_w = if bar.is_some() {
        (viewport.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0)
    } else {
        viewport.w
    };

    view.with_clip(viewport, |view| {
        let mut y = viewport.y - scroll;
        view.push_label(Rect::new(viewport.x, y, list_w, 14.0), "Drive", MUTED, 1.0);
        y += 16.0;
        for (i, (node_id, kind, name)) in state.inventory_nodes.iter().take(8).enumerate() {
            let id = INVENTORY_ROW_IDS[i];
            let row = Rect::new(viewport.x, y, list_w, INV_ROW_H);
            let selected = state.inventory_selected == Some(i);
            let base = if selected {
                Color::rgba(0.22, 0.36, 0.30, 1.0)
            } else {
                BTN
            };
            view.push_rect(row, state.interact(id, base));
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 4.0, (row.w - 24.0).max(1.0), 18.0),
                format!("[{kind}] {name} ({})", &node_id[..8.min(node_id.len())]),
                TEXT,
                1.0,
            );
            view.register_hit(id, row);
            y += INV_ROW_STEP;
        }

        y += 8.0;
        view.push_label(
            Rect::new(viewport.x, y, list_w, 14.0),
            "Scene meshes",
            MUTED,
            1.0,
        );
        y += 16.0;
        for (i, (entity_id, blake3)) in state.scene_meshes.iter().take(4).enumerate() {
            let id = SCENE_MESH_ROW_IDS[i];
            let row = Rect::new(viewport.x, y, list_w, INV_ROW_H);
            let selected = state.scene_selected.contains(&i);
            let base = if selected {
                Color::rgba(0.28, 0.30, 0.42, 1.0)
            } else {
                BTN
            };
            view.push_rect(row, state.interact(id, base));
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 4.0, (row.w - 24.0).max(1.0), 18.0),
                format!("[mesh] #{entity_id} {}", &blake3[..8.min(blake3.len())]),
                TEXT,
                1.0,
            );
            view.register_hit(id, row);
            y += INV_ROW_STEP;
        }
    });

    if let Some(bar) = bar {
        push_scrollbar(
            &mut view,
            state,
            bar,
            WidgetId::PageScrollTrack,
            WidgetId::PageScrollThumb,
        );
    }
}
