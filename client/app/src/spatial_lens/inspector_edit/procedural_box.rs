//! Procedural Box (+B) host-ID hierarchy macro and finalize EditBatch planner (s-736).
//!
//! Guarantees: deterministic Create sequence (`box` → `assets` → `view` → `mesh` → `material` → `render`),
//! single finalize EditBatch within `MAX_EDIT_BATCH_OPS`, and total proposal budget within SharedControlRate.
//! Non-guarantees: general node Create / Despawn publishing (see `node_lifecycle`).

use alchemy_shared_sim::{ComponentKind, PropValue};
use anyhow::{anyhow, Result};

use super::node_lifecycle::publish_create_node_inner;
use super::signing::{publish_edit_batch, validate_and_encode_client_field};
use crate::scene::SharedState;

/// s-736 +B hierarchy slot names (**Create order** after root `box`).
///
/// Logical nesting (not Create order):
/// `box(ObjectRoot+Grabbable)` → `assets{mesh(BoxMesh), material(PBS)}` +
/// `view{render(MeshRenderer+BoxCollider)}`.
///
/// Create sequence (this array): `box` → `assets` → `view` → `mesh` → `material` → `render`.
pub const PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES: &[&str] =
    &["box", "assets", "view", "mesh", "material", "render"];

/// Kinds attached on the `box` root in the finalize EditBatch (s-736).
pub const PROCEDURAL_BOX_ROOT_KINDS: &[alchemy_shared_sim::ComponentKind] = &[
    alchemy_shared_sim::ComponentKind::ObjectRoot,
    alchemy_shared_sim::ComponentKind::Grabbable,
];

/// Kinds attached on the `mesh` asset slot in the finalize EditBatch (s-736).
pub const PROCEDURAL_BOX_MESH_KINDS: &[alchemy_shared_sim::ComponentKind] =
    &[alchemy_shared_sim::ComponentKind::BoxMesh];

/// Kinds attached on the `material` asset slot in the finalize EditBatch (s-736).
pub const PROCEDURAL_BOX_MATERIAL_KINDS: &[alchemy_shared_sim::ComponentKind] =
    &[alchemy_shared_sim::ComponentKind::Material];

/// Kinds attached on the `render` slot in the finalize EditBatch (s-736; MeshRenderer first).
pub const PROCEDURAL_BOX_RENDER_KINDS: &[alchemy_shared_sim::ComponentKind] = &[
    alchemy_shared_sim::ComponentKind::MeshRenderer,
    alchemy_shared_sim::ComponentKind::BoxCollider,
];

/// Flattened Kind list across the hierarchy (test / Feel parity with s-718 stacking).
pub const PROCEDURAL_BOX_ATTACH_KINDS: &[alchemy_shared_sim::ComponentKind] = &[
    alchemy_shared_sim::ComponentKind::ObjectRoot,
    alchemy_shared_sim::ComponentKind::Grabbable,
    alchemy_shared_sim::ComponentKind::BoxMesh,
    alchemy_shared_sim::ComponentKind::Material,
    alchemy_shared_sim::ComponentKind::MeshRenderer,
    alchemy_shared_sim::ComponentKind::BoxCollider,
];

/// Next Create Commit the +B macro is waiting on (s-736 host-ID chain).
///
/// Keyed in [`crate::scene::SharedState::pending_procedural_box_macro_ops`] by `op_id`.
#[derive(Debug, Clone)]
pub enum ProceduralBoxMacroAwait {
    /// Root `box` Empty Create.
    BoxRoot,
    Assets {
        box_eid: u32,
        spawn_xyz: [f64; 3],
    },
    View {
        box_eid: u32,
        assets_eid: u32,
        spawn_xyz: [f64; 3],
    },
    Mesh {
        box_eid: u32,
        assets_eid: u32,
        view_eid: u32,
        spawn_xyz: [f64; 3],
    },
    Material {
        box_eid: u32,
        assets_eid: u32,
        view_eid: u32,
        mesh_eid: u32,
        spawn_xyz: [f64; 3],
    },
    /// `render` Create Commit: attach all kinds + MeshRenderer refs in one EditBatch
    /// (host control rate is 8/10s — intermediate per-Kind Attaches blow the budget).
    Render {
        box_eid: u32,
        mesh_eid: u32,
        material_eid: u32,
        spawn_xyz: [f64; 3],
    },
}

/// Parent + child slot name for the Create that follows Commit of `eid` at `step` (s-736).
///
/// `None` on [`ProceduralBoxMacroAwait::Render`] (final Attach/Ref batch only).
pub fn procedural_box_macro_next_child(
    step: &ProceduralBoxMacroAwait,
    eid: u32,
) -> Option<(u32, &'static str)> {
    match step {
        ProceduralBoxMacroAwait::BoxRoot => {
            Some((eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[1])) // assets under box
        }
        ProceduralBoxMacroAwait::Assets { box_eid, .. } => {
            Some((*box_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[2])) // view under box
        }
        ProceduralBoxMacroAwait::View { assets_eid, .. } => {
            Some((*assets_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[3])) // mesh under assets
        }
        ProceduralBoxMacroAwait::Mesh { assets_eid, .. } => {
            Some((*assets_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[4])) // material under assets
        }
        ProceduralBoxMacroAwait::Material { view_eid, .. } => {
            Some((*view_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[5])) // render under view
        }
        ProceduralBoxMacroAwait::Render { .. } => None,
    }
}

/// CreateNode then run the s-736 assets/view hierarchy macro after Commit (`+B`).
pub fn publish_create_node_with_procedural_box(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    publish_create_node_inner(
        shared,
        zenoh,
        op,
        None,
        false,
        Some(ProceduralBoxMacroAwait::BoxRoot),
    )
}

/// Intermediate Create in the +B hierarchy chain (register next await **before** put).
pub fn publish_create_node_procedural_box_step(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
    next: ProceduralBoxMacroAwait,
) -> Result<u64> {
    publish_create_node_inner(shared, zenoh, op, None, false, Some(next))
}

/// Empty child Create payload co-located with the root spawn pose (s-736).
pub fn procedural_box_empty_child(
    parent_entity_id: u32,
    name: &str,
    spawn_xyz: [f64; 3],
) -> alchemy_protocol::EditCreateNode {
    alchemy_protocol::EditCreateNode {
        parent_entity_id,
        name: name.into(),
        flags: 0,
        x: spawn_xyz[0],
        y: spawn_xyz[1],
        z: spawn_xyz[2],
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        half_extent: 0.0,
        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
        new_entity_id: 0,
    }
}

/// One Attach planned for the +B finalize EditBatch (s-736).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProceduralBoxFinalizeAttach {
    pub(super) owner: u32,
    pub(super) component_id: u64,
    pub(super) kind: ComponentKind,
}

/// Build finalize Attach list + MeshRenderer ComponentRef SetFields (no Zenoh put).
///
/// `alloc_cid` must return non-zero peer-partitioned component ids (same as Attach put path).
pub(super) fn procedural_box_finalize_plan(
    box_eid: u32,
    mesh_eid: u32,
    material_eid: u32,
    render_eid: u32,
    mut alloc_cid: impl FnMut() -> Result<u64>,
) -> Result<(
    Vec<ProceduralBoxFinalizeAttach>,
    Vec<alchemy_protocol::EditOp>,
)> {
    use alchemy_protocol::edit_field_id;
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::{EditAttachComponent, EditOp, EditSetField};

    if box_eid == 0 || mesh_eid == 0 || material_eid == 0 || render_eid == 0 {
        return Err(anyhow!(
            "procedural-box finalize requires non-zero entity ids"
        ));
    }

    let mut attaches: Vec<ProceduralBoxFinalizeAttach> = Vec::with_capacity(6);
    let mut push_attach = |owner: u32, kind: ComponentKind| -> Result<u64> {
        let cid = alloc_cid()?;
        if cid == 0 {
            return Err(anyhow!("allocated component_id must be non-zero"));
        }
        attaches.push(ProceduralBoxFinalizeAttach {
            owner,
            component_id: cid,
            kind,
        });
        Ok(cid)
    };

    for &kind in PROCEDURAL_BOX_ROOT_KINDS {
        let _ = push_attach(box_eid, kind)?;
    }
    let mut mesh_cid = 0u64;
    for &kind in PROCEDURAL_BOX_MESH_KINDS {
        let cid = push_attach(mesh_eid, kind)?;
        if mesh_cid == 0 {
            mesh_cid = cid;
        }
    }
    let mut material_cid = 0u64;
    for &kind in PROCEDURAL_BOX_MATERIAL_KINDS {
        let cid = push_attach(material_eid, kind)?;
        if material_cid == 0 {
            material_cid = cid;
        }
    }
    let mut renderer_cid = 0u64;
    for &kind in PROCEDURAL_BOX_RENDER_KINDS {
        let cid = push_attach(render_eid, kind)?;
        if kind == ComponentKind::MeshRenderer {
            renderer_cid = cid;
        }
    }
    if mesh_cid == 0 || material_cid == 0 || renderer_cid == 0 {
        return Err(anyhow!(
            "procedural-box finalize missing mesh/material/renderer component id"
        ));
    }

    let mut ops: Vec<EditOp> = Vec::with_capacity(attaches.len() + 2);
    for a in &attaches {
        ops.push(EditOp {
            op: Some(Op::AttachComponent(EditAttachComponent {
                entity_id: a.owner,
                component_id: a.component_id,
                component_kind: u32::from(a.kind.as_u16()),
            })),
        });
    }
    for (field_id, target) in [
        (edit_field_id::MESH_RENDERER_MESH, mesh_cid),
        (edit_field_id::MESH_RENDERER_MATERIAL, material_cid),
    ] {
        let bytes =
            validate_and_encode_client_field(field_id, &PropValue::ComponentRef(target), &[])?;
        ops.push(EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: render_eid,
                field_id,
                value: bytes,
                expected_value_hash: Vec::new(),
                component_id: renderer_cid,
            })),
        });
    }
    debug_assert!(ops.len() <= alchemy_protocol::MAX_EDIT_BATCH_OPS);
    Ok((attaches, ops))
}

/// Final +B step: one EditBatch for all Kind Attaches + MeshRenderer ComponentRefs (s-736).
///
/// Keeps the host-ID Create chain at 6 proposals + this 1 batch (=7), under the shared
/// control rate of 8/10s. Intermediate per-Kind Attaches previously exhausted the budget
/// before `render` could be created.
pub fn publish_procedural_box_finalize_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    box_eid: u32,
    mesh_eid: u32,
    material_eid: u32,
    render_eid: u32,
) -> Result<u64> {
    let actor = shared.local_actor_id();
    let (attaches, ops) =
        procedural_box_finalize_plan(box_eid, mesh_eid, material_eid, render_eid, || {
            let cid = alchemy_client_core::undo_stack::allocate_undo_component_id(actor);
            if cid == 0 {
                Err(anyhow!("allocated component_id must be non-zero"))
            } else {
                Ok(cid)
            }
        })?;
    // One SoftLease EditBatch: Attaches + MeshRenderer Ref sets. Undo records Attaches only;
    // Ref fields reverse via host authority / Despawn of the macro subtree (not field-level Undo).
    let op_id = publish_edit_batch(shared, zenoh, ops)?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        for a in attaches {
            stack.record_attach_component(a.owner, a.component_id, a.kind);
        }
    }
    Ok(op_id)
}
