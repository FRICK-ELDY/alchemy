//! Extension probing, controller model state polling, rig composition, and incremental
//! throttled cache management for `XR_EXT_render_model`.
//!
//! Guarantees: throttled incremental refresh without tearing down healthy models every frame;
//! explicit handle cleanup via [`RenderModelCache::clear`].
//! Non-guarantees: raw OpenXR asset enumeration/fetching (see [`super::ffi`]).

use std::collections::HashSet;
use std::ptr;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use glam::{Mat4, Quat, Vec3};
use openxr as xr;
use openxr::sys;

use crate::mesh::{CpuTexturedMesh, RigNode};

use super::ffi::{enumerate_ids, load_one};

/// Min gap between refresh attempts while assets/ids are still settling.
const RETRY_INTERVAL: Duration = Duration::from_millis(500);

/// Whether the instance was created with both render-model extensions.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderModelExtSupport {
    pub enabled: bool,
}

/// Probe available extensions and set flags on `ExtensionSet` when both EXTs exist.
pub fn enable_if_available(
    available: &xr::ExtensionSet,
    enabled: &mut xr::ExtensionSet,
) -> RenderModelExtSupport {
    if available.ext_render_model && available.ext_interaction_render_model {
        // OpenXR 1.0 API version needs EXT_uuid for UuidEXT.
        if available.ext_uuid {
            enabled.ext_uuid = true;
        }
        enabled.ext_render_model = true;
        enabled.ext_interaction_render_model = true;
        log::info!("OpenXR: enabling XR_EXT_render_model + XR_EXT_interaction_render_model");
        RenderModelExtSupport { enabled: true }
    } else {
        log::warn!(
            "OpenXR: render model EXTs unavailable (render_model={}, interaction={}); controllers will not draw",
            available.ext_render_model,
            available.ext_interaction_render_model
        );
        RenderModelExtSupport { enabled: false }
    }
}

pub struct ControllerModel {
    pub id: sys::RenderModelIdEXT,
    pub(super) handle: sys::RenderModelEXT,
    /// Destroyed with Space Drop.
    pub space: xr::Space,
    pub mesh: CpuTexturedMesh,
    /// Reused buffer for `xrGetRenderModelStateEXT` (length = animatable count).
    pub(super) node_states: Vec<sys::RenderModelNodeStateEXT>,
    /// Scratch worlds/visibility filled by [`ControllerModel::compose_node_worlds`].
    pub(super) worlds: Vec<Mat4>,
    pub(super) visible: Vec<bool>,
}

impl ControllerModel {
    fn destroy_handle(&self, instance: &xr::Instance) {
        if let Some(fp) = instance.exts().ext_render_model.as_ref() {
            // Safety: handle created on this instance; destroy once.
            unsafe {
                let _ = (fp.destroy_render_model)(self.handle);
            }
        }
    }

    /// Poll animatable node poses for `display_time`. No-op when count is 0.
    pub fn poll_state(&mut self, instance: &xr::Instance, display_time: xr::Time) -> Result<()> {
        if self.node_states.is_empty() {
            return Ok(());
        }
        let Some(rm) = instance.exts().ext_render_model.as_ref() else {
            return Ok(());
        };
        let get_info = sys::RenderModelStateGetInfoEXT {
            ty: sys::RenderModelStateGetInfoEXT::TYPE,
            next: ptr::null(),
            display_time,
        };
        let mut state = sys::RenderModelStateEXT {
            ty: sys::RenderModelStateEXT::TYPE,
            next: ptr::null_mut(),
            node_state_count: self.node_states.len() as u32,
            node_states: self.node_states.as_mut_ptr(),
        };
        // Safety: handle valid; buffer sized to animatableNodeCount.
        let r = unsafe { (rm.get_render_model_state)(self.handle, &get_info, &mut state) };
        if r.into_raw() < 0 {
            bail!("xrGetRenderModelStateEXT: {r:?}");
        }
        Ok(())
    }

    /// Compose node worlds and visibility from asset locals + last polled states.
    /// Returns slices into internal scratch (valid until next compose/poll that grows).
    pub fn compose_node_worlds(&mut self) -> (&[Mat4], &[bool]) {
        let n = self.mesh.nodes.len();
        self.worlds.resize(n, Mat4::IDENTITY);
        self.visible.resize(n, true);

        for (i, node) in self.mesh.nodes.iter().enumerate() {
            let (local, self_vis) = local_and_visibility(node, &self.node_states);
            let parent_vis = node.parent.map(|p| self.visible[p]).unwrap_or(true);
            self.visible[i] = parent_vis && self_vis;
            let parent_world = node
                .parent
                .map(|p| self.worlds[p])
                .unwrap_or(Mat4::IDENTITY);
            self.worlds[i] = parent_world * local;
        }

        (&self.worlds, &self.visible)
    }

    /// Last [`Self::compose_node_worlds`] scratch (immutable; for stereo dual-eye reuse).
    pub fn composed_node_worlds(&self) -> (&[Mat4], &[bool]) {
        (&self.worlds, &self.visible)
    }
}

fn local_and_visibility(node: &RigNode, states: &[sys::RenderModelNodeStateEXT]) -> (Mat4, bool) {
    match node.anim_index {
        Some(ai) => {
            let Some(st) = states.get(ai as usize) else {
                return (node.asset_local, true);
            };
            let pose = st.node_pose;
            let (pos, ori) = (
                Vec3::new(pose.position.x, pose.position.y, pose.position.z),
                Quat::from_xyzw(
                    pose.orientation.x,
                    pose.orientation.y,
                    pose.orientation.z,
                    pose.orientation.w,
                ),
            );
            (
                Mat4::from_rotation_translation(ori, pos),
                st.is_visible.into(),
            )
        }
        None => (node.asset_local, true),
    }
}

pub struct RenderModelCache {
    support: RenderModelExtSupport,
    /// Re-enumerate after FOCUSED / InteractionRenderModelsChanged / pending assets.
    dirty: bool,
    /// Bumped only when the set of GPU-visible meshes changes.
    pub generation: u64,
    models: Vec<ControllerModel>,
    last_attempt: Option<Instant>,
}

impl RenderModelCache {
    pub fn new(support: RenderModelExtSupport) -> Self {
        Self {
            support,
            dirty: support.enabled,
            generation: 0,
            models: Vec::new(),
            last_attempt: None,
        }
    }

    pub fn models(&self) -> &[ControllerModel] {
        &self.models
    }

    pub fn models_mut(&mut self) -> &mut [ControllerModel] {
        &mut self.models
    }

    pub fn mark_dirty(&mut self) {
        if self.support.enabled {
            self.dirty = true;
        }
    }

    /// Incremental, throttled refresh. Does not tear down working models every frame.
    pub fn refresh_if_dirty<G>(&mut self, session: &xr::Session<G>) -> Result<()> {
        if !self.support.enabled || !self.dirty {
            return Ok(());
        }
        if let Some(t) = self.last_attempt {
            if t.elapsed() < RETRY_INTERVAL {
                return Ok(());
            }
        }
        self.last_attempt = Some(Instant::now());

        let instance = session.instance();
        let Some(rm) = instance.exts().ext_render_model.as_ref() else {
            self.dirty = false;
            return Ok(());
        };
        let Some(irm) = instance.exts().ext_interaction_render_model.as_ref() else {
            self.dirty = false;
            return Ok(());
        };

        // Safety: session live; two-call enumerate with vector sized to count.
        let ids = unsafe { enumerate_ids(session, irm)? };
        if ids.is_empty() {
            log::debug!("XR render models: enumerate returned 0 ids (will retry)");
            // Stay dirty; throttle prevents a spin.
            return Ok(());
        }

        let want: HashSet<u64> = ids.iter().map(|id| id.into_raw()).collect();
        let have: HashSet<u64> = self.models.iter().map(|m| m.id.into_raw()).collect();

        if have == want {
            self.dirty = false;
            return Ok(());
        }

        // Drop models the runtime no longer lists.
        let mut kept = Vec::with_capacity(self.models.len());
        let mut removed = false;
        for m in self.models.drain(..) {
            if want.contains(&m.id.into_raw()) {
                kept.push(m);
            } else {
                m.destroy_handle(instance);
                removed = true;
            }
        }
        self.models = kept;

        let have_now: HashSet<u64> = self.models.iter().map(|m| m.id.into_raw()).collect();
        let mut added = false;
        let mut pending = false;
        for id in ids {
            if have_now.contains(&id.into_raw()) {
                continue;
            }
            // Safety: session + EXT function pointers valid; callee destroys handles on failure.
            match unsafe { load_one(session, rm, id) } {
                Ok(Some(model)) => {
                    let textured = model
                        .mesh
                        .submeshes
                        .iter()
                        .filter(|s| s.base_color.is_some())
                        .count();
                    log::info!(
                        "XR render model loaded ({} verts, {} submeshes, {} textured, {} anim nodes, {} rig nodes)",
                        model.mesh.vertex_count(),
                        model.mesh.submeshes.len(),
                        textured,
                        model.node_states.len(),
                        model.mesh.nodes.len()
                    );
                    self.models.push(model);
                    added = true;
                }
                Ok(None) => {
                    pending = true;
                }
                Err(err) => {
                    log::warn!("XR render model load failed: {err:#}");
                }
            }
        }

        if added || removed {
            self.generation = self.generation.wrapping_add(1);
        }

        if pending {
            // Keep retrying for unavailable assets; do not rebuild what we already have.
            self.dirty = true;
        } else {
            self.dirty = false;
            log::info!("XR render models: {} ready", self.models.len());
        }
        Ok(())
    }

    pub fn clear(&mut self, instance: &xr::Instance) {
        for m in self.models.drain(..) {
            m.destroy_handle(instance);
            drop(m.space);
        }
        self.generation = self.generation.wrapping_add(1);
    }
}

impl Drop for RenderModelCache {
    fn drop(&mut self) {
        // Callers should `clear` before destroying the session when possible.
        self.models.clear();
    }
}
