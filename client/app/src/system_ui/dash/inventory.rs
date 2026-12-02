//! Inventory page view.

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

pub(crate) fn build_inventory_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let cx = body.x;
    let cy0 = body.y;
    let cw = body.w;
    let ch = body.h;
    let mut view = PageViewBuilder::new(out);
    build_inventory_view_inner(&mut view, state, cx, cy0, cw, ch);
}

fn build_inventory_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    // Drive 8 + Scene 4 with compact rows; clip hits to panel (x006e).
    let panel_h = ch.min(520.0);
    let panel = Rect::new(cx, cy0, cw, panel_h);
    let panel_bottom = cy0 + panel_h;
    view.push_rect(panel, Color::rgba(0.12, 0.13, 0.16, 1.0));
    view.push_label(
        Rect::new(cx + 24.0, cy0 + 12.0, cw - 48.0, 22.0),
        "Inventory",
        TEXT,
        2.5,
    );
    view.push_label(
        Rect::new(cx + 24.0, cy0 + 36.0, cw - 48.0, 16.0),
        if state.inventory_status.is_empty() {
            "Live only. Drive->Take out (blob/prefab). Scene multi-select->Put back / Despawn (first)."
        } else {
            &state.inventory_status
        },
        MUTED,
        1.0,
    );

    let refresh = Rect::new(cx + 24.0, cy0 + 58.0, 88.0, 36.0);
    view.push_rect(refresh, state.interact(WidgetId::InventoryRefresh, BTN));
    view.push_label(
        Rect::new(cx + 32.0, cy0 + 68.0, 72.0, 18.0),
        "Refresh",
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::InventoryRefresh, refresh);

    let take = Rect::new(cx + 120.0, cy0 + 58.0, 100.0, 36.0);
    view.push_rect(take, state.interact(WidgetId::InventoryTakeOut, ACCENT));
    view.push_label(
        Rect::new(cx + 128.0, cy0 + 68.0, 84.0, 18.0),
        "Take out",
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::InventoryTakeOut, take);

    let put = Rect::new(cx + 228.0, cy0 + 58.0, 100.0, 36.0);
    view.push_rect(put, state.interact(WidgetId::InventoryPutBack, ACCENT));
    view.push_label(
        Rect::new(cx + 236.0, cy0 + 68.0, 84.0, 18.0),
        "Put back",
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::InventoryPutBack, put);

    // Destructive: remove from room (not Drive). Distinct from Take out / Put back.
    let despawn = Rect::new(cx + 336.0, cy0 + 58.0, 100.0, 36.0);
    view.push_rect(
        despawn,
        state.interact(WidgetId::InventoryDespawn, BTN_DANGER),
    );
    view.push_label(
        Rect::new(cx + 344.0, cy0 + 68.0, 84.0, 18.0),
        "Despawn",
        DANGER,
        1.5,
    );
    view.register_hit(WidgetId::InventoryDespawn, despawn);

    let mut y = cy0 + 102.0;
    let row_h = 26.0;
    view.push_label(
        Rect::new(cx + 24.0, y, cw - 48.0, 14.0),
        "Drive",
        MUTED,
        1.0,
    );
    y += 16.0;
    for (i, (node_id, kind, name)) in state.inventory_nodes.iter().take(8).enumerate() {
        if y + row_h > panel_bottom {
            break;
        }
        let id = INVENTORY_ROW_IDS[i];
        let row = Rect::new(cx + 24.0, y, cw - 48.0, row_h);
        let selected = state.inventory_selected == Some(i);
        let base = if selected {
            Color::rgba(0.22, 0.36, 0.30, 1.0)
        } else {
            BTN
        };
        view.push_rect(row, state.interact(id, base));
        view.push_label(
            Rect::new(cx + 36.0, y + 4.0, cw - 72.0, 18.0),
            format!("[{kind}] {name} ({})", &node_id[..8.min(node_id.len())]),
            TEXT,
            1.0,
        );
        view.register_hit(id, row);
        y += row_h + 3.0;
    }

    y += 4.0;
    if y + 14.0 <= panel_bottom {
        view.push_label(
            Rect::new(cx + 24.0, y, cw - 48.0, 14.0),
            "Scene meshes",
            MUTED,
            1.0,
        );
        y += 16.0;
    }
    for (i, (entity_id, blake3)) in state.scene_meshes.iter().take(4).enumerate() {
        if y + row_h > panel_bottom {
            break;
        }
        let id = SCENE_MESH_ROW_IDS[i];
        let row = Rect::new(cx + 24.0, y, cw - 48.0, row_h);
        let selected = state.scene_selected.contains(&i);
        let base = if selected {
            Color::rgba(0.28, 0.30, 0.42, 1.0)
        } else {
            BTN
        };
        view.push_rect(row, state.interact(id, base));
        view.push_label(
            Rect::new(cx + 36.0, y + 4.0, cw - 72.0, 18.0),
            format!("[mesh] #{entity_id} {}", &blake3[..8.min(blake3.len())]),
            TEXT,
            1.0,
        );
        view.register_hit(id, row);
        y += row_h + 3.0;
    }
}
