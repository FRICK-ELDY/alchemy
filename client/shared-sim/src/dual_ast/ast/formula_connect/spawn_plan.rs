//! Port auto-pull (`Const` / `Display`) type inference and external reference
//! Source / Drive / Set node spawn planning for `FluxTool` spatial editing (s-1060).
//!
//! Guarantees:
//! - Single-source-of-truth port type inference aligned with [`super::port::can_connect_port`].
//! - Default constant values are strictly finite (unit quaternion for `Quat`, zero/false for scalars).
//! - External reference node planning (`ReadComponentField` / `DriveField` / `SetField`) rejects
//!   non-live/detached targets, `ComponentRole::Logic` / `ContextRadialRoot` self-rewrites,
//!   unknown or protected fields (`FLAGS`, `EDIT_SCOPE_OWNER_SUB`), and non-Formula/read-only
//!   field kinds fail-closed.
//!
//! Non-guarantees:
//! - 3D pose computation or `EditSpawnPrefab` transport encoding (see `client/app/src/dual_editor/`).

#![forbid(unsafe_code)]

use alchemy_protocol::{edit_field_id, known_field_id};

use super::super::formula_graph::{FormulaGraph, FormulaGraphNode};
use super::super::formula_types::{FormulaFieldChannel, FormulaOp, FormulaValue, FormulaValueType};
use super::port::{data_input_field_id, op_data_input_count, op_has_data_out};
use super::{FormulaExternalRef, FormulaInputPort, FormulaOutputPort};
use crate::scene_store::{
    ComponentId, ComponentKind, ComponentRole, ComponentSpec, EntityId, FieldValueKind, SceneStore,
};

/// Node kind to spawn when pulling a port wire into empty space (s-1060).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FormulaPullSpawnKind {
    /// Pulled from a Dataflow input port (`DataIn(slot)`): spawn a typed `Const` node.
    InputConst {
        value_type: FormulaValueType,
        default_value: FormulaValue,
    },
    /// Pulled from a Dataflow output port (`DataOut`): spawn a read-only `Display` observer node.
    OutputDisplay { value_type: FormulaValueType },
}

/// Wiring specification for connecting the newly spawned pull node to the anchor node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaPullWireTarget {
    /// Existing anchor node's input port (`field_id`) must be set to the spawned `Const`'s
    /// server-assigned `ComponentId` after Phase A `EditSpawnPrefab` commits.
    ConnectNewAsSource {
        target_entity_id: EntityId,
        target_component_id: ComponentId,
        field_id: u32,
    },
    /// Newly spawned `Display` node's `FORMULA_NODE_IN_A` can be set directly to
    /// `source_component_id` inside the atomic `EditSpawnPrefab`.
    ConnectExistingAsSource { source_component_id: ComponentId },
}

/// Validated pull-spawn plan produced by [`plan_pull_input_const`] or [`plan_pull_output_display`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormulaPullSpawnPlan {
    pub root_entity_id: EntityId,
    pub anchor_entity_id: EntityId,
    pub anchor_component_id: ComponentId,
    pub kind: FormulaPullSpawnKind,
    pub wire: FormulaPullWireTarget,
}

/// Fail-closed rejection reason for port pull-spawn planning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaPullSpawnReject {
    NodeNotFound,
    NodeQuarantined,
    UnsupportedPort,
    InvalidPortType,
}

/// Spawn mode when dropping a `s-905` `HeldRefGrab` into empty space with `FluxTool` (s-1060).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FormulaRefSpawnMode {
    /// Read component field (`FormulaOp::ReadComponentField`).
    #[default]
    Source,
    /// Continuously drive component field (`FormulaOp::DriveField`).
    Drive,
    /// Discretely write component field on impulse (`FormulaOp::SetField`).
    Write,
}

impl FormulaRefSpawnMode {
    /// Cycle `Source -> Drive -> Write -> Source`.
    #[inline]
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Source => Self::Drive,
            Self::Drive => Self::Write,
            Self::Write => Self::Source,
        }
    }

    /// Corresponding [`FormulaOp`] for this spawn mode.
    #[inline]
    #[must_use]
    pub const fn op(self) -> FormulaOp {
        match self {
            Self::Source => FormulaOp::ReadComponentField,
            Self::Drive => FormulaOp::DriveField,
            Self::Write => FormulaOp::SetField,
        }
    }

    /// Short display label for HUD / node naming.
    #[inline]
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::Drive => "Drive",
            Self::Write => "Write",
        }
    }
}

/// Validated external-reference node specification produced by [`plan_ref_node_spawn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormulaRefNodeSpawnSpec {
    pub op: FormulaOp,
    pub value_type: FormulaValueType,
    pub target_component_id: ComponentId,
    pub field_id: u32,
    pub field_channel: FormulaFieldChannel,
    pub display_name: &'static str,
}

/// Fail-closed rejection reason from [`plan_ref_node_spawn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaRefSpawnReject {
    UnsupportedRefKind,
    ReferenceNotLive,
    ComponentNotAttached,
    SelfRewriteForbidden,
    UnsupportedField,
    ReadOnlyField,
}

/// Return a finite, type-matching default [`FormulaValue`] for a newly pulled `Const` node.
#[inline]
#[must_use]
pub const fn default_const_value_for_type(value_type: FormulaValueType) -> FormulaValue {
    match value_type {
        FormulaValueType::Bool => FormulaValue::Bool(false),
        FormulaValueType::I32 => FormulaValue::I32(0),
        FormulaValueType::F32 => FormulaValue::F32(0.0),
        FormulaValueType::Vec3 => FormulaValue::Vec3([0.0, 0.0, 0.0]),
        FormulaValueType::Quat => FormulaValue::Quat([0.0, 0.0, 0.0, 1.0]),
        FormulaValueType::EntityRef => FormulaValue::EntityRef(0),
        FormulaValueType::ComponentRef => FormulaValue::ComponentRef(0),
    }
}

/// Infer the expected [`FormulaValueType`] for Dataflow input `slot` on `dst` (single SSoT
/// aligned with [`super::port::can_connect_port`]).
///
/// Returns `None` fail-closed when `slot` is out of range or `dst` carries an invalid/unsupported
/// value type or channel configuration.
pub fn infer_data_input_value_type(
    graph: &FormulaGraph,
    dst: &FormulaGraphNode,
    slot: u8,
) -> Option<FormulaValueType> {
    if slot >= op_data_input_count(dst.op) {
        return None;
    }
    match dst.op {
        FormulaOp::Add
        | FormulaOp::Sub
        | FormulaOp::Mul
        | FormulaOp::Div
        | FormulaOp::Neg
        | FormulaOp::Abs
        | FormulaOp::Min
        | FormulaOp::Max => matches!(
            dst.value_type,
            FormulaValueType::F32 | FormulaValueType::I32 | FormulaValueType::Vec3
        )
        .then_some(dst.value_type),
        FormulaOp::Sin
        | FormulaOp::Cos
        | FormulaOp::Pow
        | FormulaOp::Sqrt
        | FormulaOp::Floor
        | FormulaOp::Ceil
        | FormulaOp::Smoothstep
        | FormulaOp::Delay => Some(FormulaValueType::F32),
        FormulaOp::Mod | FormulaOp::Clamp => matches!(
            dst.value_type,
            FormulaValueType::F32 | FormulaValueType::I32
        )
        .then_some(dst.value_type),
        FormulaOp::Dot
        | FormulaOp::Cross
        | FormulaOp::Length
        | FormulaOp::Normalize
        | FormulaOp::Distance => Some(FormulaValueType::Vec3),
        FormulaOp::Lerp => match slot {
            0 | 1 => matches!(
                dst.value_type,
                FormulaValueType::F32 | FormulaValueType::Vec3
            )
            .then_some(dst.value_type),
            2 => Some(FormulaValueType::F32),
            _ => None,
        },
        FormulaOp::Select => match slot {
            0 => Some(FormulaValueType::Bool),
            1 | 2 => Some(dst.value_type),
            _ => None,
        },
        FormulaOp::Eq | FormulaOp::Ne => {
            let sibling_cid = if slot == 0 { dst.in_b } else { dst.in_a };
            if sibling_cid != 0 {
                if let Some(sib) = graph.find_node(sibling_cid) {
                    return Some(sib.value_type);
                }
            }
            Some(FormulaValueType::F32)
        }
        FormulaOp::Lt | FormulaOp::Le | FormulaOp::Gt | FormulaOp::Ge => {
            let sibling_cid = if slot == 0 { dst.in_b } else { dst.in_a };
            if sibling_cid != 0 {
                if let Some(sib) = graph.find_node(sibling_cid) {
                    return matches!(
                        sib.value_type,
                        FormulaValueType::F32 | FormulaValueType::I32
                    )
                    .then_some(sib.value_type);
                }
            }
            Some(FormulaValueType::F32)
        }
        FormulaOp::And
        | FormulaOp::Or
        | FormulaOp::Not
        | FormulaOp::SetNodeActive
        | FormulaOp::If => Some(FormulaValueType::Bool),
        FormulaOp::MakeVec3 => Some(FormulaValueType::F32),
        FormulaOp::MakeQuat => match slot {
            0 => Some(FormulaValueType::Vec3),
            1 | 2 => Some(FormulaValueType::F32),
            _ => None,
        },
        FormulaOp::ExtractChannel => match dst.field_channel {
            FormulaFieldChannel::W => Some(FormulaValueType::Quat),
            FormulaFieldChannel::X | FormulaFieldChannel::Y | FormulaFieldChannel::Z => {
                Some(FormulaValueType::Vec3)
            }
            FormulaFieldChannel::Whole => None,
        },
        FormulaOp::SetVar | FormulaOp::DriveField | FormulaOp::SetField | FormulaOp::Display => {
            Some(dst.value_type)
        }
        FormulaOp::DriveTransformDelta => match slot {
            0 => Some(FormulaValueType::Vec3),
            1 => Some(FormulaValueType::F32),
            _ => None,
        },
        _ => None,
    }
}

/// Plan spawning a typed `Const` node when dragging an input port (`DataIn(slot)`) into empty space.
pub fn plan_pull_input_const(
    graph: &FormulaGraph,
    dst_cid: ComponentId,
    port: FormulaInputPort,
) -> Result<FormulaPullSpawnPlan, FormulaPullSpawnReject> {
    if graph.quarantined_nodes.binary_search(&dst_cid).is_ok() {
        return Err(FormulaPullSpawnReject::NodeQuarantined);
    }
    let dst = graph
        .find_node(dst_cid)
        .ok_or(FormulaPullSpawnReject::NodeNotFound)?;
    let FormulaInputPort::DataIn(slot) = port else {
        return Err(FormulaPullSpawnReject::UnsupportedPort);
    };
    if slot >= op_data_input_count(dst.op) {
        return Err(FormulaPullSpawnReject::UnsupportedPort);
    }
    let field_id = data_input_field_id(slot).ok_or(FormulaPullSpawnReject::UnsupportedPort)?;
    let value_type = infer_data_input_value_type(graph, dst, slot)
        .ok_or(FormulaPullSpawnReject::InvalidPortType)?;
    Ok(FormulaPullSpawnPlan {
        root_entity_id: dst.root_entity_id,
        anchor_entity_id: dst.owner_entity_id,
        anchor_component_id: dst.component_id,
        kind: FormulaPullSpawnKind::InputConst {
            value_type,
            default_value: default_const_value_for_type(value_type),
        },
        wire: FormulaPullWireTarget::ConnectNewAsSource {
            target_entity_id: dst.owner_entity_id,
            target_component_id: dst.component_id,
            field_id,
        },
    })
}

/// Plan spawning a `Display` observer node when dragging a `DataOut` port into empty space.
pub fn plan_pull_output_display(
    graph: &FormulaGraph,
    src_cid: ComponentId,
    port: FormulaOutputPort,
) -> Result<FormulaPullSpawnPlan, FormulaPullSpawnReject> {
    if graph.quarantined_nodes.binary_search(&src_cid).is_ok() {
        return Err(FormulaPullSpawnReject::NodeQuarantined);
    }
    let src = graph
        .find_node(src_cid)
        .ok_or(FormulaPullSpawnReject::NodeNotFound)?;
    if port != FormulaOutputPort::DataOut || !op_has_data_out(src.op) {
        return Err(FormulaPullSpawnReject::UnsupportedPort);
    }
    Ok(FormulaPullSpawnPlan {
        root_entity_id: src.root_entity_id,
        anchor_entity_id: src.owner_entity_id,
        anchor_component_id: src.component_id,
        kind: FormulaPullSpawnKind::OutputDisplay {
            value_type: src.value_type,
        },
        wire: FormulaPullWireTarget::ConnectExistingAsSource {
            source_component_id: src.component_id,
        },
    })
}

/// Map a [`FieldValueKind`] to a [`FormulaValueType`] for `Source` (read) or `Drive`/`Write`
/// (write) access, aligned with `dual_ast/kernel/formula_registry.rs`.
fn field_kind_to_formula_type(
    kind: FieldValueKind,
    mode: FormulaRefSpawnMode,
) -> Result<FormulaValueType, FormulaRefSpawnReject> {
    let readable = match kind {
        FieldValueKind::Bool => Some(FormulaValueType::Bool),
        FieldValueKind::U32Enum { .. } | FieldValueKind::U32Range { .. } => {
            Some(FormulaValueType::I32)
        }
        FieldValueKind::U32Flags | FieldValueKind::TriggerPulse => Some(FormulaValueType::I32),
        FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive => {
            Some(FormulaValueType::F32)
        }
        FieldValueKind::F32x3 => Some(FormulaValueType::Vec3),
        FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba => Some(FormulaValueType::Quat),
        FieldValueKind::EntityRef => Some(FormulaValueType::EntityRef),
        FieldValueKind::ComponentRef { .. } => Some(FormulaValueType::ComponentRef),
        FieldValueKind::Utf8Name
        | FieldValueKind::Utf8Text
        | FieldValueKind::AssetUri
        | FieldValueKind::Blake3Hex
        | FieldValueKind::SpotAngles
        | FieldValueKind::MaterialDynamicParams
        | FieldValueKind::ComponentRefList { .. } => None,
    };
    let Some(vt) = readable else {
        return Err(FormulaRefSpawnReject::UnsupportedField);
    };
    if matches!(
        mode,
        FormulaRefSpawnMode::Drive | FormulaRefSpawnMode::Write
    ) {
        let writable = matches!(
            kind,
            FieldValueKind::Bool
                | FieldValueKind::U32Enum { .. }
                | FieldValueKind::U32Range { .. }
                | FieldValueKind::F32Range { .. }
                | FieldValueKind::F32Positive
                | FieldValueKind::F32x3
                | FieldValueKind::F32x4 { .. }
                | FieldValueKind::ColorRgba
        );
        if !writable {
            return Err(FormulaRefSpawnReject::ReadOnlyField);
        }
    }
    Ok(vt)
}

/// Plan spawning a `ReadComponentField` (`Source`), `DriveField` (`Drive`), or `SetField` (`Write`)
/// node from a `s-905` external component reference and optional explicit `field_id` (s-1060).
///
/// - When `field_id` is `Some(fid)`, validates that `fid` belongs to `comp.kind`, is not a
///   protected system field (`FLAGS`, `EDIT_SCOPE_OWNER_SUB`), and is type-compatible with `mode`.
/// - When `field_id` is `None`, deterministically selects the first `ComponentSpec` field on
///   `comp.kind` compatible with `mode` (or fails closed with `UnsupportedField`).
/// - Always forbids `ComponentRole::Logic` (`Logic`, `FormulaRoot`, `FormulaNode`) and
///   `ComponentKind::ContextRadialRoot` self-rewrites fail-closed.
pub fn plan_ref_node_spawn(
    store: &SceneStore,
    external_ref: FormulaExternalRef,
    field_id: Option<u32>,
    mode: FormulaRefSpawnMode,
) -> Result<FormulaRefNodeSpawnSpec, FormulaRefSpawnReject> {
    let FormulaExternalRef::Component {
        owner_entity_id,
        component_id,
        kind,
    } = external_ref
    else {
        return Err(FormulaRefSpawnReject::UnsupportedRefKind);
    };
    if owner_entity_id == 0 || component_id == 0 || !store.is_live(owner_entity_id) {
        return Err(FormulaRefSpawnReject::ReferenceNotLive);
    }
    let Some(comp) = store.component(component_id) else {
        return Err(FormulaRefSpawnReject::ReferenceNotLive);
    };
    if !comp.attached || comp.owner != owner_entity_id || comp.kind != kind {
        return Err(FormulaRefSpawnReject::ComponentNotAttached);
    }
    if comp.kind.role() == ComponentRole::Logic
        || comp.kind == ComponentKind::ContextRadialRoot
        || store.effective_context_radial_owner(comp.owner).is_err()
        || store.effective_edit_scope_owner(comp.owner).is_err()
    {
        return Err(FormulaRefSpawnReject::SelfRewriteForbidden);
    }

    let comp_spec = ComponentSpec::lookup(comp.kind);
    let (resolved_field_id, value_type) = match field_id {
        Some(fid) => {
            if !known_field_id(fid)
                || fid == edit_field_id::FLAGS
                || fid == edit_field_id::EDIT_SCOPE_OWNER_SUB
            {
                return Err(FormulaRefSpawnReject::UnsupportedField);
            }
            let field_spec = comp_spec
                .field(fid)
                .ok_or(FormulaRefSpawnReject::UnsupportedField)?;
            let vt = field_kind_to_formula_type(field_spec.kind, mode)?;
            (fid, vt)
        }
        None => {
            let mut found = None;
            let mut saw_read_only = false;
            for f in comp_spec.fields {
                if !known_field_id(f.field_id)
                    || f.field_id == edit_field_id::FLAGS
                    || f.field_id == edit_field_id::EDIT_SCOPE_OWNER_SUB
                {
                    continue;
                }
                match field_kind_to_formula_type(f.kind, mode) {
                    Ok(vt) => {
                        found = Some((f.field_id, vt));
                        break;
                    }
                    Err(FormulaRefSpawnReject::ReadOnlyField) => saw_read_only = true,
                    Err(_) => {}
                }
            }
            match found {
                Some(pair) => pair,
                None if saw_read_only => return Err(FormulaRefSpawnReject::ReadOnlyField),
                None => return Err(FormulaRefSpawnReject::UnsupportedField),
            }
        }
    };

    let display_name = match mode {
        FormulaRefSpawnMode::Source => "ReadField",
        FormulaRefSpawnMode::Drive => "DriveField",
        FormulaRefSpawnMode::Write => "SetField",
    };

    Ok(FormulaRefNodeSpawnSpec {
        op: mode.op(),
        value_type,
        target_component_id: component_id,
        field_id: resolved_field_id,
        field_channel: FormulaFieldChannel::Whole,
        display_name,
    })
}
