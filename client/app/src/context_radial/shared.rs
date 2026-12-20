//! Shared room `SceneStore` synchronization for Context Radial (`ContextRadialRoot` · s-888).
//!
//! Guarantees:
//! - Builds an atomic `EditSpawnPrefab` rooted at `ComponentKind::ContextRadialRoot` +
//!   `Canvas` with `EDIT_SCOPE_OWNER_SUB = local_sub` so other room peers render the exact
//!   same pose, sectors, labels, and status via `world_ui::UixEngine`.
//! - Leaves crosshair and hover/press highlights as 0-byte local volatile state; resolves
//!   the owner's hovered shared `Button` component ID for O(1) local visual feedback.
//! - Cleans up owned `ContextRadialRoot` entities without polluting Undo history on close,
//!   re-open, and room leave / session end.
//! - Falls back seamlessly to local [`super::ContextRadialUix`] whenever disconnected,
//!   pre-login, `view-only` (`AUTH` rejected), or awaiting initial `SpawnPrefab` commit.
//!
//! Non-guarantees:
//! - Non-owner interaction (blocked by `world_ui::can_interact_with_canvas` and `host-server`
//!   `ContextRadialRoot` ACL) or submenu/tool Install injection.

use alchemy_protocol::{
    edit_field_id as fid, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, ComponentId, ComponentKind, PropValue, SceneStore,
};
use glam::{Quat, Vec3};

use super::state::{context_board_size, ContextItem, ContextRadialState, INNER_RATIO, OUTER_RATIO};
use super::uix::{
    items_match, sanitize_canvas_size, ItemSig, COLOR_BACKDROP_BORDER, COLOR_BACKDROP_FILL,
    COLOR_HUB_BORDER, COLOR_HUB_FILL, COLOR_ITEM_BORDER, COLOR_ITEM_DISABLED_BORDER,
    COLOR_ITEM_DISABLED_FILL, COLOR_ITEM_FILL, COLOR_ITEM_HOVER, COLOR_ITEM_PRESS,
    COLOR_LABEL_DISABLED, COLOR_LABEL_ENABLED, COLOR_STATUS_TEXT, COLOR_TRANSPARENT,
    MAX_RADIAL_ITEMS, RING_RADIUS, SECTOR_SEPARATION_DEG,
};

const CONTEXT_RADIAL_ROOT_NAME: &str = "ContextRadial";
pub(super) const CONTEXT_RADIAL_STATUS_NAME: &str = "ContextRadialStatus";

const LOCAL_EID_ROOT: u32 = 1;
const LOCAL_EID_BACKDROP: u32 = 2;
const LOCAL_EID_RING: u32 = 3;
const LOCAL_EID_ITEM_BASE: u32 = 100;
const LOCAL_EID_HUB: u32 = 200;
const LOCAL_EID_STATUS: u32 = 210;

/// Sync command bridging Desktop direct execution and XR → Desktop queued dispatch (s-888).
#[derive(Clone, Debug)]
pub enum SharedContextRadialCommand {
    OpenOrRebuild {
        center: Vec3,
        orient: Quat,
        canvas_w: f32,
        canvas_h: f32,
        items: Vec<ContextItem>,
        status: String,
    },
    UpdateStatus(String),
    Close,
}

/// Diff tracker that emits minimal [`SharedContextRadialCommand`] transitions on state changes.
#[derive(Clone, Debug, Default)]
pub struct ContextRadialSyncTracker {
    active_shared: bool,
    last_pose: Option<(Vec3, Quat)>,
    last_canvas_size: (f32, f32),
    last_items: Vec<ItemSig>,
    last_status: String,
}

impl ContextRadialSyncTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear tracked state without emitting a command (e.g. when disconnected / after room leave).
    fn reset(&mut self) {
        self.active_shared = false;
        self.last_pose = None;
        self.last_canvas_size = (0.0, 0.0);
        self.last_items.clear();
        self.last_status.clear();
    }

    /// Compare current radial state against the last published shared snapshot and emit a
    /// command only when open/close, board pose, item list, or status changed.
    pub fn poll_command(
        &mut self,
        open: bool,
        can_share: bool,
        board_world: Option<(Vec3, Quat)>,
        state: &ContextRadialState,
    ) -> Option<SharedContextRadialCommand> {
        if !can_share {
            self.reset();
            return None;
        }
        if !open {
            if self.active_shared {
                self.reset();
                return Some(SharedContextRadialCommand::Close);
            }
            return None;
        }
        let (center, orient) = board_world?;
        if !center.is_finite() || !orient.is_finite() || orient.length_squared() <= 1e-8 {
            return None;
        }
        let orient = orient.normalize();
        let canvas_size = sanitize_canvas_size(state.canvas_w, state.canvas_h);
        let items = &state.items[..state.items.len().min(MAX_RADIAL_ITEMS)];

        let pose_changed = match self.last_pose {
            Some((prev_c, prev_o)) => {
                prev_c.distance_squared(center) > 1e-6 || prev_o.dot(orient).abs() < 0.9999
            }
            None => true,
        };
        let structure_changed = !self.active_shared
            || pose_changed
            || self.last_canvas_size != canvas_size
            || !items_match(&self.last_items, items);

        if structure_changed {
            self.active_shared = true;
            self.last_pose = Some((center, orient));
            self.last_canvas_size = canvas_size;
            self.last_items.clear();
            self.last_items.extend(items.iter().map(|it| ItemSig {
                id: it.id,
                label: it.label,
                enabled: it.enabled,
            }));
            self.last_status.clear();
            self.last_status.push_str(&state.status);
            return Some(SharedContextRadialCommand::OpenOrRebuild {
                center,
                orient,
                canvas_w: canvas_size.0,
                canvas_h: canvas_size.1,
                items: items.to_vec(),
                status: state.status.clone(),
            });
        }

        if self.last_status != state.status {
            self.last_status.clear();
            self.last_status.push_str(&state.status);
            return Some(SharedContextRadialCommand::UpdateStatus(
                state.status.clone(),
            ));
        }

        None
    }
}

/// Build an atomic [`EditSpawnPrefab`] representing a shared Context Radial UIX tree rooted at
/// `ComponentKind::ContextRadialRoot` + `Canvas` with `EDIT_SCOPE_OWNER_SUB = owner_sub` (s-888).
pub fn build_shared_context_radial_prefab(
    center: Vec3,
    orient: Quat,
    canvas_w: f32,
    canvas_h: f32,
    items: &[ContextItem],
    status: &str,
    owner_sub: &str,
) -> Option<EditSpawnPrefab> {
    if owner_sub.is_empty()
        || owner_sub.len() > 256
        || owner_sub.trim() != owner_sub
        || owner_sub.chars().any(|c| c.is_control())
    {
        return None;
    }
    if !center.is_finite() || !orient.is_finite() || orient.length_squared() <= 1e-8 {
        return None;
    }
    let orient = orient.normalize();
    let (cw, ch) = sanitize_canvas_size(canvas_w, canvas_h);
    let (bw, bh) = context_board_size(cw, ch);
    let items = &items[..items.len().min(MAX_RADIAL_ITEMS)];

    let mut nodes: Vec<PrefabSpawnNode> = Vec::with_capacity(5 + items.len());
    let mut components: Vec<PrefabSpawnComponent> = Vec::with_capacity(10 + items.len() * 3);
    let mut next_cid: u64 = 1;
    let mut push_comp = |owner: u32, kind: ComponentKind, props: Vec<PrefabSpawnProp>| {
        let cid = next_cid;
        next_cid += 1;
        components.push(PrefabSpawnComponent {
            local_component_id: cid,
            owner_local_id: owner,
            component_kind: kind.as_u16() as u32,
            enabled: true,
            props,
        });
    };

    let mk_node =
        |id: u32, parent: u32, pos: Vec3, rot: Quat, props: Vec<PrefabSpawnProp>| PrefabSpawnNode {
            local_entity_id: id,
            parent_local_id: parent,
            blake3: String::new(),
            x: pos.x as f64,
            y: pos.y as f64,
            z: pos.z as f64,
            qx: rot.x as f64,
            qy: rot.y as f64,
            qz: rot.z as f64,
            qw: rot.w as f64,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props,
        };

    let p_f32 = |k: u32, v: f32| prop_value_to_spawn_proto(k, &PropValue::F32(v));
    let p_f32x4 = |k: u32, v: [f32; 4]| prop_value_to_spawn_proto(k, &PropValue::F32x4(v));
    let p_bool = |k: u32, v: bool| prop_value_to_spawn_proto(k, &PropValue::Bool(v));
    let p_u32 = |k: u32, v: u32| prop_value_to_spawn_proto(k, &PropValue::U32(v));
    let p_bytes = |k: u32, v: &[u8]| prop_value_to_spawn_proto(k, &PropValue::Bytes(v.to_vec()));

    // 1. Root Slot: ContextRadialRoot + Canvas + EDIT_SCOPE_OWNER_SUB = owner_sub.
    nodes.push(mk_node(
        LOCAL_EID_ROOT,
        0,
        center,
        orient,
        vec![
            p_bytes(fid::NODE_NAME, CONTEXT_RADIAL_ROOT_NAME.as_bytes()),
            p_bytes(fid::EDIT_SCOPE_OWNER_SUB, owner_sub.as_bytes()),
        ],
    ));
    push_comp(LOCAL_EID_ROOT, ComponentKind::ContextRadialRoot, vec![]);
    push_comp(
        LOCAL_EID_ROOT,
        ComponentKind::Canvas,
        vec![
            p_f32(fid::UI_CANVAS_WIDTH_M, bw),
            p_f32(fid::UI_CANVAS_HEIGHT_M, bh),
            p_f32(fid::UI_CANVAS_RES_X, cw),
            p_f32(fid::UI_CANVAS_RES_Y, ch),
            p_f32x4(fid::UI_CANVAS_BG_COLOR, COLOR_TRANSPARENT),
            p_bool(fid::UI_CANVAS_INTERACTABLE, true),
        ],
    );

    // 2. Annular backdrop.
    let ring_offsets = [-RING_RADIUS, -RING_RADIUS, RING_RADIUS, RING_RADIUS];
    nodes.push(mk_node(
        LOCAL_EID_BACKDROP,
        LOCAL_EID_ROOT,
        Vec3::ZERO,
        Quat::IDENTITY,
        vec![],
    ));
    push_comp(
        LOCAL_EID_BACKDROP,
        ComponentKind::RectTransform,
        vec![
            p_f32x4(fid::UI_RECT_ANCHORS, [0.5; 4]),
            p_f32x4(fid::UI_RECT_OFFSETS, ring_offsets),
        ],
    );
    push_comp(
        LOCAL_EID_BACKDROP,
        ComponentKind::OutlinedArc,
        vec![
            p_f32(fid::OUTLINED_ARC_START_ANGLE, 0.0),
            p_f32(fid::OUTLINED_ARC_SWEEP_ANGLE, 360.0),
            p_f32(fid::OUTLINED_ARC_INNER_RADIUS, INNER_RATIO),
            p_f32(fid::OUTLINED_ARC_OUTER_RADIUS, OUTER_RATIO),
            p_f32x4(fid::OUTLINED_ARC_FILL_COLOR, COLOR_BACKDROP_FILL),
            p_f32x4(fid::OUTLINED_ARC_BORDER_COLOR, COLOR_BACKDROP_BORDER),
            p_f32(fid::OUTLINED_ARC_BORDER_WIDTH, 1.5),
        ],
    );

    // 3. ArcLayout ring + sector items.
    let n = items.len();
    let slot_arc = if n > 0 { 360.0 / (n as f32) } else { 360.0 };
    let start_angle_deg = 90.0 - 0.5 * slot_arc;
    let separation_deg = if n <= 1 { 0.0 } else { SECTOR_SEPARATION_DEG };

    nodes.push(mk_node(
        LOCAL_EID_RING,
        LOCAL_EID_ROOT,
        Vec3::ZERO,
        Quat::IDENTITY,
        vec![],
    ));
    push_comp(
        LOCAL_EID_RING,
        ComponentKind::RectTransform,
        vec![
            p_f32x4(fid::UI_RECT_ANCHORS, [0.5; 4]),
            p_f32x4(fid::UI_RECT_OFFSETS, ring_offsets),
        ],
    );
    push_comp(
        LOCAL_EID_RING,
        ComponentKind::ArcLayout,
        vec![
            p_f32(fid::ARC_LAYOUT_START_ANGLE, start_angle_deg),
            p_f32(fid::ARC_LAYOUT_TOTAL_ARC, 360.0),
            p_f32(fid::ARC_LAYOUT_SEPARATION, separation_deg),
            p_f32(fid::ARC_LAYOUT_INNER_RADIUS, INNER_RATIO),
            p_f32(fid::ARC_LAYOUT_OUTER_RADIUS, OUTER_RATIO),
            p_bool(fid::ARC_LAYOUT_CLOCKWISE, true),
            p_f32(fid::ARC_LAYOUT_LABEL_RADIUS, 0.0),
        ],
    );

    for (i, item) in items.iter().enumerate() {
        let eid = LOCAL_EID_ITEM_BASE + (i as u32);
        let (fill, border, label_color) = if item.enabled {
            (COLOR_ITEM_FILL, COLOR_ITEM_BORDER, COLOR_LABEL_ENABLED)
        } else {
            (
                COLOR_ITEM_DISABLED_FILL,
                COLOR_ITEM_DISABLED_BORDER,
                COLOR_LABEL_DISABLED,
            )
        };
        nodes.push(mk_node(
            eid,
            LOCAL_EID_RING,
            Vec3::ZERO,
            Quat::IDENTITY,
            vec![],
        ));
        push_comp(
            eid,
            ComponentKind::OutlinedArc,
            vec![
                p_f32x4(fid::OUTLINED_ARC_FILL_COLOR, fill),
                p_f32x4(fid::OUTLINED_ARC_BORDER_COLOR, border),
                p_f32(fid::OUTLINED_ARC_BORDER_WIDTH, 1.5),
            ],
        );
        if item.enabled {
            push_comp(
                eid,
                ComponentKind::Button,
                vec![
                    p_f32x4(fid::UI_BUTTON_HOVER_COLOR, COLOR_ITEM_HOVER),
                    p_f32x4(fid::UI_BUTTON_PRESS_COLOR, COLOR_ITEM_PRESS),
                ],
            );
        }
        push_comp(
            eid,
            ComponentKind::Text,
            vec![
                p_bytes(fid::UI_TEXT_CONTENT, item.label.as_bytes()),
                p_f32x4(fid::UI_TEXT_COLOR, label_color),
                p_f32(fid::UI_TEXT_SIZE, 16.0),
                p_u32(fid::UI_TEXT_ALIGN, 1),
            ],
        );
    }

    // 4. Center hub.
    let hub_r = RING_RADIUS * INNER_RATIO;
    nodes.push(mk_node(
        LOCAL_EID_HUB,
        LOCAL_EID_ROOT,
        Vec3::ZERO,
        Quat::IDENTITY,
        vec![],
    ));
    push_comp(
        LOCAL_EID_HUB,
        ComponentKind::RectTransform,
        vec![
            p_f32x4(fid::UI_RECT_ANCHORS, [0.5; 4]),
            p_f32x4(fid::UI_RECT_OFFSETS, [-hub_r, -hub_r, hub_r, hub_r]),
        ],
    );
    push_comp(
        LOCAL_EID_HUB,
        ComponentKind::Image,
        vec![
            p_f32x4(fid::UI_IMAGE_COLOR, COLOR_HUB_FILL),
            p_f32x4(fid::UI_IMAGE_BORDER_COLOR, COLOR_HUB_BORDER),
            p_f32(fid::UI_IMAGE_BORDER_WIDTH, 2.0),
            p_f32(fid::UI_IMAGE_CORNER_RADIUS, hub_r),
        ],
    );

    // 5. Status banner.
    nodes.push(mk_node(
        LOCAL_EID_STATUS,
        LOCAL_EID_ROOT,
        Vec3::ZERO,
        Quat::IDENTITY,
        vec![p_bytes(
            fid::NODE_NAME,
            CONTEXT_RADIAL_STATUS_NAME.as_bytes(),
        )],
    ));
    push_comp(
        LOCAL_EID_STATUS,
        ComponentKind::RectTransform,
        vec![
            p_f32x4(fid::UI_RECT_ANCHORS, [0.0, 1.0, 1.0, 1.0]),
            p_f32x4(fid::UI_RECT_OFFSETS, [24.0, -48.0, -24.0, -16.0]),
        ],
    );
    push_comp(
        LOCAL_EID_STATUS,
        ComponentKind::Text,
        vec![
            p_bytes(fid::UI_TEXT_CONTENT, status.as_bytes()),
            p_f32x4(fid::UI_TEXT_COLOR, COLOR_STATUS_TEXT),
            p_f32(fid::UI_TEXT_SIZE, 18.0),
            p_u32(fid::UI_TEXT_ALIGN, 1),
        ],
    );

    Some(EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: LOCAL_EID_ROOT,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes,
        components,
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    })
}

/// True when `scene` currently holds a live shared `ContextRadialRoot` owned by `local_sub`.
pub fn has_live_shared_context_radial(scene: &SceneStore, local_sub: Option<&str>) -> bool {
    local_sub.is_some_and(|sub| !scene.context_radial_roots_for_owner(sub).is_empty())
}

/// Resolve the shared `Button` component ID corresponding to `hover_idx` on `local_sub`'s live
/// shared Context Radial, so `world_ui::UixEngine` renders O(1) hover/press color feedback.
pub fn resolve_owned_hover_button_cid(
    scene: &SceneStore,
    local_sub: Option<&str>,
    hover_idx: Option<usize>,
) -> Option<ComponentId> {
    let idx = hover_idx?;
    let sub = local_sub?;
    let root_eid = *scene.context_radial_roots_for_owner(sub).last()?;
    let ring_eid = scene
        .children_of(Some(root_eid))
        .iter()
        .copied()
        .find(|&child| {
            scene
                .entity_components(child)
                .any(|c| c.kind == ComponentKind::ArcLayout && c.enabled)
        })?;
    let item_eid = *scene.children_of(Some(ring_eid)).get(idx)?;
    scene
        .entity_components(item_eid)
        .find(|c| c.kind == ComponentKind::Button && c.enabled)
        .map(|c| c.id)
}
