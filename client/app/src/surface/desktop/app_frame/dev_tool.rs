//! Desktop Dev Tool equip, tip selection, Open Inspector, and root Empty create dispatch (s-701 / s-720).
//!
//! Guarantees:
//! - Equips / unequips `DevToolState`, gating Live `EditSpawnPrefab` behind both
//!   `room_save_live()` + Zenoh availability and `can_edit_scene_in_room`.
//! - Reuses caller-computed world hit entity IDs for tip selection (no redundant OBB raycast).
//! - Routes Open Inspector through `SpatialLensController::open_for_target`.
//! - Gates root Empty `CreateNode` behind Dev Tool equip + `room_save_live()` + Zenoh
//!   availability + `can_edit_scene_in_room`.
//!
//! Non-guarantees:
//! - Prefab construction or state-machine transitions (see `crate::dev_tool`).

use crate::spatial_lens::{FrameViewPair, InspectorAction};
use crate::world_hit::desktop_look_ray;

use crate::surface::desktop::App;

impl App {
    /// Create a root Empty entity from the equipped Dev Tool (s-720 · Live + edit permission only).
    pub(in crate::surface::desktop) fn create_entity_from_dev_tool(&mut self) {
        if !self.dev_tool.is_equipped() {
            return;
        }
        let now = std::time::Instant::now();
        let can_create = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        if !can_create {
            self.hud_toast.show_hint(
                crate::surface::desktop::hud_toast::DEV_TOOL_CREATE_ENTITY_UNAVAILABLE_MSG,
                crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                now,
            );
            return;
        }
        self.dispatch_inspector_action(InspectorAction::CreateNode {
            parent_entity_id: 0,
            name: "Empty".to_string(),
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: false,
            reparent_child_after_create: None,
        });
        self.hud_toast.show_hint(
            crate::surface::desktop::hud_toast::DEV_TOOL_CREATE_ENTITY_REQUESTED_MSG,
            crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
            now,
        );
    }

    /// Open (or retarget) Spatial Lens for the current Dev Tool selection (`None` = Root · s-701).
    pub(in crate::surface::desktop) fn open_inspector_for_dev_tool(&mut self) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        self.dev_tool.sync_from_scene(&frame.scene);
        let target = self.dev_tool.inspector_target();
        let (visible, cmds) = self.lens.open_for_target(
            target,
            ray.origin,
            ray.dir,
            Some(ray),
            1.4,
            glam::Mat4::IDENTITY,
            &self.shared,
            &frame,
        );
        for cmd in cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        log::info!("dev_tool open_inspector target={target:?} visible={visible}");
    }

    /// Toggle Dev Tool equip; in a Live room with edit permission spawns the yellow-cone
    /// `DevTool` prefab if absent (s-701).
    pub(in crate::surface::desktop) fn toggle_dev_tool(&mut self) {
        let scene = self.shared.scene_store.load();
        let can_spawn_live = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        let now = std::time::Instant::now();
        match self.dev_tool.toggle_equip(&scene, can_spawn_live) {
            crate::dev_tool::DevToolToggleOutcome::Unequipped => {
                self.hud_toast.show_hint(
                    crate::surface::desktop::hud_toast::DEV_TOOL_UNEQUIPPED_MSG,
                    crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                    now,
                );
                log::info!("dev_tool unequipped");
            }
            crate::dev_tool::DevToolToggleOutcome::EquippedExisting(eid) => {
                self.hud_toast.show_hint(
                    crate::surface::desktop::hud_toast::DEV_TOOL_EQUIPPED_MSG,
                    crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                    now,
                );
                log::info!("dev_tool equipped existing entity={eid}");
            }
            crate::dev_tool::DevToolToggleOutcome::EquippedNeedsSpawn => {
                let (eye, look) = self.eye_and_look();
                let ray = desktop_look_ray(eye, look);
                let (pos, rot) = crate::dev_tool::compute_dev_tool_spawn_pose(ray.origin, ray.dir);
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        crate::dev_tool::publish_spawn_dev_tool(&self.shared, zenoh, pos, rot)
                    {
                        log::warn!("dev_tool spawn failed: {err:#}");
                        self.dev_tool.clear_spawn_pending();
                    }
                } else {
                    self.dev_tool.clear_spawn_pending();
                }
                self.hud_toast.show_hint(
                    crate::surface::desktop::hud_toast::DEV_TOOL_EQUIPPED_MSG,
                    crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                    now,
                );
                log::info!("dev_tool equipped (spawn requested)");
            }
            crate::dev_tool::DevToolToggleOutcome::EquippedLocal => {
                self.hud_toast.show_hint(
                    crate::surface::desktop::hud_toast::DEV_TOOL_EQUIPPED_MSG,
                    crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                    now,
                );
                log::info!("dev_tool equipped (local)");
            }
        }
    }

    /// Select the aimed world entity with the equipped Dev Tool tip (empty space → Root · s-701).
    pub(in crate::surface::desktop) fn select_dev_tool_tip(&mut self, hit_eid: Option<u32>) {
        if !self.dev_tool.is_equipped() {
            return;
        }
        let now = std::time::Instant::now();
        match self.dev_tool.select_tip_hit(hit_eid) {
            crate::dev_tool::DevToolTipSelectResult::Selected(eid) => {
                self.hud_toast.show_hint(
                    crate::surface::desktop::hud_toast::DEV_TOOL_SELECTED_MSG,
                    crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                    now,
                );
                log::info!("dev_tool tip selected entity={eid}");
            }
            crate::dev_tool::DevToolTipSelectResult::ClearedToRoot => {
                self.hud_toast.show_hint(
                    crate::surface::desktop::hud_toast::DEV_TOOL_ROOT_SELECTED_MSG,
                    crate::surface::desktop::hud_toast::DEV_TOOL_TOAST_DURATION,
                    now,
                );
                log::info!("dev_tool tip cleared to Root");
            }
            crate::dev_tool::DevToolTipSelectResult::IgnoredSelf
            | crate::dev_tool::DevToolTipSelectResult::NotEquipped => {}
        }
    }
}
