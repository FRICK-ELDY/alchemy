//! Inventory page view with responsive action bar, Spatial VCS detail, and scrollable Drive / Scene lists (s-979 / s-1105).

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

enum SelectedVcsState<'a> {
    None,
    UnpromotedPrefab,
    PromotedRepo { repo_id: &'a str },
}

fn selected_vcs_state(state: &DashState) -> SelectedVcsState<'_> {
    let Some(idx) = state.inventory_selected else {
        return SelectedVcsState::None;
    };
    let Some((node_id, kind, _)) = state.inventory_nodes.get(idx) else {
        return SelectedVcsState::None;
    };
    if let Some(repo_id) = state.inventory_vcs.repos.get(node_id) {
        return SelectedVcsState::PromotedRepo { repo_id };
    }
    if kind == "prefab" {
        return SelectedVcsState::UnpromotedPrefab;
    }
    SelectedVcsState::None
}

fn vcs_detail_section_height(state: &DashState) -> f32 {
    let status_h = if state.inventory_vcs.status.is_empty() {
        0.0
    } else {
        18.0
    };
    match selected_vcs_state(state) {
        SelectedVcsState::None => {
            if status_h > 0.0 {
                8.0 + status_h
            } else {
                0.0
            }
        }
        // gap(8) + header(16) + promote button(32) + gap(4) + status
        SelectedVcsState::UnpromotedPrefab => 8.0 + 16.0 + 32.0 + 4.0 + status_h,
        // gap(8) + header(16) + branch(28) + msg(28) + buttons(32) + gap(6) + status
        SelectedVcsState::PromotedRepo { .. } => 8.0 + 16.0 + 32.0 + 32.0 + 36.0 + 4.0 + status_h,
    }
}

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

/// Content height for Drive + VCS detail + Scene meshes lists (matches paint · s-979 / s-1105).
pub(crate) fn inventory_scroll_content_height(state: &DashState) -> f32 {
    let drive_n = state.inventory_nodes.len().min(INVENTORY_ROW_IDS.len()) as f32;
    let scene_n = state.scene_meshes.len().min(SCENE_MESH_ROW_IDS.len()) as f32;
    let vcs_h = vcs_detail_section_height(state);
    // Drive header(16) + drive rows + vcs_h + gap(8) + Scene header(16) + scene rows + bottom pad(12).
    16.0 + drive_n * INV_ROW_STEP + vcs_h + 8.0 + 16.0 + scene_n * INV_ROW_STEP + 12.0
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
            let vcs_tag = if state.inventory_vcs.repos.contains_key(node_id) {
                " [VCS]"
            } else {
                ""
            };
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 4.0, (row.w - 24.0).max(1.0), 18.0),
                format!(
                    "[{kind}] {name}{vcs_tag} ({})",
                    &node_id[..8.min(node_id.len())]
                ),
                TEXT,
                1.0,
            );
            view.register_hit(id, row);
            y += INV_ROW_STEP;
        }

        y = push_vcs_detail_section(view, state, viewport.x, y, list_w);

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

fn push_vcs_detail_section(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    x: f32,
    mut y: f32,
    w: f32,
) -> f32 {
    match selected_vcs_state(state) {
        SelectedVcsState::None => {
            if !state.inventory_vcs.status.is_empty() {
                y += 8.0;
                view.push_label(
                    Rect::new(x, y, w, 16.0),
                    &state.inventory_vcs.status,
                    MUTED,
                    1.0,
                );
                y += 18.0;
            }
        }
        SelectedVcsState::UnpromotedPrefab => {
            y += 8.0;
            view.push_label(
                Rect::new(x, y, w, 14.0),
                "Spatial VCS: Prefab (not promoted)",
                MUTED,
                1.0,
            );
            y += 16.0;
            let btn = Rect::new(x, y, w.min(180.0), 28.0);
            view.push_rect(btn, state.interact(WidgetId::InventoryVcsPromote, ACCENT));
            view.push_label(
                Rect::new(btn.x + 10.0, btn.y + 6.0, (btn.w - 20.0).max(1.0), 16.0),
                "Promote to VCS",
                TEXT,
                1.1,
            );
            view.register_hit(WidgetId::InventoryVcsPromote, btn);
            y += 36.0;
            if !state.inventory_vcs.status.is_empty() {
                view.push_label(
                    Rect::new(x, y, w, 16.0),
                    &state.inventory_vcs.status,
                    MUTED,
                    1.0,
                );
                y += 18.0;
            }
        }
        SelectedVcsState::PromotedRepo { repo_id } => {
            y += 8.0;
            let short = crate::vcs::short_vcs_id(repo_id, 12);
            view.push_label(
                Rect::new(x, y, w, 14.0),
                format!("Spatial VCS Repo: {short}"),
                TEXT,
                1.0,
            );
            y += 16.0;

            let branch_focused = state.connection.home_focus == Some(HomeField::VcsBranch);
            let branch_rect = Rect::new(x, y, w, 28.0);
            let branch_bg = if branch_focused {
                Color::rgba(0.24, 0.34, 0.44, 1.0)
            } else {
                BTN
            };
            view.push_rect(
                branch_rect,
                state.interact(WidgetId::InventoryVcsBranchField, branch_bg),
            );
            let branch_text = if state.inventory_vcs.branch.is_empty() {
                "Branch (e.g. main)".to_string()
            } else {
                format!("Branch: {}", state.inventory_vcs.branch)
            };
            view.push_label(
                Rect::new(
                    branch_rect.x + 10.0,
                    branch_rect.y + 6.0,
                    (branch_rect.w - 20.0).max(1.0),
                    16.0,
                ),
                branch_text,
                TEXT,
                1.0,
            );
            view.register_hit(WidgetId::InventoryVcsBranchField, branch_rect);
            y += 32.0;

            let msg_focused = state.connection.home_focus == Some(HomeField::VcsMessage);
            let msg_rect = Rect::new(x, y, w, 28.0);
            let msg_bg = if msg_focused {
                Color::rgba(0.24, 0.34, 0.44, 1.0)
            } else {
                BTN
            };
            view.push_rect(
                msg_rect,
                state.interact(WidgetId::InventoryVcsMessageField, msg_bg),
            );
            let msg_text = if state.inventory_vcs.message.is_empty() {
                "Commit message...".to_string()
            } else {
                format!("Msg: {}", state.inventory_vcs.message)
            };
            view.push_label(
                Rect::new(
                    msg_rect.x + 10.0,
                    msg_rect.y + 6.0,
                    (msg_rect.w - 20.0).max(1.0),
                    16.0,
                ),
                msg_text,
                if state.inventory_vcs.message.is_empty() {
                    MUTED
                } else {
                    TEXT
                },
                1.0,
            );
            view.register_hit(WidgetId::InventoryVcsMessageField, msg_rect);
            y += 32.0;

            let btn_w = ((w - 8.0) * 0.5).clamp(80.0, 140.0);
            let commit_rect = Rect::new(x, y, btn_w, 30.0);
            view.push_rect(
                commit_rect,
                state.interact(WidgetId::InventoryVcsCommit, ACCENT),
            );
            view.push_label(
                Rect::new(
                    commit_rect.x + 10.0,
                    commit_rect.y + 7.0,
                    (commit_rect.w - 20.0).max(1.0),
                    16.0,
                ),
                "Commit",
                TEXT,
                1.1,
            );
            view.register_hit(WidgetId::InventoryVcsCommit, commit_rect);

            let push_rect = Rect::new(x + btn_w + 8.0, y, btn_w, 30.0);
            view.push_rect(
                push_rect,
                state.interact(WidgetId::InventoryVcsPush, ACCENT),
            );
            view.push_label(
                Rect::new(
                    push_rect.x + 10.0,
                    push_rect.y + 7.0,
                    (push_rect.w - 20.0).max(1.0),
                    16.0,
                ),
                "Push",
                TEXT,
                1.1,
            );
            view.register_hit(WidgetId::InventoryVcsPush, push_rect);
            y += 40.0;

            if !state.inventory_vcs.status.is_empty() {
                view.push_label(
                    Rect::new(x, y, w, 16.0),
                    &state.inventory_vcs.status,
                    MUTED,
                    1.0,
                );
                y += 18.0;
            }
        }
    }
    y
}
