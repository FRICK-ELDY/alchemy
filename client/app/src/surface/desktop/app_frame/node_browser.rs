//! Desktop `NodeBrowser` shared panel click routing and `FluxTool` Primary spatial
//! `FormulaNode` spawn (s-1059).
//!
//! Guarantees:
//! - Enforces Live room + `EDIT_SCENE` + `OPERATE_INSPECTOR` + `!read_only` before mutating
//!   or syncing the shared `NodeBrowser` panel.
//! - Delegates `FluxTool` Primary spatial `FormulaNode` Prefab generation to
//!   [`crate::node_browser::NodeBrowserController::build_flux_primary_spawn_prefab`] (fail-closed).
//!
//! Non-guarantees:
//! - Panel layout or GPU packing (handled by `crate::node_browser`).

use alchemy_protocol::sim_capability::EDIT_SCENE;

use super::super::App;
use crate::node_browser::{NodeBrowserClickOutcome, NodeSpawnAuthContext};
use crate::spatial_lens::SpatialLensCommand;

impl App {
    /// Handle Desktop LMB click on a live shared `NodeBrowser` spatial panel (s-1059).
    pub(in crate::surface::desktop) fn try_handle_desktop_node_browser_lmb(&mut self) -> bool {
        if !self.node_browser.is_visible()
            || self.lens.hit_t().is_some()
            || self.lens.gizmo.captures_pointer()
            || self.lens.is_holding_ref()
            || self.dual_editor.is_active()
        {
            return false;
        }
        let Some(ray) = self.context_aim_ray() else {
            return false;
        };
        let can_operate = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared)
            && crate::spatial_lens::shared_slot::can_operate_shared_inspector(&self.shared);
        let Some(outcome) = self.node_browser.handle_primary_click(ray, can_operate) else {
            return false;
        };
        self.apply_node_browser_click_outcome(outcome);
        true
    }

    fn apply_node_browser_click_outcome(&mut self, outcome: NodeBrowserClickOutcome) {
        match outcome {
            NodeBrowserClickOutcome::Handled | NodeBrowserClickOutcome::Denied => {}
            NodeBrowserClickOutcome::Selected(key) => {
                log::info!("node_browser selected key={key}");
            }
            NodeBrowserClickOutcome::SyncFields {
                entity_id,
                component_id,
                domain,
                category_hash,
            } => {
                self.dispatch_spatial_lens_command(SpatialLensCommand::SyncNodeBrowserFields {
                    entity_id,
                    component_id,
                    domain,
                    category_hash,
                });
            }
            NodeBrowserClickOutcome::DespawnSlot { entity_id } => {
                self.dispatch_spatial_lens_command(SpatialLensCommand::DespawnSharedNodeBrowser {
                    entity_id,
                });
            }
        }
    }

    /// Spawn the currently selected `NodeBrowser` `FormulaNode` at the `FluxTool` laser tip (s-1059).
    pub(in crate::surface::desktop) fn try_spawn_flux_node_at_ray(
        &mut self,
        ray: crate::world_hit::Ray,
        world_hit_t: Option<f32>,
    ) -> bool {
        if self.node_browser.state.selected_entry().is_none() {
            return false;
        }
        let dist = world_hit_t.map_or(1.5, |t| (t - 0.25).clamp(0.4, 3.0));
        let world_pos = ray.origin + ray.dir * dist;
        let scene = self.shared.scene_store.load();
        self.tools.sync_from_scene(&scene);
        let edit_caps = if crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared) {
            EDIT_SCENE
        } else {
            0
        };
        let auth = NodeSpawnAuthContext {
            read_only: !self.ui.state.room_save_live()
                || self.zenoh.is_none()
                || self.lens.state.read_only,
            edit_caps,
            scene_flags: 0,
        };
        let Some(prefab) = self.node_browser.build_flux_primary_spawn_prefab(
            &scene,
            world_pos,
            self.tools.flux_packing_root(),
            auth,
        ) else {
            return false;
        };
        self.dispatch_spatial_lens_command(SpatialLensCommand::SpawnFormulaNodePrefab(prefab));
        true
    }

    fn can_operate_node_browser(&self) -> bool {
        self.ui.state.room_save_live()
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared)
            && crate::spatial_lens::shared_slot::can_operate_shared_inspector(&self.shared)
    }

    pub(super) fn dispatch_spawn_shared_node_browser(
        &self,
        pos: glam::Vec3,
        rot: glam::Quat,
        domain: alchemy_shared_sim::NodeDomain,
        category_hash: u32,
    ) {
        if !self.can_operate_node_browser() {
            return;
        }
        if let Some(zenoh) = self.zenoh.as_ref() {
            if let Err(err) = crate::node_browser::spawn_shared_node_browser(
                &self.shared,
                zenoh,
                pos,
                rot,
                domain,
                category_hash,
            ) {
                log::warn!("shared node browser spawn failed: {err:#}");
            }
        }
    }

    pub(super) fn dispatch_despawn_shared_node_browser(&self, entity_id: u32) {
        if !self.can_operate_node_browser() {
            return;
        }
        if let Some(zenoh) = self.zenoh.as_ref() {
            if let Err(err) = crate::spatial_lens::inspector_edit::publish_despawn_node_no_undo(
                &self.shared,
                zenoh,
                entity_id,
            ) {
                log::warn!("shared node browser despawn failed: {err:#}");
            }
        }
    }

    pub(super) fn dispatch_sync_node_browser_fields(
        &self,
        entity_id: u32,
        component_id: u64,
        domain: u32,
        category_hash: u32,
    ) {
        if !self.can_operate_node_browser() {
            return;
        }
        if let Some(zenoh) = self.zenoh.as_ref() {
            for (field_id, val) in [
                (alchemy_protocol::edit_field_id::NODE_BROWSER_DOMAIN, domain),
                (
                    alchemy_protocol::edit_field_id::NODE_BROWSER_CATEGORY_HASH,
                    category_hash,
                ),
            ] {
                if let Err(err) = crate::spatial_lens::inspector_edit::publish_set_component_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    component_id,
                    field_id,
                    alchemy_shared_sim::PropValue::U32(val),
                    Vec::new(),
                ) {
                    log::warn!("node_browser field sync failed: {err:#}");
                }
            }
        }
    }

    pub(super) fn dispatch_spawn_formula_node_prefab(
        &self,
        prefab: alchemy_protocol::EditSpawnPrefab,
    ) {
        let can_edit = self.ui.state.room_save_live()
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        if !can_edit {
            return;
        }
        if let Some(zenoh) = self.zenoh.as_ref() {
            if let Err(err) =
                crate::node_browser::publish_spawn_shared_node_browser(&self.shared, zenoh, prefab)
            {
                log::warn!("flux_tool formula node spawn failed: {err:#}");
            }
        }
    }
}
