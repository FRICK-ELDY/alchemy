//! Device-agnostic runtime controller for the shared spatial `NodeBrowser` panel (s-1059).
//!
//! Guarantees:
//! - Tracks the live shared `ComponentKind::NodeBrowser` Slot from [`SceneStore`], resolves its
//!   zero-lag display pose (including Grab prediction via [`SharedState::canvas_display_pose`]),
//!   and packs its [`AdaptedLayout`] into [`SpatialLensGpu`] upload buffers via [`DashPanelPack`].
//! - Performs exact ray-plane intersection via [`ray_dash_canvas_uv`] and dispatches clicks
//!   through [`hit_test_node_browser`] with fail-closed `can_operate` gating.
//! - Builds fail-closed `FluxTool` Primary [`EditSpawnPrefab`] payloads for the selected catalog
//!   node via [`build_formula_node_spawn_prefab`].
//!
//! Non-guarantees:
//! - Network publishing (handled by the caller's `SpatialLensCommand` dispatcher).

use alchemy_protocol::{edit_field_id as fid, EditSpawnPrefab};
use alchemy_shared_sim::{ComponentKind, NodeDomain, PropValue, SceneStore};
use glam::{Mat4, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::ray_dash_canvas_uv;
use crate::sync::epoch_view::DisplayFrame;
use crate::system_ui::dash_panel::DashPanelPack;
use crate::system_ui::paint::AdaptedLayout;
use crate::world_hit::Ray;

use super::layout::{
    build_node_browser_view, hit_test_node_browser, NodeBrowserHitAction, NodeBrowserHitRegion,
    PANEL_H, PANEL_W,
};
use super::prefab::{build_node_spawn_prefab, NodeSpawnAuthContext};
use super::spawn::{
    find_live_node_browser_slot, NODE_BROWSER_DEFAULT_HEIGHT_M, NODE_BROWSER_DEFAULT_RES_X,
    NODE_BROWSER_DEFAULT_RES_Y, NODE_BROWSER_DEFAULT_WIDTH_M,
};
use super::state::NodeBrowserState;

/// Resolved panel transform and physical dimensions for a live shared `NodeBrowser` Slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedNodeBrowserPose {
    pub world_matrix: Mat4,
    pub width_m: f32,
    pub height_m: f32,
    pub width_px: f32,
    pub height_px: f32,
}

impl ResolvedNodeBrowserPose {
    fn hit_header(&self) -> GpuPanelHeader {
        GpuPanelHeader {
            world_matrix: self.world_matrix.to_cols_array_2d(),
            dimensions: [self.width_px, self.height_px, self.width_m, self.height_m],
            prim_start_index: 0,
            prim_count: 0,
            lod_level: 0,
            _pad: 0,
        }
    }
}

/// Result of a primary pointer click on the shared `NodeBrowser` spatial panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeBrowserClickOutcome {
    /// Local-only state updated (e.g. search cleared) without needing a shared component write.
    Handled,
    /// Click landed on the panel, but the caller lacked `OPERATE_INSPECTOR` / write permission.
    Denied,
    /// Selected a catalog node card for `FluxTool` Primary spatial spawning.
    Selected(&'static str),
    /// Shared `NodeBrowser` component fields (`domain`, `category_hash`) should be synced.
    SyncFields {
        entity_id: u32,
        component_id: u64,
        domain: u32,
        category_hash: u32,
    },
    /// User clicked the panel Close button; despawn the shared `NodeBrowser` Slot.
    DespawnSlot { entity_id: u32 },
}

/// Device-agnostic controller managing the shared `NodeBrowser` panel across Desktop and XR.
#[derive(Debug)]
pub struct NodeBrowserController {
    /// Interactive catalog navigation and selection state.
    pub state: NodeBrowserState,
    bound_slot_entity_id: Option<u32>,
    bound_component_id: Option<u64>,
    closing_slot_entity_id: Option<u32>,
    last_synced_domain: Option<NodeDomain>,
    last_room_id: String,
    view: AdaptedLayout,
    hits: Vec<NodeBrowserHitRegion>,
    dirty: bool,
    last_pose: Option<ResolvedNodeBrowserPose>,
}

impl Default for NodeBrowserController {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeBrowserController {
    /// Construct a fresh, closed [`NodeBrowserController`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: NodeBrowserState::new(),
            bound_slot_entity_id: None,
            bound_component_id: None,
            closing_slot_entity_id: None,
            last_synced_domain: None,
            last_room_id: String::new(),
            view: AdaptedLayout::default(),
            hits: Vec::new(),
            dirty: true,
            last_pose: None,
        }
    }

    /// Clear all panel state (including selected node key) on room switch or leave.
    pub fn reset(&mut self) {
        self.state = NodeBrowserState::new();
        self.bound_slot_entity_id = None;
        self.bound_component_id = None;
        self.closing_slot_entity_id = None;
        self.last_synced_domain = None;
        self.hits.clear();
        self.dirty = true;
        self.last_pose = None;
    }

    /// True when a live shared `NodeBrowser` Slot is bound and has a finite resolved pose.
    #[inline]
    #[must_use]
    pub fn is_visible(&self) -> bool {
        self.bound_slot_entity_id.is_some() && self.last_pose.is_some()
    }

    /// Bound live `NodeBrowser` Slot entity ID, if any.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn bound_slot_entity_id(&self) -> Option<u32> {
        self.bound_slot_entity_id
    }

    /// Synchronize bound Slot, domain field, and display pose from the current [`SceneStore`].
    pub fn sync_from_scene(
        &mut self,
        shared: &SharedState,
        scene: &SceneStore,
        display: Option<&DisplayFrame>,
        space_transform: Mat4,
    ) {
        let room_id = shared.get_room_id();
        if room_id.as_ref() != self.last_room_id {
            self.last_room_id.clear();
            self.last_room_id.push_str(room_id.as_ref());
            self.reset();
        }
        let slot_eid = find_live_node_browser_slot(scene);
        if self.closing_slot_entity_id.is_some() && slot_eid != self.closing_slot_entity_id {
            self.closing_slot_entity_id = None;
        }
        let Some(slot_eid) = slot_eid.filter(|&eid| self.closing_slot_entity_id != Some(eid))
        else {
            self.bound_slot_entity_id = None;
            self.bound_component_id = None;
            self.last_synced_domain = None;
            self.last_pose = None;
            self.state.set_open(false);
            return;
        };

        let nb_comp = scene
            .entity_components(slot_eid)
            .find(|c| c.attached && c.enabled && c.kind == ComponentKind::NodeBrowser);
        let Some(nb_comp) = nb_comp else {
            self.bound_slot_entity_id = None;
            self.bound_component_id = None;
            self.last_synced_domain = None;
            self.last_pose = None;
            self.state.set_open(false);
            return;
        };

        let slot_changed = self.bound_slot_entity_id != Some(slot_eid);
        self.bound_slot_entity_id = Some(slot_eid);
        self.bound_component_id = Some(nb_comp.id);
        self.state.set_open(true);

        let scene_domain = match scene.component_property(nb_comp.id, fid::NODE_BROWSER_DOMAIN) {
            Some(PropValue::U32(raw)) => NodeDomain::from_u32(*raw).unwrap_or(NodeDomain::Formula),
            _ => NodeDomain::Formula,
        };
        if slot_changed || self.last_synced_domain != Some(scene_domain) {
            self.state.set_domain(scene_domain);
            self.last_synced_domain = Some(scene_domain);
            self.dirty = true;
        }

        self.last_pose =
            resolve_node_browser_slot_pose(shared, scene, display, slot_eid, space_transform);
    }

    /// Pack the `NodeBrowser` panel into `SpatialLensGpu` upload buffers when visible.
    ///
    /// Returns `true` when a panel header was appended.
    pub fn pack_panel(
        &mut self,
        dash_pack: &mut DashPanelPack,
        upload_headers: &mut Vec<GpuPanelHeader>,
        upload_prims: &mut Vec<GpuUiPrim>,
        boards_tier2_begun: &mut bool,
    ) -> bool {
        let Some(pose) = self.last_pose else {
            return false;
        };
        if self.dirty || self.view.paint.prims.is_empty() {
            self.hits = build_node_browser_view(&self.state, &mut self.view);
            self.dirty = false;
        }
        if !*boards_tier2_begun {
            dash_pack.begin_boards_tier2_frame();
            *boards_tier2_begun = true;
        }
        let prim_start = upload_prims.len() as u32;
        let panel_index = upload_headers.len() as u16;
        let header = crate::system_ui::paint::pack_board_layout(
            &self.view,
            PANEL_W,
            PANEL_H,
            pose.width_m,
            pose.height_m,
            pose.world_matrix,
            panel_index,
            prim_start,
            &mut dash_pack.tier2_boards,
            &mut dash_pack.prims,
            &mut dash_pack.spans,
        );
        upload_headers.push(header);
        upload_prims.extend_from_slice(&dash_pack.prims);
        true
    }

    /// Intersect `ray` (in the same coordinate space as `space_transform`) with the bound panel.
    ///
    /// Returns `(hit_distance_t, px, py)` in logical panel pixels (`0..PANEL_W`, `0..PANEL_H`).
    #[must_use]
    pub fn pick_ray(&self, ray: Ray) -> Option<(f32, f32, f32)> {
        let pose = self.last_pose?;
        let (t, raw_px, raw_py) = ray_dash_canvas_uv(ray, &pose.hit_header())?;
        let px = raw_px * (PANEL_W / pose.width_px.max(1.0));
        let py = raw_py * (PANEL_H / pose.height_px.max(1.0));
        if !t.is_finite() || !px.is_finite() || !py.is_finite() {
            return None;
        }
        Some((t, px, py))
    }

    /// Process a primary click ray against the panel.
    ///
    /// Returns `None` if the ray misses the panel. Returns `Some(Denied)` fail-closed when the ray
    /// hits the panel but `can_operate` is `false`.
    pub fn handle_primary_click(
        &mut self,
        ray: Ray,
        can_operate: bool,
    ) -> Option<NodeBrowserClickOutcome> {
        let (_, px, py) = self.pick_ray(ray)?;
        if !can_operate {
            return Some(NodeBrowserClickOutcome::Denied);
        }
        if self.dirty || self.hits.is_empty() {
            self.hits = build_node_browser_view(&self.state, &mut self.view);
            self.dirty = false;
        }
        let Some(action) = hit_test_node_browser(&self.hits, px, py).cloned() else {
            return Some(NodeBrowserClickOutcome::Handled);
        };
        let slot_eid = self.bound_slot_entity_id?;
        let comp_id = self.bound_component_id?;

        match action {
            NodeBrowserHitAction::SelectDomain(domain) => {
                self.state.set_domain(domain);
                self.last_synced_domain = Some(domain);
                self.dirty = true;
                Some(NodeBrowserClickOutcome::SyncFields {
                    entity_id: slot_eid,
                    component_id: comp_id,
                    domain: domain as u32,
                    category_hash: self.state.category_path_hash(),
                })
            }
            NodeBrowserHitAction::Breadcrumb(depth) => {
                self.state.navigate_to_depth(depth);
                self.dirty = true;
                Some(NodeBrowserClickOutcome::SyncFields {
                    entity_id: slot_eid,
                    component_id: comp_id,
                    domain: self.state.domain() as u32,
                    category_hash: self.state.category_path_hash(),
                })
            }
            NodeBrowserHitAction::EnterCategory(seg) => {
                if self.state.enter_category(seg) {
                    self.dirty = true;
                    Some(NodeBrowserClickOutcome::SyncFields {
                        entity_id: slot_eid,
                        component_id: comp_id,
                        domain: self.state.domain() as u32,
                        category_hash: self.state.category_path_hash(),
                    })
                } else {
                    Some(NodeBrowserClickOutcome::Handled)
                }
            }
            NodeBrowserHitAction::SelectNode(key) => {
                if self.state.selected_key() == Some(key) {
                    self.state.clear_selection();
                    self.dirty = true;
                    Some(NodeBrowserClickOutcome::Handled)
                } else if self.state.select_node(key) {
                    self.dirty = true;
                    Some(NodeBrowserClickOutcome::Selected(key))
                } else {
                    Some(NodeBrowserClickOutcome::Handled)
                }
            }
            NodeBrowserHitAction::ClearSearch => {
                self.state.clear_search();
                self.dirty = true;
                Some(NodeBrowserClickOutcome::Handled)
            }
            NodeBrowserHitAction::Close => {
                self.closing_slot_entity_id = Some(slot_eid);
                self.bound_slot_entity_id = None;
                self.bound_component_id = None;
                self.last_pose = None;
                self.state.clear_selection();
                self.state.set_open(false);
                Some(NodeBrowserClickOutcome::DespawnSlot {
                    entity_id: slot_eid,
                })
            }
        }
    }

    /// Build a fail-closed `EditSpawnPrefab` for the currently selected catalog node at `world_pos`.
    #[must_use]
    pub fn build_flux_primary_spawn_prefab(
        &self,
        scene: &SceneStore,
        world_pos: Vec3,
        packing_root_entity_id: Option<u32>,
        auth: NodeSpawnAuthContext,
    ) -> Option<EditSpawnPrefab> {
        let entry = self.state.selected_entry()?;
        build_node_spawn_prefab(scene, entry, world_pos, packing_root_entity_id, auth)
    }
}

fn read_canvas_f32(
    scene: &SceneStore,
    canvas_cid: Option<u64>,
    key: u32,
    min: f32,
    max: f32,
    default: f32,
) -> f32 {
    let Some(cid) = canvas_cid else {
        return default;
    };
    match scene.component_property(cid, key) {
        Some(PropValue::F32(v)) if v.is_finite() => v.clamp(min, max),
        _ => default,
    }
}

fn resolve_store_pose_fallback(
    scene: &SceneStore,
    entity_id: u32,
) -> Option<(Vec3, glam::Quat, f32, f32)> {
    let f = |key: u32, default: f32| match scene.property(entity_id, key) {
        Some(PropValue::F32(v)) if v.is_finite() => *v,
        _ => default,
    };
    let pos = Vec3::new(f(fid::POS_X, 0.0), f(fid::POS_Y, 0.0), f(fid::POS_Z, 0.0));
    if !pos.is_finite() {
        return None;
    }
    let rot = match scene.property(entity_id, fid::ROT_QUAT) {
        Some(PropValue::F32x4([x, y, z, w])) => glam::Quat::from_xyzw(*x, *y, *z, *w),
        _ => glam::Quat::IDENTITY,
    };
    let rot = if rot.is_finite() && rot.length_squared() > 1e-8 {
        rot.normalize()
    } else {
        glam::Quat::IDENTITY
    };
    let sx = f(fid::SCALE_X, 1.0).abs().clamp(1e-3, 100.0);
    let sy = f(fid::SCALE_Y, 1.0).abs().clamp(1e-3, 100.0);
    Some((pos, rot, sx, sy))
}

fn resolve_node_browser_slot_pose(
    shared: &SharedState,
    scene: &SceneStore,
    display: Option<&DisplayFrame>,
    entity_id: u32,
    space_transform: Mat4,
) -> Option<ResolvedNodeBrowserPose> {
    let (pos, rot, sx, sy) = if let Some(pose) = shared.canvas_display_pose(entity_id, display) {
        let pos = Vec3::new(pose.x, pose.y, pose.z);
        if !pos.is_finite() {
            return None;
        }
        let q = glam::Quat::from_xyzw(pose.qx, pose.qy, pose.qz, pose.qw);
        let rot = if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            glam::Quat::IDENTITY
        };
        let clamp_s = |v: f32| {
            if v.is_finite() {
                v.abs().clamp(1e-3, 100.0)
            } else {
                1.0
            }
        };
        (pos, rot, clamp_s(pose.sx), clamp_s(pose.sy))
    } else {
        resolve_store_pose_fallback(scene, entity_id)?
    };
    let canvas_cid = scene
        .entity_components(entity_id)
        .find(|c| c.attached && c.enabled && c.kind == ComponentKind::Canvas)
        .map(|c| c.id);
    let read_dim = |k, lo, hi, def| read_canvas_f32(scene, canvas_cid, k, lo, hi, def);
    let base_w = read_dim(
        fid::UI_CANVAS_WIDTH_M,
        0.05,
        20.0,
        NODE_BROWSER_DEFAULT_WIDTH_M,
    );
    let base_h = read_dim(
        fid::UI_CANVAS_HEIGHT_M,
        0.05,
        20.0,
        NODE_BROWSER_DEFAULT_HEIGHT_M,
    );
    let width_px = read_dim(
        fid::UI_CANVAS_RES_X,
        64.0,
        4096.0,
        NODE_BROWSER_DEFAULT_RES_X,
    );
    let height_px = read_dim(
        fid::UI_CANVAS_RES_Y,
        64.0,
        4096.0,
        NODE_BROWSER_DEFAULT_RES_Y,
    );

    let world_mat = Mat4::from_rotation_translation(rot.normalize(), pos);
    let composed = space_transform * world_mat;
    if !composed.is_finite() {
        return None;
    }
    let (space_scale, panel_rot, panel_pos) = composed.to_scale_rotation_translation();
    let space_sx = space_scale.x.abs();
    let space_sy = space_scale.y.abs();
    if !panel_pos.is_finite()
        || !panel_rot.is_finite()
        || panel_rot.length_squared() <= 1e-8
        || !space_sx.is_finite()
        || !space_sy.is_finite()
        || space_sx <= 1e-6
        || space_sy <= 1e-6
    {
        return None;
    }
    let panel_matrix = Mat4::from_rotation_translation(panel_rot.normalize(), panel_pos);
    let width_m = base_w * sx * space_sx;
    let height_m = base_h * sy * space_sy;
    if !width_m.is_finite() || !height_m.is_finite() || width_m <= 1e-6 || height_m <= 1e-6 {
        return None;
    }
    Some(ResolvedNodeBrowserPose {
        world_matrix: panel_matrix,
        width_m,
        height_m,
        width_px,
        height_px,
    })
}
