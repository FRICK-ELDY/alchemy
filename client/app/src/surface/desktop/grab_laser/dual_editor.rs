//! Desktop LMB/RMB DualEditor & `FluxTool` spatial interaction handlers (s-914 / s-1058 / s-1060).
//!
//! Guarantees: routes Desktop LMB (`HeldRefGrab` apply, `Alt+LMB` wire cut, output/input port
//! pull-wire drag, `FluxTool` node select), RMB (node move, port disconnect, wire cut), and
//! RMB-release empty-space `HeldRefGrab` drop (`Source`/`Drive`/`Write` node spawn).
//! Non-guarantees: core world physical Grab or winit event decoding.

use winit::keyboard::KeyCode;

use crate::surface::desktop::App;

impl App {
    /// Handle Desktop LMB on Unpacked `FormulaNode` cards/ports/wires (s-914 / s-1060).
    pub(in crate::surface::desktop) fn try_handle_desktop_dual_editor_lmb(&mut self) -> bool {
        let Some(ray) = self.context_aim_ray() else {
            return false;
        };
        let display_snap = self.shared.epoch.display_frame_snapshot();
        let scene = self.shared.scene_store.load();
        let pose_source = crate::dual_editor::PoseSource::Shared {
            shared: &self.shared,
            display: display_snap.as_deref(),
        };
        let dual_hit = self.dual_editor.pick(&scene, pose_source, ray);
        let hit_out = matches!(
            dual_hit.map(|h| h.kind),
            Some(crate::dual_editor::DualEditorHitKind::Port(p)) if p.as_output().is_some()
        );
        let hit_data_in = matches!(
            dual_hit.map(|h| h.kind),
            Some(crate::dual_editor::DualEditorHitKind::Port(p))
                if matches!(
                    p.as_input(),
                    Some(alchemy_shared_sim::dual_ast::FormulaInputPort::DataIn(_))
                )
        );
        let flux_equipped = self
            .tools
            .is_equipped_kind(crate::tools::CommonToolKind::FluxTool);
        let alt_mod = self.modifiers.alt_key()
            || self.keys_down.contains(&KeyCode::AltLeft)
            || self.keys_down.contains(&KeyCode::AltRight);
        let hit_wire = flux_equipped
            && alt_mod
            && dual_hit.is_none()
            && self
                .dual_editor
                .pick_wire(&scene, pose_source, ray)
                .is_some();
        let read_only = self.lens.state.read_only
            || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        match crate::dual_editor::arbitrate_desktop_lmb_with_flux(
            flux_equipped,
            self.lens.hit_t().is_some(),
            self.lens.gizmo.captures_pointer(),
            self.lens.is_holding_ref(),
            dual_hit.is_some(),
            hit_out,
            hit_data_in,
            hit_wire,
            alt_mod,
        ) {
            crate::dual_editor::DesktopLmbTarget::DualEditorApplyHeldRef => {
                if let Some(held) = self.lens.held_ref() {
                    if let Some(cmd) = self.dual_editor.try_apply_held_ref_at_ray(
                        &scene,
                        pose_source,
                        ray,
                        held,
                        read_only,
                    ) {
                        self.dispatch_dual_editor_command(cmd);
                    }
                }
                true
            }
            crate::dual_editor::DesktopLmbTarget::DualEditorCutWire => {
                if let Some(cmd) =
                    self.dual_editor
                        .try_cut_wire_at_ray(&scene, pose_source, ray, read_only)
                {
                    self.dispatch_dual_editor_command(cmd);
                }
                true
            }
            crate::dual_editor::DesktopLmbTarget::DualEditorWireDrag => {
                let _ = self.dual_editor.begin_wire_drag_or_pull(
                    &scene,
                    pose_source,
                    ray,
                    None,
                    read_only,
                    flux_equipped,
                );
                true
            }
            crate::dual_editor::DesktopLmbTarget::FluxToolSelectNode => {
                self.select_flux_tool_target(dual_hit.map(|h| h.owner_entity_id));
                true
            }
            crate::dual_editor::DesktopLmbTarget::PassThrough => false,
        }
    }

    /// Execute a DualEditor RMB target decided by `arbitrate_desktop_rmb_with_wire` (s-914 / s-1058 / s-1060).
    /// Returns `true` when the RMB press was consumed (suppressing world Grab).
    pub(super) fn try_handle_dual_editor_rmb(
        &mut self,
        target: crate::dual_editor::DesktopRmbTarget,
        scene: &alchemy_shared_sim::SceneStore,
        display: Option<&crate::sync::epoch_view::DisplayFrame>,
        ray: crate::world_hit::Ray,
    ) -> bool {
        let pose_source = crate::dual_editor::PoseSource::Shared {
            shared: &self.shared,
            display,
        };
        let read_only = self.lens.state.read_only
            || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        match target {
            crate::dual_editor::DesktopRmbTarget::DualEditorDisconnectPort => {
                if let Some(cmd) =
                    self.dual_editor
                        .try_disconnect_port_at_ray(scene, pose_source, ray, read_only)
                {
                    self.dispatch_dual_editor_command(cmd);
                }
                self.grab_needs_release = true;
                true
            }
            crate::dual_editor::DesktopRmbTarget::DualEditorNodeMove => {
                let _ = self
                    .dual_editor
                    .begin_node_move(scene, pose_source, ray, None, read_only);
                self.grab_needs_release = true;
                self.world_ui_volatile.cancel_drags();
                self.world_ui_hit = None;
                self.world_ui_hover = crate::world_ui::WorldUiHoverState::default();
                true
            }
            crate::dual_editor::DesktopRmbTarget::DualEditorCutWire => {
                if let Some(cmd) =
                    self.dual_editor
                        .try_cut_wire_at_ray(scene, pose_source, ray, read_only)
                {
                    self.dispatch_dual_editor_command(cmd);
                }
                self.grab_needs_release = true;
                true
            }
            crate::dual_editor::DesktopRmbTarget::DualEditorSuppressGrab => {
                self.grab_needs_release = true;
                true
            }
            crate::dual_editor::DesktopRmbTarget::InspectorRefGrab
            | crate::dual_editor::DesktopRmbTarget::WorldGrab => false,
        }
    }

    /// Spawn a Source / Drive / Write node when a `HeldRefGrab` is released into empty space
    /// while `FluxTool` is equipped (Shift = Drive, Ctrl = Write, default = tool mode; s-1060).
    pub(super) fn try_spawn_desktop_flux_ref_drop(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        ray: crate::world_hit::Ray,
        held: crate::spatial_lens::extract::HeldRefGrab,
    ) {
        if !self
            .tools
            .is_equipped_kind(crate::tools::CommonToolKind::FluxTool)
        {
            return;
        }
        let shift = self.modifiers.shift_key()
            || self.keys_down.contains(&KeyCode::ShiftLeft)
            || self.keys_down.contains(&KeyCode::ShiftRight);
        let ctrl = self.modifiers.control_key()
            || self.keys_down.contains(&KeyCode::ControlLeft)
            || self.keys_down.contains(&KeyCode::ControlRight);
        let mode = if ctrl {
            alchemy_shared_sim::dual_ast::FormulaRefSpawnMode::Write
        } else if shift {
            alchemy_shared_sim::dual_ast::FormulaRefSpawnMode::Drive
        } else {
            self.tools.flux_ref_spawn_mode()
        };
        let read_only = self.lens.state.read_only
            || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        if let Some(cmd) = self.dual_editor.try_spawn_ref_node_at_ray(
            scene,
            ray,
            held,
            None,
            mode,
            self.tools.flux_packing_root(),
            read_only,
        ) {
            self.dispatch_dual_editor_command(cmd);
        }
    }
}
