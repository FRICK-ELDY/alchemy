//! Unsubmitted Inspector edit drafts and 4-tier field resolution
//! (`Draft -> Pending -> SceneStore -> Default`).

use alchemy_shared_sim::{ComponentId, EntityId, FieldSpec, PropValue, SceneStore};

use super::PendingEditOverlay;

const NODE_PROP_NAME: u32 = alchemy_protocol::edit_field_id::NODE_NAME;
const NODE_PROP_ACTIVE: u32 = alchemy_protocol::edit_field_id::NODE_ACTIVE;

/// Active unsubmitted UI edit draft (at most one item at a time; never mutates Published `SceneStore`).
#[derive(Clone, Debug, PartialEq)]
pub enum InspectorDraft {
    /// Active keyboard text input (Node Name when `component_id` is `None`, or a component
    /// `FieldValueKind::Utf8Text` field when `component_id` is `Some(cid)`).
    Text {
        entity_id: EntityId,
        component_id: Option<ComponentId>,
        field_id: u32,
        text: String,
    },
    /// Active horizontal scalar drag on a component field or slot scalar.
    Scalar {
        entity_id: EntityId,
        component_id: Option<ComponentId>,
        field_id: u32,
        sub_slot: u8,
        binding: u32,
        start_u: f32,
        base_value: f32,
        current_value: f32,
    },
    /// Active horizontal integer drag on a `U32Range` component field (s-909).
    /// Stores exact `u32` values so `> 2^24` fields never lose precision through `f32`.
    U32Scalar {
        entity_id: EntityId,
        component_id: ComponentId,
        field_id: u32,
        sub_slot: u8,
        binding: u32,
        start_u: f32,
        base_value: u32,
        current_value: u32,
    },
    /// Active horizontal scalar drag on one element (`sub_slot in 0..=2`) of an `F32x3` component field (s-884).
    F32x3Element {
        entity_id: EntityId,
        component_id: ComponentId,
        field_id: u32,
        sub_slot: u8,
        binding: u32,
        start_u: f32,
        base_vec: [f32; 3],
        current_vec: [f32; 3],
    },
    /// Active horizontal scalar drag on one element (`sub_slot in 0..=3`) of an `F32x4` component field (s-866).
    F32x4Element {
        entity_id: EntityId,
        component_id: ComponentId,
        field_id: u32,
        sub_slot: u8,
        binding: u32,
        start_u: f32,
        base_vec: [f32; 4],
        current_vec: [f32; 4],
    },
    /// Active horizontal scalar drag on a dynamic Dual-AST shader parameter (`Material` · s-1050).
    DynamicShaderParam {
        entity_id: EntityId,
        component_id: ComponentId,
        param_name: String,
        value_type: alchemy_shared_sim::ShaderValueType,
        sub_slot: u8,
        binding: u32,
        start_u: f32,
        base_value: [f32; 4],
        current_value: [f32; 4],
        base_params: alchemy_shared_sim::MaterialDynamicParams,
    },
}

/// Resolve a component field value through the fixed 4-tier priority (S3 · §8.1):
/// 1. [`InspectorDraft`]
/// 2. [`PendingEditOverlay`]
/// 3. [`SceneStore`] (`ComponentRecord::props`)
/// 4. [`FieldSpec::default_value`]
pub fn resolve_component_field(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    draft: Option<&InspectorDraft>,
    entity_id: EntityId,
    component_id: ComponentId,
    spec: &FieldSpec,
) -> PropValue {
    match draft {
        Some(InspectorDraft::Scalar {
            entity_id: d_eid,
            component_id: Some(d_cid),
            field_id: d_fid,
            current_value,
            ..
        }) if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id => {
            return PropValue::F32(*current_value);
        }
        Some(InspectorDraft::U32Scalar {
            entity_id: d_eid,
            component_id: d_cid,
            field_id: d_fid,
            current_value,
            ..
        }) if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id => {
            return PropValue::U32(*current_value);
        }
        Some(InspectorDraft::F32x3Element {
            entity_id: d_eid,
            component_id: d_cid,
            field_id: d_fid,
            current_vec,
            ..
        }) if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id => {
            return PropValue::F32x3(*current_vec);
        }
        Some(InspectorDraft::F32x4Element {
            entity_id: d_eid,
            component_id: d_cid,
            field_id: d_fid,
            current_vec,
            ..
        }) if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id => {
            return PropValue::F32x4(*current_vec);
        }
        Some(InspectorDraft::Text {
            entity_id: d_eid,
            component_id: Some(d_cid),
            field_id: d_fid,
            text,
        }) if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id => {
            return PropValue::Bytes(text.as_bytes().to_vec());
        }
        Some(InspectorDraft::DynamicShaderParam {
            entity_id: d_eid,
            component_id: d_cid,
            param_name,
            value_type,
            current_value,
            base_params,
            ..
        }) if *d_eid == entity_id
            && *d_cid == component_id
            && spec.field_id == alchemy_protocol::edit_field_id::MATERIAL_DYNAMIC_PARAMS =>
        {
            let mut merged = base_params.clone();
            let dyn_val = match value_type {
                alchemy_shared_sim::ShaderValueType::Float => Some(
                    alchemy_shared_sim::DynamicParamValue::Float(current_value[0]),
                ),
                alchemy_shared_sim::ShaderValueType::Color => {
                    Some(alchemy_shared_sim::DynamicParamValue::Color(*current_value))
                }
                alchemy_shared_sim::ShaderValueType::Vec4 => {
                    Some(alchemy_shared_sim::DynamicParamValue::Vec4(*current_value))
                }
                _ => None,
            };
            if let Some(val) = dyn_val {
                if merged.set(param_name.as_str(), val).is_ok() {
                    if let Ok(encoded) = merged.encode() {
                        return PropValue::Bytes(encoded);
                    }
                }
            }
        }
        _ => {}
    }

    if let Some(val) = pending.component_field(entity_id, component_id, spec.field_id) {
        return val.clone();
    }

    if let Some(rec) = scene.component(component_id) {
        if rec.owner == entity_id && rec.attached {
            if let Some(val) = scene.component_property(component_id, spec.field_id) {
                return val.clone();
            }
        }
    }

    (spec.default_value)()
}

/// Resolve an entity's display name (`Draft → Pending → SceneStore → None`).
pub fn resolve_node_name<'a>(
    scene: &'a SceneStore,
    pending: &'a PendingEditOverlay,
    draft: Option<&'a InspectorDraft>,
    entity_id: EntityId,
) -> Option<&'a str> {
    if let Some(InspectorDraft::Text {
        entity_id: d_eid,
        component_id: None,
        field_id,
        text,
    }) = draft
    {
        if *d_eid == entity_id && *field_id == NODE_PROP_NAME {
            return Some(text.as_str());
        }
    }

    if let Some(PropValue::Bytes(b)) = pending.node_field(entity_id, NODE_PROP_NAME) {
        return std::str::from_utf8(b).ok();
    }

    scene
        .property(entity_id, NODE_PROP_NAME)
        .and_then(|val| match val {
            PropValue::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        })
}

/// Resolve an entity's `Active` flag (`Pending → SceneStore → true`).
pub fn resolve_node_active(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    entity_id: EntityId,
) -> bool {
    if let Some(PropValue::Bool(b)) = pending.node_field(entity_id, NODE_PROP_ACTIVE) {
        return *b;
    }

    scene
        .property(entity_id, NODE_PROP_ACTIVE)
        .and_then(|val| match *val {
            PropValue::Bool(b) => Some(b),
            _ => None,
        })
        .unwrap_or(true)
}
