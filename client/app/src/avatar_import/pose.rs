//! In-front summon pose computation, atomic `AvatarRoot` `EditSpawnPrefab` construction,
//! and non-avatar user guidance formatting (s-1153).
//!
//! # Guarantees
//! - Places summoned avatars `1.5 m` ahead along the horizontal gaze vector, grounded at
//!   `floor_y` with finite coordinate clamping and yaw facing the summoning user.
//! - Builds an atomic `EditSpawnPrefab` attaching `ObjectRoot` + `AvatarRoot`
//!   (`AVATAR_OWNER_SUB = owner_sub`, `AVATAR_ASSET_URI = alch:///blob/<blake3>`,
//!   `AVATAR_EYE_HEIGHT_M`, `AVATAR_SCHEMA_VERSION = 1`) + `BoxCollider` + `Grabbable` +
//!   material component (`LilToonMaterial` or `Material`).
//! - Fails closed (`None`) on non-finite pose, invalid `owner_sub`, non-64-hex `blake3`, or
//!   empty `spawn_ticket`.
//!
//! # Non-guarantees
//! - Automatic wearing on drop (handled explicitly by `s-1154`).
//! - Automatic Drive persistence (handled by `s-1155`).

#![forbid(unsafe_code)]

use alchemy_client_core::avatar_import::{
    AvatarStructureClassification, HumanoidBone, NonAvatarReason,
};
use alchemy_protocol::{
    edit_field_id as fid, is_valid_non_empty_avatar_owner_sub, EditSpawnPrefab,
    PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp, AVATAR_EYE_HEIGHT_DEFAULT_M,
    AVATAR_EYE_HEIGHT_MAX_M, AVATAR_EYE_HEIGHT_MIN_M, AVATAR_SCHEMA_VERSION_V1,
};
use alchemy_shared_sim::{prop_value_to_spawn_proto, ComponentKind, PropValue};
use glam::{Quat, Vec3};

use crate::mesh::CpuSkinnedMesh;

/// Horizontal distance in front of the viewer camera where a dropped avatar is summoned (meters).
pub const AVATAR_SUMMON_DISTANCE_M: f32 = 1.5;
/// World coordinate finite safety clamp for summoned avatar placement (meters).
const MAX_SUMMON_COORD_M: f32 = 10_000.0;
const MIN_COLLIDER_EXTENT_M: f32 = 0.2;
const MAX_COLLIDER_EXTENT_M: f32 = 4.0;
const DEFAULT_COLLIDER_SIZE_M: [f32; 3] = [0.6, 1.7, 0.4];
const DEFAULT_COLLIDER_OFFSET_M: [f32; 3] = [0.0, 0.85, 0.0];

const LOCAL_EID_ROOT: u32 = 1;
const LOCAL_CID_OBJECT_ROOT: u64 = 1;
const LOCAL_CID_AVATAR_ROOT: u64 = 2;
const LOCAL_CID_BOX_COLLIDER: u64 = 3;
const LOCAL_CID_GRABBABLE: u64 = 4;
const LOCAL_CID_MATERIAL: u64 = 5;

/// Compute world-space `(position, rotation)` `1.5 m` in front of `camera_pos` along the
/// horizontal projection of `look_forward`, grounded at `floor_y` and facing the viewer.
///
/// Returns `None` fail-closed when any input is non-finite.
pub fn compute_avatar_summon_pose(
    camera_pos: Vec3,
    look_forward: Vec3,
    floor_y: f32,
) -> Option<(Vec3, Quat)> {
    if !camera_pos.is_finite() || !look_forward.is_finite() || !floor_y.is_finite() {
        return None;
    }
    let mut horiz = Vec3::new(look_forward.x, 0.0, look_forward.z);
    if horiz.length_squared() < 1e-6 {
        horiz = Vec3::NEG_Z;
    } else {
        horiz = horiz.normalize();
    }
    let raw_pos = Vec3::new(
        camera_pos.x + horiz.x * AVATAR_SUMMON_DISTANCE_M,
        floor_y,
        camera_pos.z + horiz.z * AVATAR_SUMMON_DISTANCE_M,
    );
    let pos = Vec3::new(
        raw_pos.x.clamp(-MAX_SUMMON_COORD_M, MAX_SUMMON_COORD_M),
        raw_pos.y.clamp(-MAX_SUMMON_COORD_M, MAX_SUMMON_COORD_M),
        raw_pos.z.clamp(-MAX_SUMMON_COORD_M, MAX_SUMMON_COORD_M),
    );
    // Avatar local +Z faces forward in glTF/VRM; rotate +Z toward `-horiz` (back toward viewer).
    let to_viewer = -horiz;
    let yaw = to_viewer.x.atan2(to_viewer.z);
    let rot = Quat::from_rotation_y(yaw).normalize();
    if !pos.is_finite() || !rot.is_finite() {
        return None;
    }
    Some((pos, rot))
}

/// Estimate standing eye height in meters from the decoded avatar skeleton/mesh, clamped to
/// protocol bounds (`AVATAR_EYE_HEIGHT_MIN_M..=AVATAR_EYE_HEIGHT_MAX_M`).
pub fn estimate_avatar_eye_height_m(mesh: &CpuSkinnedMesh) -> f32 {
    let min_y = mesh
        .positions
        .iter()
        .filter(|p| p[1].is_finite())
        .map(|p| p[1])
        .fold(f32::INFINITY, f32::min);
    let foot_y = if min_y.is_finite() { min_y } else { 0.0 };

    if let Some(head_idx) = mesh.skeleton.humanoid.get(HumanoidBone::Head) {
        if let Some(node) = mesh.skeleton.nodes.get(head_idx) {
            let head_y = node.rest_world.w_axis.y;
            if head_y.is_finite() {
                let h = head_y - foot_y;
                if h.is_finite() && h > 0.05 {
                    return h.clamp(AVATAR_EYE_HEIGHT_MIN_M, AVATAR_EYE_HEIGHT_MAX_M);
                }
            }
        }
    }

    let max_y = mesh
        .positions
        .iter()
        .filter(|p| p[1].is_finite())
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max);
    if min_y.is_finite() && max_y.is_finite() && max_y > min_y + 0.1 {
        let approx_eye = (max_y - min_y) * 0.92;
        return approx_eye.clamp(AVATAR_EYE_HEIGHT_MIN_M, AVATAR_EYE_HEIGHT_MAX_M);
    }

    AVATAR_EYE_HEIGHT_DEFAULT_M
}

/// Estimate finite, bounded `(size, offset)` for the summoned avatar's `BoxCollider`.
pub fn estimate_avatar_bounds(mesh: &CpuSkinnedMesh) -> ([f32; 3], [f32; 3]) {
    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for p in &mesh.positions {
        if p[0].is_finite() && p[1].is_finite() && p[2].is_finite() {
            any = true;
            for i in 0..3 {
                min_p[i] = min_p[i].min(p[i]);
                max_p[i] = max_p[i].max(p[i]);
            }
        }
    }
    if !any {
        return (DEFAULT_COLLIDER_SIZE_M, DEFAULT_COLLIDER_OFFSET_M);
    }
    let size = [
        (max_p[0] - min_p[0]).clamp(MIN_COLLIDER_EXTENT_M, MAX_COLLIDER_EXTENT_M),
        (max_p[1] - min_p[1]).clamp(MIN_COLLIDER_EXTENT_M, MAX_COLLIDER_EXTENT_M),
        (max_p[2] - min_p[2]).clamp(MIN_COLLIDER_EXTENT_M, MAX_COLLIDER_EXTENT_M),
    ];
    let offset = [
        ((min_p[0] + max_p[0]) * 0.5).clamp(-MAX_COLLIDER_EXTENT_M, MAX_COLLIDER_EXTENT_M),
        ((min_p[1] + max_p[1]) * 0.5).clamp(-MAX_COLLIDER_EXTENT_M, MAX_COLLIDER_EXTENT_M),
        ((min_p[2] + max_p[2]) * 0.5).clamp(-MAX_COLLIDER_EXTENT_M, MAX_COLLIDER_EXTENT_M),
    ];
    (size, offset)
}

/// Arguments for building an atomic avatar summon [`EditSpawnPrefab`].
pub struct AvatarSummonPrefabArgs<'a> {
    pub display_name: &'a str,
    pub blake3: &'a str,
    pub owner_sub: &'a str,
    pub spawn_ticket: &'a str,
    pub pos: Vec3,
    pub rot: Quat,
    pub mesh: &'a CpuSkinnedMesh,
}

/// Build an atomic [`EditSpawnPrefab`] for a summoned avatar (`ObjectRoot` + `AvatarRoot` +
/// `BoxCollider` + `Grabbable` + `LilToonMaterial`/`Material`).
///
/// Returns `None` fail-closed if pose, `owner_sub`, `blake3`, or `spawn_ticket` is invalid.
pub fn build_avatar_summon_prefab(args: &AvatarSummonPrefabArgs<'_>) -> Option<EditSpawnPrefab> {
    if !args.pos.is_finite() || !args.rot.is_finite() || args.rot.length_squared() <= 1e-8 {
        return None;
    }
    if !is_valid_non_empty_avatar_owner_sub(args.owner_sub) {
        return None;
    }
    if args.blake3.len() != 64 || !args.blake3.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if args.spawn_ticket.trim().is_empty() {
        return None;
    }

    let rot = args.rot.normalize();
    let lower_blake3 = args.blake3.to_ascii_lowercase();
    let asset_uri = format!("alch:///blob/{lower_blake3}");
    let eye_height_m = estimate_avatar_eye_height_m(args.mesh);
    let (collider_size, collider_offset) = estimate_avatar_bounds(args.mesh);

    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    let slot_name = if args.display_name.trim().is_empty() {
        "Avatar"
    } else {
        args.display_name.trim()
    };

    let root_node = PrefabSpawnNode {
        local_entity_id: LOCAL_EID_ROOT,
        parent_local_id: 0,
        blake3: String::new(),
        x: f64::from(args.pos.x),
        y: f64::from(args.pos.y),
        z: f64::from(args.pos.z),
        qx: f64::from(rot.x),
        qy: f64::from(rot.y),
        qz: f64::from(rot.z),
        qw: f64::from(rot.w),
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props: vec![
            prop(
                fid::NODE_NAME,
                PropValue::Bytes(slot_name.as_bytes().to_vec()),
            ),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };

    let material_component = build_material_component(args.mesh);

    let components = vec![
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_OBJECT_ROOT,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::ObjectRoot.as_u16() as u32,
            enabled: true,
            props: Vec::new(),
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_AVATAR_ROOT,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::AvatarRoot.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(
                    fid::AVATAR_ASSET_URI,
                    PropValue::Bytes(asset_uri.into_bytes()),
                ),
                prop(
                    fid::AVATAR_OWNER_SUB,
                    PropValue::Bytes(args.owner_sub.as_bytes().to_vec()),
                ),
                prop(fid::AVATAR_EYE_HEIGHT_M, PropValue::F32(eye_height_m)),
                prop(
                    fid::AVATAR_SCHEMA_VERSION,
                    PropValue::U32(AVATAR_SCHEMA_VERSION_V1),
                ),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_BOX_COLLIDER,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::BoxCollider.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::BOX_COLLIDER_SIZE, PropValue::F32x3(collider_size)),
                prop(fid::BOX_COLLIDER_OFFSET, PropValue::F32x3(collider_offset)),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_GRABBABLE,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::Grabbable.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::GRABBABLE_SCALABLE, PropValue::Bool(true))],
        },
        material_component,
    ];

    Some(EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: LOCAL_EID_ROOT,
        nodes: vec![root_node],
        components,
        spawn_ticket: args.spawn_ticket.to_string(),
        ..Default::default()
    })
}

fn build_material_component(mesh: &CpuSkinnedMesh) -> PrefabSpawnComponent {
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };
    if let Some(first) = mesh.materials.first() {
        let view = &first.material;
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_MATERIAL,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::LilToonMaterial.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::LILTOON_BASE_COLOR, PropValue::F32x4(view.base_color)),
                prop(
                    fid::LILTOON_SHADOW_COLOR,
                    PropValue::F32x4(view.shadow_color),
                ),
                prop(
                    fid::LILTOON_SHADOW_STRENGTH,
                    PropValue::F32(view.shadow_strength),
                ),
                prop(
                    fid::LILTOON_EMISSIVE_RGBA,
                    PropValue::F32x4(view.emissive_rgba),
                ),
                prop(
                    fid::LILTOON_RENDER_MODE,
                    PropValue::U32(view.render_mode as u32),
                ),
                prop(
                    fid::LILTOON_CULL_MODE,
                    PropValue::U32(view.cull_mode as u32),
                ),
                prop(fid::LILTOON_ALPHA_CUTOFF, PropValue::F32(view.alpha_cutoff)),
                prop(
                    fid::LILTOON_OUTLINE_WIDTH,
                    PropValue::F32(view.outline_width),
                ),
            ],
        }
    } else {
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_MATERIAL,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::Material.as_u16() as u32,
            enabled: true,
            props: Vec::new(),
        }
    }
}

/// Format a concise, user-facing HUD toast message explaining why a dropped 3D model was not
/// summoned as an avatar (including missing required Humanoid bones when applicable).
pub fn format_non_avatar_rejection(classification: &AvatarStructureClassification) -> String {
    match classification {
        AvatarStructureClassification::Avatar => "Valid avatar".to_string(),
        AvatarStructureClassification::NonAvatarMesh {
            missing_required_bones,
            reason,
            ..
        } => match reason {
            NonAvatarReason::MissingSkinnedMesh => {
                "Not an avatar: model has no SkinnedMesh (use a rigged VRM/GLB)".to_string()
            }
            NonAvatarReason::MissingRequiredHumanoidBones => {
                const MAX_LISTED: usize = 4;
                let listed: Vec<&str> = missing_required_bones
                    .iter()
                    .take(MAX_LISTED)
                    .map(|b| b.as_vrm1_name())
                    .collect();
                let extra = missing_required_bones.len().saturating_sub(MAX_LISTED);
                if extra > 0 {
                    format!(
                        "Not an avatar: missing bones ({}, +{extra} more)",
                        listed.join(", ")
                    )
                } else {
                    format!("Not an avatar: missing bones ({})", listed.join(", "))
                }
            }
            NonAvatarReason::DuplicateRequiredBoneNodes => {
                "Not an avatar: duplicate Humanoid bone node assignments".to_string()
            }
            NonAvatarReason::InvalidSkeletonHierarchy => {
                "Not an avatar: invalid or cyclic skeleton hierarchy".to_string()
            }
        },
    }
}
