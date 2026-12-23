//! Atomic `EditSpawnPrefab` construction, local 3D preview Gizmo mesh, and wire codec for s-1002.

use alchemy_client_core::gizmo::{GizmoMeshData, GizmoVertex};
use alchemy_protocol::{
    edit_field_id as fid, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, subtree_prefab_from_edit_spawn_prefab, ComponentKind, PropValue,
};
use serde::{Deserialize, Serialize};

use super::{
    BoxRowProposalId, ValidatedBoxRowPlan, ValidatedBoxRowSpec, BOX_ROW_COUNT, BOX_ROW_SIZE_M,
    LOCAL_EID_ROW_ROOT,
};
use crate::ai_consent::wire::{valid_model_id, ExplanationBackend, WireError, PROTOCOL_VERSION};

/// Translucent red RGBA used only for the local-only 3D preview overlay.
const BOX_ROW_PREVIEW_COLOR_RED: [f32; 4] = [0.90, 0.18, 0.18, 0.45];

/// Builds a single atomic [`EditSpawnPrefab`] containing the parent group and 3 standard red boxes.
///
/// Validates the constructed Prefab against `subtree_prefab_from_edit_spawn_prefab` before returning.
/// Returns `None` fail-closed if any ceiling or validation rule fails (never falls back to multiple spawns).
pub fn build_box_row_spawn_prefab(
    plan: &ValidatedBoxRowPlan,
    creator_sub: Option<&str>,
) -> Option<EditSpawnPrefab> {
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    let [ax, ay, az] = plan.anchor.position;
    let mut root_props = vec![
        prop(fid::NODE_NAME, PropValue::Bytes(b"red_box_row".to_vec())),
        prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
    ];
    if let Some(sub) = creator_sub.map(str::trim).filter(|s| !s.is_empty()) {
        root_props.push(prop(
            fid::EDIT_SCOPE_OWNER_SUB,
            PropValue::Bytes(sub.as_bytes().to_vec()),
        ));
    }

    let mut nodes = Vec::with_capacity(1 + BOX_ROW_COUNT);
    nodes.push(PrefabSpawnNode {
        local_entity_id: LOCAL_EID_ROW_ROOT,
        parent_local_id: 0,
        blake3: String::new(),
        x: ax,
        y: ay,
        z: az,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props: root_props,
    });

    let mut components = Vec::with_capacity(BOX_ROW_COUNT * 6);
    let mut next_cid: u64 = 1;

    for placement in &plan.placements {
        nodes.push(PrefabSpawnNode {
            local_entity_id: placement.local_entity_id,
            parent_local_id: LOCAL_EID_ROW_ROOT,
            blake3: String::new(),
            x: placement.world_pos[0],
            y: placement.world_pos[1],
            z: placement.world_pos[2],
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![
                prop(
                    fid::NODE_NAME,
                    PropValue::Bytes(placement.name.as_bytes().to_vec()),
                ),
                prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
                prop(fid::COLOR_RGBA, PropValue::F32x4(placement.color_rgba)),
                prop(fid::HALF_EXTENT, PropValue::F32(placement.half_extent)),
                prop(fid::PRIMITIVE_KIND, PropValue::U32(0)),
            ],
        });

        let cid_obj_root = next_cid;
        next_cid += 1;
        let cid_grabbable = next_cid;
        next_cid += 1;
        let cid_box_mesh = next_cid;
        next_cid += 1;
        let cid_material = next_cid;
        next_cid += 1;
        let cid_mesh_renderer = next_cid;
        next_cid += 1;
        let cid_box_collider = next_cid;
        next_cid += 1;

        components.push(PrefabSpawnComponent {
            local_component_id: cid_obj_root,
            owner_local_id: placement.local_entity_id,
            component_kind: ComponentKind::ObjectRoot.as_u16() as u32,
            enabled: true,
            props: Vec::new(),
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_grabbable,
            owner_local_id: placement.local_entity_id,
            component_kind: ComponentKind::Grabbable.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::GRABBABLE_SCALABLE, PropValue::Bool(true))],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_box_mesh,
            owner_local_id: placement.local_entity_id,
            component_kind: ComponentKind::BoxMesh.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::BOX_MESH_SIZE, PropValue::F32x3(BOX_ROW_SIZE_M))],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_material,
            owner_local_id: placement.local_entity_id,
            component_kind: ComponentKind::Material.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::MATERIAL_SHADER, PropValue::U32(0)),
                prop(fid::MATERIAL_METALLIC, PropValue::F32(0.05)),
                prop(fid::MATERIAL_ROUGHNESS, PropValue::F32(0.55)),
            ],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_mesh_renderer,
            owner_local_id: placement.local_entity_id,
            component_kind: ComponentKind::MeshRenderer.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(
                    fid::MESH_RENDERER_MESH,
                    PropValue::ComponentRef(cid_box_mesh),
                ),
                prop(
                    fid::MESH_RENDERER_MATERIAL,
                    PropValue::ComponentRef(cid_material),
                ),
            ],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_box_collider,
            owner_local_id: placement.local_entity_id,
            component_kind: ComponentKind::BoxCollider.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::BOX_COLLIDER_SIZE, PropValue::F32x3(BOX_ROW_SIZE_M)),
                prop(fid::BOX_COLLIDER_OFFSET, PropValue::F32x3([0.0, 0.0, 0.0])),
            ],
        });
    }

    let prefab = EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: LOCAL_EID_ROW_ROOT,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes,
        components,
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: Vec::new(),
        component_remap: Vec::new(),
    };

    // Fail-closed self-validation against the canonical Prefab decoder & limits.
    subtree_prefab_from_edit_spawn_prefab(&prefab)?;
    Some(prefab)
}

/// Builds a local-only 3D preview triangle mesh (`GizmoMeshData`) for the 3 proposed red boxes.
///
/// Uses the exact same [`ValidatedBoxRowPlan`] coordinates and half-extents as
/// [`build_box_row_spawn_prefab`] without touching `SceneStore`, physics, Undo, or Save.
pub fn build_box_row_preview_gizmo_mesh(
    plan: &ValidatedBoxRowPlan,
    generation: u64,
) -> GizmoMeshData {
    let mut vertices = Vec::with_capacity(BOX_ROW_COUNT * 8);
    let mut indices = Vec::with_capacity(BOX_ROW_COUNT * 36);

    const CUBE_INDICES: [u32; 36] = [
        0, 1, 2, 0, 2, 3, // -Z
        4, 6, 5, 4, 7, 6, // +Z
        0, 4, 5, 0, 5, 1, // -Y
        3, 2, 6, 3, 6, 7, // +Y
        0, 3, 7, 0, 7, 4, // -X
        1, 5, 6, 1, 6, 2, // +X
    ];

    for p in &plan.placements {
        let base = vertices.len() as u32;
        let cx = p.world_pos[0] as f32;
        let cy = p.world_pos[1] as f32;
        let cz = p.world_pos[2] as f32;
        let h = p.half_extent;
        let corners = [
            [cx - h, cy - h, cz - h],
            [cx + h, cy - h, cz - h],
            [cx + h, cy + h, cz - h],
            [cx - h, cy + h, cz - h],
            [cx - h, cy - h, cz + h],
            [cx + h, cy - h, cz + h],
            [cx + h, cy + h, cz + h],
            [cx - h, cy + h, cz + h],
        ];
        for pos in corners {
            vertices.push(GizmoVertex {
                pos,
                color: BOX_ROW_PREVIEW_COLOR_RED,
            });
        }
        for idx in CUBE_INDICES {
            indices.push(base + idx);
        }
    }

    GizmoMeshData {
        vertices,
        indices,
        generation,
    }
}

#[derive(Serialize)]
struct WireProposeBoxRowRequest<'a> {
    version: u32,
    request_id: &'a str,
    kind: &'static str,
    payload: WireProposeBoxRowPayload<'a>,
}

#[derive(Serialize)]
struct WireProposeBoxRowPayload<'a> {
    proposal_id: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProposeBoxRowResult {
    proposal_id: String,
    shape: String,
    color: String,
    count: u32,
    spacing_m: f64,
    mock: bool,
    slow: Option<bool>,
    model_id: Option<String>,
    input_tokens: Option<usize>,
    output_tokens: Option<usize>,
}

/// Encodes a minimal `propose_box_row` wire request (no coordinates, room IDs, or user IDs).
pub fn encode_propose_box_row_request(
    request_id: &str,
    proposal_id: BoxRowProposalId,
) -> Result<Vec<u8>, WireError> {
    let req = WireProposeBoxRowRequest {
        version: PROTOCOL_VERSION,
        request_id,
        kind: "propose_box_row",
        payload: WireProposeBoxRowPayload {
            proposal_id: proposal_id.as_wire_str(),
        },
    };
    serde_json::to_vec(&req).map_err(|e| WireError::InvalidJson(e.to_string()))
}

/// Decodes and fail-closed validates the `result` object of a `propose_box_row_result` frame.
pub(in crate::ai_consent) fn decode_propose_box_row_result(
    result_val: serde_json::Value,
) -> Result<(ValidatedBoxRowSpec, ExplanationBackend), WireError> {
    let parsed: RawProposeBoxRowResult = serde_json::from_value(result_val)
        .map_err(|e| WireError::InvalidResponse(e.to_string()))?;
    let spec = ValidatedBoxRowSpec::validate(
        &parsed.proposal_id,
        &parsed.shape,
        &parsed.color,
        parsed.count,
        parsed.spacing_m,
    )
    .map_err(|msg| WireError::InvalidResponse(msg.into()))?;

    let backend = decode_backend_metadata(
        parsed.mock,
        parsed.slow,
        parsed.model_id,
        parsed.input_tokens,
        parsed.output_tokens,
    )?;
    Ok((spec, backend))
}

/// Validates mock vs real-model backend metadata shared by `explain` and `propose_box_row` responses.
pub(in crate::ai_consent) fn decode_backend_metadata(
    mock: bool,
    slow: Option<bool>,
    model_id: Option<String>,
    input_tokens: Option<usize>,
    output_tokens: Option<usize>,
) -> Result<ExplanationBackend, WireError> {
    let err = |m: &str| WireError::InvalidResponse(m.into());
    if mock {
        if model_id.is_some() || input_tokens.is_some() || output_tokens.is_some() {
            return Err(err("mock response has model metadata"));
        }
        return Ok(ExplanationBackend::Mock {
            slow: slow.ok_or_else(|| err("mock missing slow"))?,
        });
    }
    if slow.is_some() {
        return Err(err("real-model response has slow flag"));
    }
    let model_id = model_id.ok_or_else(|| err("missing model_id"))?;
    if !valid_model_id(&model_id) {
        return Err(err("invalid model_id"));
    }
    Ok(ExplanationBackend::LocalModel {
        model_id,
        input_tokens: input_tokens.ok_or_else(|| err("missing input_tokens"))?,
        output_tokens: output_tokens.ok_or_else(|| err("missing output_tokens"))?,
    })
}
