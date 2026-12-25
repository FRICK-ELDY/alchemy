//! Desktop Context Radial board lifecycle, pointer ray classification, and radial actions.
//!
//! Guarantees: freezes the world Context board on open, tracks Inside/Edge/Miss leave frames,
//! and dispatches Save / Duplicate / ToolEquip / ToolUnequip / CreateEntity / GizmoMode / Undo /
//! Redo / Inspector / Scale actions.
//! Non-guarantees: Dash UI layout or wgpu rendering.

use alchemy_client_core::gizmo::GizmoMode;

use crate::context_radial::{
    self, cycle_gizmo_mode, gizmo_mode_radial_label, ContextEvent, ContextItemId,
    ContextRadialItemsInput, ContextRadialMode, ContextRadialState,
};
use crate::scene::SceneGpu;
use crate::spatial_lens::SpatialLensState;
use crate::surface::xr::input::{
    classify_context_board_ray, freeze_context_board, ContextBoardRayHit,
};
use crate::system_ui::UiAction;
use crate::tools::{resolve_flux_pack_target, resolve_grabbed_common_tool, CommonToolKind};
use crate::world_hit::{desktop_look_orient, desktop_look_ray, screen_cursor_ray, Ray};

use crate::surface::desktop::{inventory_flow, App};

/// Independent Context Radial world-board canvas dimensions (shared with XR; intentionally
/// separate from Desktop Dash's variable viewport contract · s-980).
const CONTEXT_BOARD_CANVAS_W: f32 = 960.0;
const CONTEXT_BOARD_CANVAS_H: f32 = 540.0;

/// Cycle `lens_state.gizmo_mode` (`Translate -> Rotate -> Scale -> Translate`) and update the
/// Context Radial status line (s-935).
pub(in crate::surface::desktop) fn apply_context_gizmo_mode_cycle(
    lens_state: &mut SpatialLensState,
    context_radial: &mut ContextRadialState,
) -> GizmoMode {
    let next = cycle_gizmo_mode(lens_state.gizmo_mode);
    lens_state.gizmo_mode = next;
    context_radial.set_status(gizmo_mode_radial_label(next));
    next
}

impl App {
    pub(in crate::surface::desktop) fn sync_context_radial_items(&mut self) {
        if let ContextRadialMode::AvatarWear { target_entity_id } = self.context_radial.mode {
            self.sync_avatar_wear_radial_items(target_entity_id);
            return;
        }
        // `None` = not grabbing (Save / Duplicate hidden, #408 / S11);
        // `Some(ok)` = grabbing, `ok` = item enabled.
        let scene = self.shared.scene_store.load();
        let grab_save = self.held_grab.map(|g| {
            !self.ui.state.inventory_blocked()
                && (scene.is_live(g.entity_id)
                    || self
                        .shared
                        .scene_meshes()
                        .iter()
                        .any(|(id, b)| *id == g.entity_id && b.len() == 64))
        });
        let grab_duplicate = self.held_grab.map(|_| self.ui.state.room_save_live());
        let grabbed_tool = resolve_grabbed_common_tool(&scene, self.held_grab.map(|g| g.entity_id));
        let (can_undo, can_redo) = self
            .shared
            .undo_stack
            .lock()
            .map(|s| (s.can_undo(), s.can_redo()))
            .unwrap_or((false, false));
        let scale_mode = self
            .shared
            .scale_mode
            .load(std::sync::atomic::Ordering::Relaxed);
        let create_entity_enabled = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        let flux_can_edit = create_entity_enabled && !self.lens.state.read_only;
        let flux_can_set_packing_root = self
            .tools
            .flux_selected_node()
            .is_some_and(|eid| scene.is_live(eid));
        let flux_has_selected_node = self
            .tools
            .flux_selected_node()
            .is_some_and(|eid| crate::tools::is_live_deletable_flux_node(&scene, eid));
        let flux_has_pack_target = resolve_flux_pack_target(&scene, &self.tools).is_some();
        self.context_radial
            .set_items(context_radial::build_items_with_history(
                ContextRadialItemsInput {
                    grab_save_enabled: grab_save,
                    grab_duplicate_enabled: grab_duplicate,
                    can_undo,
                    can_redo,
                    scale_mode,
                    create_entity_enabled,
                    equipped_tool: self.tools.equipped_kind(),
                    grabbed_tool,
                    gizmo_mode: self.lens.state.gizmo_mode,
                    flux_can_edit,
                    flux_has_pack_target,
                    flux_can_set_packing_root,
                    flux_has_selected_node,
                },
            ));
        if let Ok(mut st) = self.shared.undo_status.lock() {
            if let Some(msg) = st.take() {
                self.context_radial.set_status(msg);
            }
        }
        // Surface why Save is grey while Grab is held (cuboid / not Live / no blake3).
        if self.context_radial.open && grab_save == Some(false) {
            let hint = if self.ui.state.inventory_blocked() {
                "Save needs Live session"
            } else {
                "Save needs held mesh blake3 (cuboid boxes cannot Save)"
            };
            if self.context_radial.status.is_empty()
                || self.context_radial.status.starts_with("Save needs")
            {
                self.context_radial.set_status(hint);
            }
        } else if self.context_radial.status.starts_with("Save needs") {
            self.context_radial.set_status("");
        }
    }

    pub(in crate::surface::desktop) fn sync_context_canvas_size(&mut self) {
        self.context_radial.canvas_w = CONTEXT_BOARD_CANVAS_W;
        self.context_radial.canvas_h = CONTEXT_BOARD_CANVAS_H;
    }

    pub(in crate::surface::desktop) fn freeze_desktop_context_board(&mut self) {
        let (eye, look) = self.eye_and_look();
        let aim_pos = eye.position();
        let aim_orient = desktop_look_orient(look);
        // XR passes (aim_orient, head_orient) separately; Desktop has one look so
        // aim == face (both args are `aim_orient`). Board faces the same yaw/pitch.
        let (c, o) = freeze_context_board(aim_pos, aim_orient, aim_orient);
        self.context_board = Some((c, o));
    }

    pub(in crate::surface::desktop) fn sync_shared_context_radial(&mut self) {
        let can_share = self.ui.state.room_save_live() && self.zenoh.is_some();
        let open = self.context_radial.open && !self.ui.state.open;
        if let Some(cmd) = self.context_sync.poll_command(
            open,
            can_share,
            self.context_board,
            &self.context_radial,
        ) {
            if let Some(ref zenoh) = self.zenoh {
                context_radial::apply_shared_context_radial_command(&self.shared, zenoh, cmd);
            }
        }
    }

    pub(in crate::surface::desktop) fn toggle_context_radial(&mut self) {
        if self.ui.state.open {
            return;
        }
        self.sync_context_canvas_size();
        self.context_radial.toggle_desktop();
        if self.context_radial.open {
            self.freeze_desktop_context_board();
            self.context_pointer = (
                self.context_radial.canvas_w * 0.5,
                self.context_radial.canvas_h * 0.5,
            );
            self.context_leave_miss = 0;
            self.context_radial
                .set_pointer(self.context_pointer.0, self.context_pointer.1);
            self.sync_context_radial_items();
            // Hide OS cursor so only board crosshair shows (look-capture already hidden).
            if let Some(window) = self.window.as_ref() {
                self.apply_hidden_cursor(window);
            }
            self.sync_shared_context_radial();
            log::info!("context radial open");
        } else {
            self.context_leave_miss = 0;
            self.context_board = None;
            self.sync_shared_context_radial();
            if !self.look_captured {
                if let Some(window) = self.window.as_ref() {
                    self.apply_default_cursor(window);
                }
            }
            log::info!("context radial closed");
        }
    }

    pub(in crate::surface::desktop) fn close_context_radial(&mut self) {
        self.context_radial.close();
        self.context_leave_miss = 0;
        self.context_board = None;
        self.sync_shared_context_radial();
        if !self.look_captured {
            if let Some(window) = self.window.as_ref() {
                self.apply_default_cursor(window);
            }
        }
    }

    /// `count_leave`: only Redraw should advance Miss frames (MouseInput also ticks
    /// for release-click; double-counting would close earlier than `LEAVE_MISS_FRAMES`).
    pub(in crate::surface::desktop) fn tick_context_radial(
        &mut self,
        count_leave: bool,
    ) -> Option<UiAction> {
        if !self.context_radial.open {
            return None;
        }
        if self.ui.state.open {
            self.close_context_radial();
            return None;
        }
        self.sync_context_canvas_size();
        self.sync_context_radial_items();
        if !self.context_radial.open {
            return None;
        }
        self.context_radial.primary_down = self.primary_down;

        // Leave suppress: entity held for Save (not LMB/RMB press). XR uses save-pending.
        let hold_menu = self.held_grab.is_some();
        match self.classify_context_aim() {
            Some(ContextBoardRayHit::Inside { px, py })
            | Some(ContextBoardRayHit::Edge { px, py }) => {
                self.context_pointer = (px, py);
                self.context_radial.set_pointer(px, py);
                self.context_leave_miss = 0;
            }
            Some(ContextBoardRayHit::Miss) => {
                // Clear UV + hover so release cannot fire / highlight last Arc.
                self.context_radial.clear_pointer();
                if count_leave && !hold_menu {
                    self.context_leave_miss = self.context_leave_miss.saturating_add(1);
                    if self.context_leave_miss >= context_radial::LEAVE_MISS_FRAMES {
                        self.close_context_radial();
                        log::info!("context radial closed (board ray miss)");
                        return None;
                    }
                }
            }
            None => {
                // Board/gpu gap: never resurrect UV from scratch (Miss + hold_menu
                // leaves leave_miss at 0; open already seeded pointer once).
            }
        }

        let avatar_wear_target = self.context_radial.avatar_wear_target();
        let ev = self.context_radial.tick_interaction();
        let action = match ev {
            ContextEvent::Fired(ContextItemId::Save) => self
                .held_grab
                .map(|g| UiAction::GrabRadialSave(g.entity_id)),
            ContextEvent::Fired(ContextItemId::Duplicate) => self
                .held_grab
                .map(|g| UiAction::GrabRadialDuplicate(g.entity_id)),
            ContextEvent::Fired(ContextItemId::CreateEntity) => {
                self.create_entity_from_dev_tool();
                None
            }
            ContextEvent::Fired(ContextItemId::Undo) => {
                self.handle_context_undo_redo(true);
                None
            }
            ContextEvent::Fired(ContextItemId::Redo) => {
                self.handle_context_undo_redo(false);
                None
            }
            ContextEvent::Fired(ContextItemId::Inspector) => {
                if self
                    .tools
                    .is_equipped_kind(crate::tools::CommonToolKind::DevTool)
                {
                    self.open_inspector_for_dev_tool();
                } else {
                    self.toggle_spatial_lens();
                }
                None
            }
            ContextEvent::Fired(ContextItemId::ToolEquip) => {
                let scene = self.shared.scene_store.load();
                if let Some(held) = self.held_grab {
                    if let Some(kind) = resolve_grabbed_common_tool(&scene, Some(held.entity_id)) {
                        self.equip_grabbed_common_tool(kind, held.entity_id);
                        self.clear_grab_attach(true);
                        self.sync_context_radial_items();
                    }
                }
                None
            }
            ContextEvent::Fired(ContextItemId::ToolUnequip) => {
                self.unequip_common_tool();
                self.sync_context_radial_items();
                None
            }
            ContextEvent::Fired(ContextItemId::GizmoMode) => {
                if self.tools.is_equipped_kind(CommonToolKind::DevTool) {
                    apply_context_gizmo_mode_cycle(&mut self.lens.state, &mut self.context_radial);
                    // Same-frame Gizmo mode label update (sync_items ran before tick_interaction).
                    self.sync_context_radial_items();
                }
                None
            }
            ContextEvent::Fired(ContextItemId::OpenNodeBrowser) => {
                self.handle_flux_open_node_browser();
                None
            }
            ContextEvent::Fired(ContextItemId::PackUnpack) => {
                self.handle_flux_pack_unpack();
                self.sync_context_radial_items();
                None
            }
            ContextEvent::Fired(ContextItemId::SetPackingRoot) => {
                self.handle_flux_set_packing_root();
                self.sync_context_radial_items();
                None
            }
            ContextEvent::Fired(ContextItemId::DeleteNode) => {
                self.handle_flux_delete_node();
                self.sync_context_radial_items();
                None
            }
            ContextEvent::Fired(ContextItemId::Scale) => {
                let next = self.shared.toggle_scale_mode();
                self.context_radial.set_status(if next {
                    "Scale mode ON (self)"
                } else {
                    "Scale mode OFF"
                });
                // Same-frame ON/OFF label (sync_items ran before tick_interaction).
                self.sync_context_radial_items();
                None
            }
            ContextEvent::Fired(ContextItemId::AvatarWear) => {
                if let Some(eid) = avatar_wear_target {
                    self.handle_context_avatar_wear(eid);
                }
                None
            }
            ContextEvent::Fired(ContextItemId::AvatarCancel) | ContextEvent::None => None,
        };
        if !self.context_radial.open {
            self.context_board = None;
            self.context_leave_miss = 0;
        }
        self.sync_shared_context_radial();
        action
    }

    /// Execute collaborative Undo / Redo from the Context Radial menu (S9 · 32B CAS).
    pub(in crate::surface::desktop) fn handle_context_undo_redo(&mut self, is_undo: bool) {
        let Some(ref zenoh) = self.zenoh else {
            self.context_radial
                .set_status("Undo/Redo needs Live session");
            return;
        };
        let res = if is_undo {
            crate::spatial_lens::inspector_edit::publish_undo(&self.shared, zenoh)
        } else {
            crate::spatial_lens::inspector_edit::publish_redo(&self.shared, zenoh)
        };
        match res {
            Ok(msg) => self.context_radial.set_status(msg),
            Err(err) => {
                log::warn!("context radial undo/redo failed: {err}");
                self.context_radial.set_status("Undo/Redo send failed");
            }
        }
        self.sync_context_radial_items();
    }

    /// Duplicate the currently grabbed entity subtree via the live edit lane (S11).
    pub(in crate::surface::desktop) fn handle_context_duplicate(&mut self, entity_id: u32) {
        let Some(ref zenoh) = self.zenoh else {
            self.context_radial
                .set_status("Duplicate needs Live session");
            return;
        };
        match crate::spatial_lens::inspector_edit::publish_duplicate_entity(
            &self.shared,
            zenoh,
            entity_id,
            [0.6, 0.0, 0.0],
        ) {
            Ok(_) => self.context_radial.set_status("Duplicate sent"),
            Err(err) => {
                log::warn!("context radial duplicate failed entity_id={entity_id}: {err}");
                self.context_radial.set_status("Duplicate send failed");
            }
        }
        self.sync_context_radial_items();
    }

    /// Ray used against the frozen Context board: look-forward when captured, else screen cursor ray.
    pub(in crate::surface::desktop) fn context_aim_ray(&self) -> Option<Ray> {
        let (eye, look) = self.eye_and_look();
        if self.look_captured {
            return Some(desktop_look_ray(eye, look));
        }
        let gpu = self.gpu.as_ref()?;
        let aspect = gpu.config.width as f32 / gpu.config.height.max(1) as f32;
        let (view, proj) = SceneGpu::desktop_view_proj(eye, look, aspect, self.desktop_pov);
        Some(screen_cursor_ray(
            self.cursor.0 as f32,
            self.cursor.1 as f32,
            gpu.config.width as f32,
            gpu.config.height as f32,
            view,
            proj,
        ))
    }

    /// Aim vs frozen Context board: look-forward when captured, else screen cursor ray.
    pub(in crate::surface::desktop) fn classify_context_aim(&self) -> Option<ContextBoardRayHit> {
        let (center, orient) = self.context_board?;
        let ray = self.context_aim_ray()?;
        Some(classify_context_board_ray(
            center,
            orient,
            ray,
            CONTEXT_BOARD_CANVAS_W,
            CONTEXT_BOARD_CANVAS_H,
        ))
    }

    /// Context Save with status on the ring (fail keeps open · x00ce review).
    pub(in crate::surface::desktop) fn handle_context_save(&mut self, entity_id: u32) {
        if self.ui.state.inventory_blocked() {
            self.context_radial.set_status("Save needs Live session");
            return;
        }
        self.ui.state.scene_meshes = self.shared.scene_meshes();
        log::info!("context Save subtree prefab begin entity={entity_id}");
        let save_res = if self.shared.scene_store.load().is_live(entity_id) {
            inventory_flow::run_put_back_subtree_prefab_result(
                &mut self.ui,
                &self.shared,
                entity_id,
            )
        } else {
            inventory_flow::run_put_back_for_entities_result(
                &mut self.ui,
                &self.shared,
                &[entity_id],
            )
        };
        match save_res {
            Ok(msg) => {
                log::info!("context Save put_back ok: {msg}");
                self.context_radial.set_status(msg);
                self.close_context_radial();
            }
            Err(msg) => {
                log::warn!("context Save put_back failed: {msg}");
                self.context_radial.set_status(msg);
            }
        }
    }
}
