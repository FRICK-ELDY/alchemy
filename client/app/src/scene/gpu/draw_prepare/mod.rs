//! Phase-1 draw preparation: uniform packing, distance LOD hysteresis, presence outlines,
//! and per-submesh material routing (s-1046 / s-1103).
//!
//! Guarantees:
//! - Non-leaf wiring + top-level orchestration (`prepare_draw_lists`).
//! - Packs all mesh, static-mesh (per-submesh), procedural-shape, and remote-avatar uniforms
//!   into the dynamic-offset staging buffer without locking `shared.world` or allocating
//!   per-frame `Vec`s.
//!
//! Non-guarantees: render pass command encoding (see `draw_pass`).

mod meshes;
mod primitives;
mod skinned;

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use super::init::SceneGpu;
use super::uniform_pool::sort_back_to_front_by_dist_sq;

#[derive(Default)]
pub(super) struct MeshLodCache {
    pub(super) pass_gen: u64,
    pub(super) entries: HashMap<u32, (crate::asset_decode_budget::MeshLodLevel, u64)>,
}

/// Map co-editing SoftLease presence classification into `Uniforms::opacity[2]` (S10).
#[inline]
pub(crate) fn presence_outline_mode(
    kind: Option<crate::sync::soft_lease_hint::CoeditPresenceKind>,
) -> f32 {
    match kind {
        None => 0.0,
        Some(crate::sync::soft_lease_hint::CoeditPresenceKind::SelfEditing) => 1.0,
        Some(crate::sync::soft_lease_hint::CoeditPresenceKind::PeerEditing) => 2.0,
    }
}

/// Target pass selecting uniform buffer pool, mirror winding, and local avatar view mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::scene::gpu) enum DrawPassKind {
    Main,
    Mirror,
}

impl SceneGpu {
    /// Refresh per-draw-call shared frame state (co-editing presence hints + Toon bind-group
    /// cache frame gate) **before** any pass (`planar-mirror-pass` or main `scene-pass`) runs
    /// so mirror and main passes observe identical texture bindings and presence outlines.
    pub(super) fn begin_frame_draw_state(&mut self) {
        let local_actor_id = self.shared.local_actor_id();
        if let Ok(mut hints) = self.shared.soft_lease_hints.lock() {
            hints.fill_active_presence(
                std::time::Instant::now(),
                local_actor_id,
                &mut self.coedit_presence_buf,
            );
        } else {
            self.coedit_presence_buf.clear();
        }
        self.toon_bg_cache.begin_frame();
    }

    /// Phase 1 (before render pass): pack all uniforms into the dynamic-offset pool with zero
    /// fixed 16-slot cap and zero `shared.world` reads inside `draw_world` (S23 / s-1103 / s-1094).
    ///
    /// # Precondition
    /// Callers must call [`Self::begin_frame_draw_state`] once before mirror / main preparation.
    pub(super) fn prepare_draw_lists(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        highlight_entity: Option<u32>,
        active_mirror_entity: Option<u32>,
    ) {
        self.draw_uniforms.begin_pass();
        self.draw_cache.mesh_draws.clear();
        self.draw_cache.static_mesh_draws.clear();
        self.draw_cache.pbs_box_draws.clear();
        self.draw_cache.dual_ast_box_draws.clear();
        self.draw_cache.toon_box_draws.clear();
        self.draw_cache.transparent_draws.clear();
        self.draw_cache.remote_draws.clear();
        self.draw_cache.avatar_rig_draws.clear();
        self.draw_cache.skinned_draws.clear();
        self.draw_cache.active_mirror_draw = None;

        self.mesh_lod_state.pass_gen = self.mesh_lod_state.pass_gen.wrapping_add(1);
        let pass_gen = self.mesh_lod_state.pass_gen;

        if !self.empty_shell {
            self.prepare_world_mesh_draws(view_proj, camera_pos, pass_gen);
        }
        self.prepare_static_mesh_draws(view_proj, camera_pos, highlight_entity, pass_gen);
        self.mesh_lod_state
            .entries
            .retain(|_, (_, gen)| *gen == pass_gen);

        self.prepare_procedural_draws(
            view_proj,
            camera_pos,
            highlight_entity,
            active_mirror_entity,
        );
        self.prepare_remote_draws(view_proj, camera_pos, DrawPassKind::Main);
        self.prepare_avatar_rig_draws(view_proj, camera_pos, DrawPassKind::Main);
        self.prepare_skinned_avatar_draws(view_proj, camera_pos, DrawPassKind::Main);

        // Sort Transparent-pass Toon draws back-to-front by squared camera distance (s-1046).
        sort_back_to_front_by_dist_sq(&mut self.draw_cache.transparent_draws, |d| d.dist_sq);

        // Single batched upload (auto-growing GPU buffer when slot_count > capacity).
        self.draw_uniforms.upload(
            &self.device,
            &self.queue,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );
    }
}
