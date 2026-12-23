//! Tests for s-1001 physics projection parity: child render-slot selection, invalid/disabled
//! `RigidBody`, both parent and child having valid `RigidBody`, and unconfirmable parent chains.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    entity_enclosing_rigid_body, ComponentKind, CrdtOp, PropValue, SceneStore, MAX_PARENT_HOPS,
    TRASH_ENTITY_ID,
};

use super::*;

/// Builds a Resonite-style `+B` Create Box hierarchy (`box[ObjectRoot]` -> `view` ->
/// `render[MeshRenderer+BoxCollider]`, `assets` -> `mesh[BoxMesh]` + `material[Material]`).
pub(super) fn make_create_box_hierarchy(
    parent_rb: Option<(bool, Option<f32>)>,
    child_rb: Option<(bool, Option<f32>)>,
) -> Result<(SceneStore, u32, u32), String> {
    let mut store = SceneStore::new();
    let mut tick = 1u64;
    let box_root = 100u32;
    let assets_slot = 101u32;
    let mesh_slot = 102u32;
    let mat_slot = 105u32;
    let view_slot = 103u32;
    let render_slot = 104u32;

    for (node, parent) in [
        (box_root, None),
        (assets_slot, Some(box_root)),
        (mesh_slot, Some(assets_slot)),
        (mat_slot, Some(assets_slot)),
        (view_slot, Some(box_root)),
        (render_slot, Some(view_slot)),
    ] {
        apply_op(
            &mut store,
            CrdtOp::SpawnNode {
                ts: ts(tick),
                node,
                parent,
            },
        )?;
        tick += 1;
    }

    apply_op(
        &mut store,
        CrdtOp::SetProperty {
            ts: ts(tick),
            node: box_root,
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(b"user-self-canary-42".to_vec()),
        },
    )?;
    tick += 1;
    for (cid, owner, kind) in [
        (1000, box_root, ComponentKind::ObjectRoot),
        (1001, mesh_slot, ComponentKind::BoxMesh),
        (1004, mat_slot, ComponentKind::Material),
        (1002, render_slot, ComponentKind::MeshRenderer),
        (1003, render_slot, ComponentKind::BoxCollider),
    ] {
        apply_op(
            &mut store,
            CrdtOp::AttachComponent {
                ts: ts(tick),
                component_id: cid,
                owner,
                kind,
            },
        )?;
        tick += 1;
    }
    for (prop_key, target_cid) in [
        (edit_field_id::MESH_RENDERER_MESH, 1001),
        (edit_field_id::MESH_RENDERER_MATERIAL, 1004),
    ] {
        apply_op(
            &mut store,
            CrdtOp::SetComponentProperty {
                ts: ts(tick),
                component_id: 1002,
                prop_key,
                value: PropValue::ComponentRef(target_cid),
            },
        )?;
        tick += 1;
    }

    for (rb_spec, owner, cid) in [(parent_rb, box_root, 1010), (child_rb, render_slot, 1020)] {
        if let Some((enabled, mass_override)) = rb_spec {
            apply_op(
                &mut store,
                CrdtOp::AttachComponent {
                    ts: ts(tick),
                    component_id: cid,
                    owner,
                    kind: ComponentKind::RigidBody,
                },
            )?;
            tick += 1;
            if !enabled {
                apply_op(
                    &mut store,
                    CrdtOp::SetComponentEnabled {
                        ts: ts(tick),
                        component_id: cid,
                        enabled: false,
                    },
                )?;
                tick += 1;
            }
            if let Some(m) = mass_override {
                apply_op(
                    &mut store,
                    CrdtOp::SetComponentProperty {
                        ts: ts(tick),
                        component_id: cid,
                        prop_key: edit_field_id::RIGID_BODY_MASS,
                        value: PropValue::F32(m),
                    },
                )?;
                tick += 1;
            }
        }
    }

    Ok((store, box_root, render_slot))
}

#[test]
fn physics_projection_parity_child_render_slot_invalid_rb_both_rb_and_unknown() -> Result<(), String>
{
    // 1. Child render slot selected with no RigidBody anywhere -> None.
    let (store_none, _, render_slot) = make_create_box_hierarchy(None, None)?;
    assert_eq!(entity_enclosing_rigid_body(&store_none, render_slot), None);
    assert_eq!(
        observe_selected_box(&store_none, render_slot).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::None,
        }
    );

    // 2. Child render slot selected with valid RigidBody on parent ObjectRoot -> Parent.
    let (store_parent, box_root, render_slot) =
        make_create_box_hierarchy(Some((true, None)), None)?;
    assert_eq!(
        entity_enclosing_rigid_body(&store_parent, render_slot),
        Some(box_root)
    );
    assert_eq!(
        observe_selected_box(&store_parent, render_slot).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::Parent,
        }
    );

    // 3. Disabled RigidBody on child & disabled on parent -> None (fail-closed invalid RB).
    let (store_disabled, _, render_slot) =
        make_create_box_hierarchy(Some((false, None)), Some((false, None)))?;
    assert_eq!(
        entity_enclosing_rigid_body(&store_disabled, render_slot),
        None
    );
    assert_eq!(
        observe_selected_box(&store_disabled, render_slot).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::None,
        }
    );

    // 4. Invalid mass (<= 0) RigidBody on child, valid RigidBody on parent -> falls through to Parent.
    let (store_invalid_child, box_root, render_slot) =
        make_create_box_hierarchy(Some((true, None)), Some((true, Some(-1.0))))?;
    assert_eq!(
        entity_enclosing_rigid_body(&store_invalid_child, render_slot),
        Some(box_root)
    );
    assert_eq!(
        observe_selected_box(&store_invalid_child, render_slot).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::Parent,
        }
    );

    // 5. Both parent and child have valid RigidBody -> nearest wins (`Self_`).
    let (store_both, _, render_slot) =
        make_create_box_hierarchy(Some((true, None)), Some((true, None)))?;
    assert_eq!(
        entity_enclosing_rigid_body(&store_both, render_slot),
        Some(render_slot)
    );
    assert_eq!(
        observe_selected_box(&store_both, render_slot).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::Self_,
        }
    );

    // 6. Ancestor at hop `MAX_PARENT_HOPS + 1` has valid RigidBody -> `entity_enclosing_rigid_body`
    // returns `None`, so observation reports `Unknown` (never `Parent`).
    let mut hop_cap_store = SceneStore::new();
    let total = (MAX_PARENT_HOPS as u32) + 2;
    let mut tick = 1u64;
    for i in 1..=total {
        let parent = if i == 1 { None } else { Some(i - 1) };
        apply_op(
            &mut hop_cap_store,
            CrdtOp::SpawnNode {
                ts: ts(tick),
                node: i,
                parent,
            },
        )?;
        tick += 1;
    }
    apply_op(
        &mut hop_cap_store,
        CrdtOp::AttachComponent {
            ts: ts(tick),
            component_id: 5001,
            owner: 1,
            kind: ComponentKind::RigidBody,
        },
    )?;
    tick += 1;
    apply_op(
        &mut hop_cap_store,
        CrdtOp::AttachComponent {
            ts: ts(tick),
            component_id: 5002,
            owner: total,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    assert_eq!(entity_enclosing_rigid_body(&hop_cap_store, total), None);
    assert_eq!(
        observe_selected_box(&hop_cap_store, total).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Unknown,
            rigid_body: ObservedRigidBodyScope::Unknown,
        }
    );

    // 7. Trashed (non-live) parent -> Unknown.
    let mut broken_parent_store = SceneStore::new();
    apply_op(
        &mut broken_parent_store,
        CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        },
    )?;
    apply_op(
        &mut broken_parent_store,
        CrdtOp::SpawnNode {
            ts: ts(2),
            node: 11,
            parent: Some(10),
        },
    )?;
    apply_op(
        &mut broken_parent_store,
        CrdtOp::AttachComponent {
            ts: ts(3),
            component_id: 6001,
            owner: 11,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    apply_op(
        &mut broken_parent_store,
        CrdtOp::MoveNode {
            ts: ts(4),
            node: 10,
            new_parent: Some(TRASH_ENTITY_ID),
        },
    )?;
    assert_eq!(entity_enclosing_rigid_body(&broken_parent_store, 11), None);
    assert_eq!(
        observe_selected_box(&broken_parent_store, 11).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Unknown,
            rigid_body: ObservedRigidBodyScope::Unknown,
        }
    );

    Ok(())
}
