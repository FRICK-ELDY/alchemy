//! XR `NodeBrowser` shared panel spawn, primary click routing, and `FluxTool` Primary spatial
//! `FormulaNode` spawn (s-1059).
//!
//! Guarantees:
//! - Enforces `xr_can_create_entity(shared) && can_operate_shared_inspector(shared) && !read_only`
//!   before queueing `SpatialLensCommand::SpawnSharedNodeBrowser` or applying panel clicks.
//! - Emits only discrete `SpatialLensCommand` entries onto `shared.spatial_lens_commands`.
//!
//! Non-guarantees:
//! - Direct Zenoh transport publishing (handled by the Desktop/session command drainer).

use alchemy_protocol::sim_capability::EDIT_SCENE;
use alchemy_shared_sim::NodeDomain;
use glam::{Mat4, Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::laser::ray_to_world;
use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::node_browser::{NodeBrowserClickOutcome, NodeSpawnAuthContext};
use crate::scene::SharedState;
use crate::spatial_lens::SpatialLensCommand;
use crate::tools::CommonToolKind;

impl XrFrameCore {
    /// Flux Tool Context Radial: queue a shared `NodeBrowser` panel spawn in world space (s-1059).
    pub(super) fn handle_xr_flux_open_node_browser(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_owner_aim: Option<(Vec3, Quat)>,
        floor_model: Mat4,
        shared: &SharedState,
    ) {
        let owner = self.context_owner_hand();
        if !self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::FluxTool)
        {
            return;
        }
        let can_spawn = self.xr_can_create_entity(shared)
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_operate_shared_inspector(shared);
        if !can_spawn {
            self.context_radial
                .set_status("Node Browser requires Live edit permission");
            return;
        }
        let stage_ray = match smooth_owner_aim {
            Some((p, o)) => pose_to_ray(p, o),
            None => pose_to_ray(head_pos, head_orient),
        };
        let world_ray = ray_to_world(stage_ray, floor_model);
        let (pos, rot) = crate::spatial_lens::shared_slot::compute_spawn_pose_in_front_of_ray(
            world_ray.origin,
            world_ray.dir,
            1.2,
        );
        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
            q.push(SpatialLensCommand::SpawnSharedNodeBrowser {
                pos,
                rot,
                domain: NodeDomain::Formula,
                category_hash: 0,
            });
            self.context_radial.set_status("Node Browser queued");
            log::info!("XR flux_tool open_node_browser queued hand={owner:?}");
        } else {
            self.context_radial
                .set_status("Node Browser queue unavailable");
            log::warn!("spatial_lens_commands lock poisoned — XR OpenNodeBrowser dropped");
        }
    }

    /// Handle an XR primary trigger rising edge against a live shared `NodeBrowser` panel (s-1059).
    pub(super) fn try_handle_xr_node_browser_click(
        &mut self,
        aim_pose: Option<(Vec3, Quat)>,
        shared: &SharedState,
    ) -> bool {
        if !self.node_browser.is_visible() {
            return false;
        }
        let Some((p, o)) = aim_pose else {
            return false;
        };
        let stage_ray = pose_to_ray(p, o);
        let can_operate = self.xr_can_create_entity(shared)
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_operate_shared_inspector(shared);
        let Some(outcome) = self
            .node_browser
            .handle_primary_click(stage_ray, can_operate)
        else {
            return false;
        };
        match outcome {
            NodeBrowserClickOutcome::Handled | NodeBrowserClickOutcome::Denied => {}
            NodeBrowserClickOutcome::Selected(key) => {
                log::info!("XR node_browser selected key={key}");
            }
            NodeBrowserClickOutcome::SyncFields {
                entity_id,
                component_id,
                domain,
                category_hash,
            } => {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.push(SpatialLensCommand::SyncNodeBrowserFields {
                        entity_id,
                        component_id,
                        domain,
                        category_hash,
                    });
                }
            }
            NodeBrowserClickOutcome::DespawnSlot { entity_id } => {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.push(SpatialLensCommand::DespawnSharedNodeBrowser { entity_id });
                }
            }
        }
        true
    }

    /// Spawn the selected `NodeBrowser` `FormulaNode` at the XR `FluxTool` laser tip (s-1059).
    pub(super) fn try_spawn_xr_flux_node_at_hand(
        &mut self,
        hand: HandSide,
        aim_pose: Option<(Vec3, Quat)>,
        world_hit_t: Option<f32>,
        floor_model: Mat4,
        shared: &SharedState,
    ) -> bool {
        if self.node_browser.state.selected_entry().is_none() {
            return false;
        }
        let Some((p, o)) = aim_pose else {
            return false;
        };
        let world_ray = ray_to_world(pose_to_ray(p, o), floor_model);
        let dist = world_hit_t.map_or(1.5, |t| (t - 0.25).clamp(0.4, 3.0));
        let world_pos = world_ray.origin + world_ray.dir * dist;
        let scene = shared.scene_store.load();
        let edit_caps = if crate::spatial_lens::shared_slot::can_edit_scene_in_room(shared) {
            EDIT_SCENE
        } else {
            0
        };
        let auth = NodeSpawnAuthContext {
            read_only: !self.xr_can_create_entity(shared) || self.lens.state.read_only,
            edit_caps,
            scene_flags: 0,
        };
        let Some(prefab) = self.node_browser.build_flux_primary_spawn_prefab(
            &scene,
            world_pos,
            self.tools.hand(hand).flux_packing_root(),
            auth,
        ) else {
            return false;
        };
        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
            q.push(SpatialLensCommand::SpawnFormulaNodePrefab(prefab));
            true
        } else {
            false
        }
    }
}
