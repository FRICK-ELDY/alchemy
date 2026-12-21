use std::sync::Arc;

use super::bindings::*;
use super::inspector_fields::*;
use super::layout::*;
use super::state::*;
use super::*;
use crate::lighting::FrameLightsPacker;
use crate::scene::{CameraLook, EntityPose};
use crate::spatial_lens::binding::{
    attach_category_binding, attach_kind_binding, comp_field_binding, encode_hierarchy_binding,
    COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY,
};
use crate::spatial_lens::frame_view::{FrameViewPair, InspectorDraft, NODE_PROP_NAME};
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim, UiPrimKind};
use crate::sync::epoch_view::{sync_topology_flat_roots, EpochViewState};
use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::tape::{EpochSheet, WorldTransformf64};
use alchemy_shared_sim::{
    ComponentCategory, ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue, SceneStore,
    ALL_COMPONENT_SPECS,
};

fn epoch_with_one_row() -> EpochViewState {
    let state = EpochViewState::new();
    {
        let mut live = EpochSheet::with_capacity(2);
        let a = live.alloc_row();
        live.owner_scope[a.row_id as usize] = 42;
        live.set_transform(a.row_id, WorldTransformf64::identity_at([1.25, 2.5, -3.0]))
            .unwrap();
        state
            .snapshots
            .publish_arcs(Arc::new(live.clone()), Arc::new(live), 1);
    }
    sync_topology_flat_roots(&state);
    state
}

fn frame_with_entity(entity_id: u32) -> FrameViewPair {
    let mut store = SceneStore::new();
    assert!(store.seed_node(entity_id, None));
    FrameViewPair::new(None, Arc::new(store))
}

#[test]
fn initial_state_is_blank_until_home_clicked_and_clear_resets() {
    let epoch = epoch_with_one_row();
    let frame = frame_with_entity(42);
    let pending = PendingEditOverlay::default();
    let mut state = SpatialLensState {
        visible: true,
        ..Default::default()
    };
    let mut headers = Vec::new();
    let mut prims = Vec::new();

    // Initially blank: no hierarchy rows, no selected object fields.
    let n0 = pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert_eq!(n0, 0);
    assert!(!prims.iter().any(|p| p.binding_id == hierarchy_binding(0)));
    assert!(!prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));

    // Open Root -> hierarchy row 0 appears.
    let (consumed, act) =
        state.handle_click_with_frame(INSPECT_ACTION_OPEN_ROOT, &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    let n1 = pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert_eq!(n1, 1);
    assert!(prims.iter().any(|p| p.binding_id == hierarchy_binding(0)));

    // Select hierarchy row 0 -> selected_entity_id = Some(42).
    let (consumed, act) =
        state.handle_click_with_frame(hierarchy_binding(0), &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert_eq!(state.selected_entity_id, Some(42));
    pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));

    // Clear hierarchy resets selection and closes root.
    let (consumed, _) =
        state.handle_click_with_frame(INSPECT_ACTION_CLEAR_HIERARCHY, &frame, &pending, &epoch);
    assert!(consumed);
    assert_eq!(state.selected_entity_id, None);
    let n2 = pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert_eq!(n2, 0);
}

#[test]
fn component_attach_detach_collapse_and_enum_click_emit_actions() {
    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    assert!(store.seed_node(42, None));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 0),
            component_id: 1001,
            owner: 42,
            kind: ComponentKind::Material,
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(2, 0),
            component_id: 1002,
            owner: 42,
            kind: ComponentKind::Light,
        })
        .is_success());
    let frame = FrameViewPair::new(None, Arc::new(store));

    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(42),
        ..Default::default()
    };

    // Attach Light via browser kind binding emits AttachComponent with a non-colliding id.
    state.attach_menu_open = true;
    let (consumed, act) = state.handle_click_with_frame(
        attach_kind_binding(ComponentKind::Light.as_u16()),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed);
    assert!(matches!(
        act,
        Some(InspectorAction::AttachComponent {
            entity_id: 42,
            component_id,
            kind: ComponentKind::Light,
        }) if component_id != 0 && component_id != 1001 && component_id != 1002
    ));
    assert!(!state.attach_menu_open);

    // Collapse component 0 (1001) toggles collapsed_components locally (no network action).
    let (consumed, act) =
        state.handle_click_with_frame(comp_toggle_binding(0), &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert!(state.collapsed_components.contains(&1001));

    // Remove component 1 (1002) emits DetachComponent(1002).
    let (consumed, act) =
        state.handle_click_with_frame(comp_remove_binding(1), &frame, &pending, &epoch);
    assert!(consumed);
    assert_eq!(
        act,
        Some(InspectorAction::DetachComponent { component_id: 1002 })
    );

    // Enum click on Light kind (comp_slot=1, field_idx=0) emits SetComponentField.
    let light_kind_binding = comp_field_binding(1, 0, 0);
    let (consumed, act) =
        state.handle_click_with_frame(light_kind_binding, &frame, &pending, &epoch);
    assert!(consumed);
    assert_eq!(
        act,
        Some(InspectorAction::SetComponentField {
            entity_id: 42,
            component_id: 1002,
            field_id: edit_field_id::LIGHT_KIND,
            value: PropValue::U32(1),
        })
    );
}

#[test]
fn two_same_kind_lights_drag_draft_and_release_commit_independently() {
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    assert!(store.seed_node(42, None));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 0),
            component_id: 1001,
            owner: 42,
            kind: ComponentKind::Light,
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(2, 0),
            component_id: 1002,
            owner: 42,
            kind: ComponentKind::Light,
        })
        .is_success());
    let frame = FrameViewPair::new(None, Arc::new(store));

    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(42),
        ..Default::default()
    };

    // Light A = comp_slot 0, LIGHT_RANGE = field_idx 2 (0=Kind, 1=Color, 2=Range, 3=SpotAngles).
    let light_a_range = comp_field_binding(0, 2, 0);
    let epoch = epoch_with_one_row();
    let base = state
        .scalar_value_for_binding(light_a_range, &frame, &pending, &epoch)
        .expect("Light A range");
    assert!(state.apply_scalar_drag_for_binding(
        light_a_range,
        &frame,
        &pending,
        base,
        100.0,
        50.0,
    ));
    // Published SceneStore is never mutated during drag.
    assert_eq!(
        frame
            .scene
            .component_property(1001, edit_field_id::LIGHT_RANGE),
        None
    );
    // Release emits SetComponentField targeting only Light A (1001).
    let action = state.finish_scalar_drag(&epoch).expect("commit action");
    assert!(matches!(
        action,
        InspectorAction::SetComponentField {
            entity_id: 42,
            component_id: 1001,
            field_id: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(v),
        } if (v - (base + 5.0)).abs() < 1e-4
    ));
}

#[test]
fn same_frame_arc_scene_store_drives_hierarchy_inspector_and_frame_lights_packer() {
    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    assert!(store.seed_node(42, None));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 0),
            component_id: 2001,
            owner: 42,
            kind: ComponentKind::Light,
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(2, 0),
            component_id: 2001,
            prop_key: edit_field_id::LIGHT_KIND,
            value: PropValue::U32(2), // Point light
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(3, 0),
            component_id: 2001,
            prop_key: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(18.0),
        })
        .is_success());

    // Single frozen FrameViewPair shared across Hierarchy, Inspector, and 3D Light packing.
    let frame = FrameViewPair::new(None, Arc::new(store));
    let mut state = SpatialLensState {
        visible: true,
        hierarchy_root_open: true,
        selected_entity_id: Some(42),
        ..Default::default()
    };
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    let n = pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert_eq!(n, 1);
    assert!(prims
        .iter()
        .any(|p| p.binding_id == comp_field_binding(0, 2, 0)));

    let mut packer = FrameLightsPacker::new_default();
    packer.pack_from_frame(&frame);
    assert_eq!(packer.punctual_count(), 1);
}

#[test]
fn scrub_selected_entity_clears_when_removed_and_returns_scrub_entity() {
    let empty_frame = FrameViewPair::new(None, Arc::new(SceneStore::new()));
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(42),
        scrub: Some(InspectorScrub {
            field_binding: INSPECT_FIELD_POS_X,
            row: 0,
            entity_id: 42,
            start_uv: [0.0, 0.0],
            last_uv: [0.0, 0.0],
            base_xyz: [0.0; 3],
            draft_xyz: [1.0, 0.0, 0.0],
            dirty: [true, false, false],
            expected_hash: [[0; 32]; 3],
        }),
        ..Default::default()
    };
    assert_eq!(scrub_selected_entity(&mut state, &empty_frame), Some(42));
    assert_eq!(state.selected_entity_id, None);
    assert!(state.scrub.is_none());
}

#[test]
fn binding_ids_do_not_collide_with_hierarchy() {
    for id in [
        INSPECT_FIELD_POS_X,
        INSPECT_FIELD_POS_Y,
        INSPECT_FIELD_POS_Z,
        INSPECT_FIELD_MAT_SHADER,
        INSPECT_FIELD_MAT_METALLIC,
        INSPECT_FIELD_MAT_ROUGHNESS,
        INSPECT_FIELD_LIGHT_KIND,
        INSPECT_FIELD_LIGHT_RANGE,
        INSPECT_ACTION_OPEN_ROOT,
        INSPECT_ACTION_CLEAR_HIERARCHY,
        INSPECT_ACTION_CREATE_EMPTY,
        INSPECT_ACTION_CREATE_BOX,
        INSPECT_ACTION_CREATE_SPHERE,
        INSPECT_ACTION_CREATE_LIGHT,
        INSPECT_ACTION_DELETE_NODE,
        INSPECT_ACTION_REPARENT_MODE,
        INSPECT_ACTION_REPARENT_ROOT,
        INSPECT_ACTION_SAVE_PREFAB,
        INSPECT_FIELD_NAME,
        INSPECT_FIELD_ACTIVE,
    ] {
        assert_eq!(decode_hierarchy_binding(id), None);
    }
}

#[test]
fn s13_crud_ui_create_rename_active_reparent_delete_and_save_prefab() {
    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));
    let frame = FrameViewPair::new(None, Arc::new(store));

    let mut state = SpatialLensState {
        visible: true,
        hierarchy_root_open: true,
        selected_entity_id: Some(10),
        ..Default::default()
    };

    // 1) Create Empty / Box / Sphere / Light under selected entity 10.
    let (_, act_e) =
        state.handle_click_with_frame(INSPECT_ACTION_CREATE_EMPTY, &frame, &pending, &epoch);
    assert!(matches!(
        act_e,
        Some(InspectorAction::CreateNode {
            parent_entity_id: 10,
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: false,
            ..
        })
    ));
    let (_, act_b) =
        state.handle_click_with_frame(INSPECT_ACTION_CREATE_BOX, &frame, &pending, &epoch);
    // s-736: +B = Empty `box` seed + hierarchy macro flag (not BOX primitive).
    assert!(matches!(
        act_b,
        Some(InspectorAction::CreateNode {
            parent_entity_id: 10,
            name,
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: true,
            ..
        }) if name == "box"
    ));
    let (_, act_s) =
        state.handle_click_with_frame(INSPECT_ACTION_CREATE_SPHERE, &frame, &pending, &epoch);
    assert!(matches!(
        act_s,
        Some(InspectorAction::CreateNode {
            parent_entity_id: 10,
            primitive_kind: alchemy_protocol::primitive_kind::SPHERE,
            attach_light: false,
            attach_procedural_box: false,
            ..
        })
    ));
    let (_, act_l) =
        state.handle_click_with_frame(INSPECT_ACTION_CREATE_LIGHT, &frame, &pending, &epoch);
    assert!(matches!(
        act_l,
        Some(InspectorAction::CreateNode {
            parent_entity_id: 10,
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: true,
            attach_procedural_box: false,
            ..
        })
    ));

    // 2) Rename via inline Name field -> finish_name_edit emits SetNodeField(NODE_NAME).
    let (consumed, _) = state.handle_click_with_frame(INSPECT_FIELD_NAME, &frame, &pending, &epoch);
    assert!(consumed);
    assert!(state.is_editing_name());
    state.on_name_text_input("Lamp");
    let rename_act = state.finish_name_edit().expect("rename commit");
    assert_eq!(
        rename_act,
        InspectorAction::SetNodeField {
            entity_id: 10,
            field_id: alchemy_protocol::edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"Lamp".to_vec()),
        }
    );

    // 3) Active toggle emits SetNodeField(NODE_ACTIVE, false).
    let (_, act_active) =
        state.handle_click_with_frame(INSPECT_FIELD_ACTIVE, &frame, &pending, &epoch);
    assert_eq!(
        act_active,
        Some(InspectorAction::SetNodeField {
            entity_id: 10,
            field_id: alchemy_protocol::edit_field_id::NODE_ACTIVE,
            value: PropValue::Bool(false),
        })
    );

    // 4) Reparent mode -> clicking row 1 (entity 20) emits ReparentNode(10 -> 20).
    let _ = state.handle_click_with_frame(INSPECT_ACTION_REPARENT_MODE, &frame, &pending, &epoch);
    assert_eq!(state.reparent_pending_child, Some(10));
    let (_, act_rep) =
        state.handle_click_with_frame(hierarchy_binding(1), &frame, &pending, &epoch);
    assert_eq!(
        act_rep,
        Some(InspectorAction::ReparentNode {
            child_entity_id: 10,
            new_parent_entity_id: 20,
        })
    );
    assert_eq!(state.reparent_pending_child, None);

    // 5) Reparent mode -> clicking * Root emits ReparentNode(10 -> 0).
    let _ = state.handle_click_with_frame(INSPECT_ACTION_REPARENT_MODE, &frame, &pending, &epoch);
    let (_, act_rep_root) =
        state.handle_click_with_frame(INSPECT_ACTION_REPARENT_ROOT, &frame, &pending, &epoch);
    assert_eq!(
        act_rep_root,
        Some(InspectorAction::ReparentNode {
            child_entity_id: 10,
            new_parent_entity_id: 0,
        })
    );

    // 6) Save Prefab emits SaveSubtreePrefab(10).
    let (_, act_pref) =
        state.handle_click_with_frame(INSPECT_ACTION_SAVE_PREFAB, &frame, &pending, &epoch);
    assert_eq!(
        act_pref,
        Some(InspectorAction::SaveSubtreePrefab { root_entity_id: 10 })
    );

    // 7) Delete emits DeleteNode(10) and clears selection.
    let (_, act_del) =
        state.handle_click_with_frame(INSPECT_ACTION_DELETE_NODE, &frame, &pending, &epoch);
    assert_eq!(act_del, Some(InspectorAction::DeleteNode { entity_id: 10 }));
    assert_eq!(state.selected_entity_id, None);
}

#[test]
fn s14_gizmo_toolbar_and_multi_select_actions() {
    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));
    assert!(store.seed_node(30, None));
    let frame = FrameViewPair::new(None, Arc::new(store));

    let mut state = SpatialLensState {
        visible: true,
        hierarchy_root_open: true,
        selected_entity_id: Some(10),
        ..Default::default()
    };

    // 1) Gizmo Mode / Space / Snap toolbar buttons update state cleanly.
    let (c, a) =
        state.handle_click_with_frame(INSPECT_ACTION_GIZMO_ROTATE, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert_eq!(
        state.gizmo_mode,
        alchemy_client_core::gizmo::GizmoMode::Rotate
    );

    let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_SPACE, &frame, &pending, &epoch);
    assert_eq!(
        state.gizmo_space,
        alchemy_client_core::gizmo::GizmoSpace::Local
    );

    let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_SNAP, &frame, &pending, &epoch);
    assert!((state.gizmo_snap.angle_step_deg - 15.0).abs() < 1e-4);

    let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_SCALE, &frame, &pending, &epoch);
    assert_eq!(
        state.gizmo_mode,
        alchemy_client_core::gizmo::GizmoMode::Scale
    );
    let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_TRANSLATE, &frame, &pending, &epoch);
    assert_eq!(
        state.gizmo_mode,
        alchemy_client_core::gizmo::GizmoMode::Translate
    );

    // 2) Multi-select mode toggles additional entities via Hierarchy clicks.
    let _ =
        state.handle_click_with_frame(INSPECT_ACTION_MULTI_SELECT_TOGGLE, &frame, &pending, &epoch);
    assert!(state.multi_select_mode);
    let _ = state.handle_click_with_frame(hierarchy_binding(1), &frame, &pending, &epoch);
    let _ = state.handle_click_with_frame(hierarchy_binding(2), &frame, &pending, &epoch);
    assert_eq!(state.all_selected_entity_ids(), vec![10, 20, 30]);
    assert!(state.is_entity_selected(10) && state.is_entity_selected(30));

    // 3) Multi-Duplicate and Multi-Delete emit batch actions.
    let (_, act_dup) =
        state.handle_click_with_frame(INSPECT_ACTION_MULTI_DUPLICATE, &frame, &pending, &epoch);
    assert_eq!(
        act_dup,
        Some(InspectorAction::DuplicateMulti {
            entity_ids: vec![10, 20, 30],
        })
    );

    let (_, act_del) =
        state.handle_click_with_frame(INSPECT_ACTION_MULTI_DELETE, &frame, &pending, &epoch);
    assert_eq!(
        act_del,
        Some(InspectorAction::DeleteMulti {
            entity_ids: vec![10, 20, 30],
        })
    );
    // Selection is preserved until dispatch succeeds (or dead entities are pruned on next scene).
    assert_eq!(state.all_selected_entity_ids(), vec![10, 20, 30]);
}

#[test]
fn s15_dod_ui_ref_bind_and_duplicate_independent_switch_light() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        apply_duplicate_plan_sparse, export_subtree_prefab, remap_subtree_prefab, ComponentKind,
        CrdtOp, DualAstKernel, ExternalRefPolicy, LogicEffect, OpTimestamp,
    };

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    let mut lamport = 1u64;
    let next_ts = |l: &mut u64| {
        *l += 1;
        OpTimestamp::new(*l, 1)
    };
    // Subtree: Parent(10) -> Switch(11) + Lamp(12, Light 200 initially OFF).
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(11, Some(10)));
    assert!(store.seed_node(12, Some(10)));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(&mut lamport),
            component_id: 200,
            owner: 12,
            kind: ComponentKind::Light,
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentEnabled {
            ts: next_ts(&mut lamport),
            component_id: 200,
            enabled: false,
        })
        .is_success());

    let mut state = SpatialLensState {
        visible: true,
        hierarchy_root_open: true,
        selected_entity_id: Some(11),
        ..Default::default()
    };

    // 1) Attach Logic component to Switch(11) via attach browser kind binding.
    let frame0 = FrameViewPair::new(None, Arc::new(store.clone()));
    state.attach_menu_open = true;
    let (_, act_attach) = state.handle_click_with_frame(
        attach_kind_binding(ComponentKind::Logic.as_u16()),
        &frame0,
        &pending,
        &epoch,
    );
    let switch_cid = match act_attach {
        Some(InspectorAction::AttachComponent {
            entity_id: 11,
            component_id,
            kind: ComponentKind::Logic,
        }) => {
            assert!(store
                .apply_sparse(CrdtOp::AttachComponent {
                    ts: next_ts(&mut lamport),
                    component_id,
                    owner: 11,
                    kind: ComponentKind::Logic,
                })
                .is_success());
            component_id
        }
        other => panic!("expected AttachComponent(Logic), got {other:?}"),
    };

    // Locate Target Entity, Target Comp, and Trigger Pulse field indices from LOGIC_FIELD_SPECS.
    let logic_spec = ComponentSpec::lookup(ComponentKind::Logic);
    let target_e_fi = logic_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::LOGIC_TARGET_ENTITY)
        .expect("target entity field") as u16;
    let target_c_fi = logic_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::LOGIC_TARGET_COMPONENT)
        .expect("target component field") as u16;
    let pulse_fi = logic_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::LOGIC_PULSE)
        .expect("pulse field") as u16;

    // 2) Click [Bind] on Target Entity -> 3D laser click Lamp(12) -> binds EntityRef(12).
    let frame1 = FrameViewPair::new(None, Arc::new(store.clone()));
    let bind_e_btn = comp_field_binding(0, target_e_fi, COMP_FIELD_SUB_PRIMARY);
    let (consumed, act) = state.handle_click_with_frame(bind_e_btn, &frame1, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert!(state.is_ref_bind_pending());

    let act_bind_e = state
        .try_complete_world_ref_bind(12, &frame1)
        .expect("laser EntityRef bind");
    assert!(!state.is_ref_bind_pending());
    assert_eq!(
        act_bind_e,
        InspectorAction::SetComponentField {
            entity_id: 11,
            component_id: switch_cid,
            field_id: edit_field_id::LOGIC_TARGET_ENTITY,
            value: PropValue::EntityRef(12),
        }
    );
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(&mut lamport),
            component_id: switch_cid,
            prop_key: edit_field_id::LOGIC_TARGET_ENTITY,
            value: PropValue::EntityRef(12),
        })
        .is_success());

    // 3) Test [Clr] clears reference back to 0, then re-bind via Hierarchy row click.
    let clr_e_btn = comp_field_binding(0, target_e_fi, COMP_FIELD_SUB_CLEAR);
    let (_, act_clr) = state.handle_click_with_frame(clr_e_btn, &frame1, &pending, &epoch);
    assert_eq!(
        act_clr,
        Some(InspectorAction::SetComponentField {
            entity_id: 11,
            component_id: switch_cid,
            field_id: edit_field_id::LOGIC_TARGET_ENTITY,
            value: PropValue::EntityRef(0),
        })
    );

    // 4) Click [Bind] on Target Comp -> click Lamp(12) in Hierarchy (keeps bind mode!) -> click Component Header [Pick] -> ComponentRef(200).
    let frame2 = FrameViewPair::new(None, Arc::new(store.clone()));
    let bind_c_btn = comp_field_binding(0, target_c_fi, COMP_FIELD_SUB_PRIMARY);
    let (consumed, _) = state.handle_click_with_frame(bind_c_btn, &frame2, &pending, &epoch);
    assert!(consumed && state.is_ref_bind_pending());
    // Click Lamp(12) row in Hierarchy via real UI binding; switches Inspector to 12 while keeping ComponentRef bind mode active!
    let lamp_vis_idx = state
        .ensure_hierarchy_cache(&frame2)
        .iter()
        .position(|r| r.entity_id == 12)
        .expect("Lamp(12) row in hierarchy") as u32;
    let (consumed_row, act_row) = state.handle_click_with_frame(
        encode_hierarchy_binding(lamp_vis_idx),
        &frame2,
        &pending,
        &epoch,
    );
    assert!(consumed_row && act_row.is_none());
    assert_eq!(state.selected_entity_id, Some(12));
    assert!(
            state.is_ref_bind_pending(),
            "selecting another entity via Hierarchy during ComponentRef bind must preserve pending mode for [Pick]"
        );
    // Verify packing emits the [Pick] button on Lamp(12)'s Light component header.
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack_personal_lens_with_frame(
        &mut state,
        &frame2,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert!(
        prims
            .iter()
            .any(|p| p.binding_id == comp_pick_ref_binding(0)),
        "ComponentRef pending mode must expose [Pick] button on component header"
    );
    let (_, act_pick_c) =
        state.handle_click_with_frame(comp_pick_ref_binding(0), &frame2, &pending, &epoch);
    assert_eq!(
        act_pick_c,
        Some(InspectorAction::SetComponentField {
            entity_id: 11,
            component_id: switch_cid,
            field_id: edit_field_id::LOGIC_TARGET_COMPONENT,
            value: PropValue::ComponentRef(200),
        })
    );
    assert!(!state.is_ref_bind_pending());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(&mut lamport),
            component_id: switch_cid,
            prop_key: edit_field_id::LOGIC_TARGET_COMPONENT,
            value: PropValue::ComponentRef(200),
        })
        .is_success());

    // 5) S11 Duplicate entire subtree (10 -> 11, 12) and verify independent driving via UI [Fire Pulse]!
    let prefab = export_subtree_prefab(&store, 10).expect("export subtree");
    let mut next_e = 100u32;
    let mut next_c = 1000u64;
    let plan = remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = next_e;
            next_e += 1;
            Some(id)
        },
        || {
            let id = next_c;
            next_c += 1;
            Some(id)
        },
        ExternalRefPolicy::Keep,
        next_ts(&mut lamport),
    )
    .expect("remap duplicate");
    let dup_switch_eid = plan
        .remap
        .entity_map
        .iter()
        .find(|&&(o, _)| o == 11)
        .map(|&(_, n)| n)
        .unwrap();
    let dup_switch_cid = plan
        .remap
        .component_map
        .iter()
        .find(|&&(o, _)| o == switch_cid)
        .map(|&(_, n)| n)
        .unwrap();
    let dup_light_cid = plan
        .remap
        .component_map
        .iter()
        .find(|&&(o, _)| o == 200)
        .map(|&(_, n)| n)
        .unwrap();
    assert!(apply_duplicate_plan_sparse(&mut store, &plan));

    let mut kernel = DualAstKernel::new();
    assert!(kernel.step(&store, 1.0 / 60.0).is_empty());

    // Click [Fire Pulse] on ORIGINAL Switch(11) via UI: drives ONLY original Light(200).
    state.selected_entity_id = Some(11);
    let frame_orig = FrameViewPair::new(None, Arc::new(store.clone()));
    let pulse_btn = comp_field_binding(0, pulse_fi, COMP_FIELD_SUB_PRIMARY);
    let (_, act_pulse_orig) =
        state.handle_click_with_frame(pulse_btn, &frame_orig, &pending, &epoch);
    assert_eq!(
        act_pulse_orig,
        Some(InspectorAction::SetComponentField {
            entity_id: 11,
            component_id: switch_cid,
            field_id: edit_field_id::LOGIC_PULSE,
            value: PropValue::U32(1),
        })
    );
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(&mut lamport),
            component_id: switch_cid,
            prop_key: edit_field_id::LOGIC_PULSE,
            value: PropValue::U32(1),
        })
        .is_success());
    assert_eq!(
        kernel.step(&store, 1.0 / 60.0),
        &[LogicEffect::SetComponentEnabled {
            component_id: 200,
            enabled: true,
        }]
    );

    // Click [Fire Pulse] on DUPLICATED Switch via UI: drives ONLY duplicated Light!
    state.selected_entity_id = Some(dup_switch_eid);
    let frame_dup = FrameViewPair::new(None, Arc::new(store.clone()));
    let (_, act_pulse_dup) = state.handle_click_with_frame(pulse_btn, &frame_dup, &pending, &epoch);
    assert_eq!(
        act_pulse_dup,
        Some(InspectorAction::SetComponentField {
            entity_id: dup_switch_eid,
            component_id: dup_switch_cid,
            field_id: edit_field_id::LOGIC_PULSE,
            value: PropValue::U32(1),
        })
    );
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(&mut lamport),
            component_id: dup_switch_cid,
            prop_key: edit_field_id::LOGIC_PULSE,
            value: PropValue::U32(1),
        })
        .is_success());
    assert_eq!(
        kernel.step(&store, 1.0 / 60.0),
        &[LogicEffect::SetComponentEnabled {
            component_id: dup_light_cid,
            enabled: true,
        }]
    );
}

#[test]
fn spatial_lens_name_input_accepts_cjk_utf8_and_emits_set_node_field_s22() {
    let mut state = SpatialLensState::default();
    state.visible = true;
    state.selected_entity_id = Some(42);
    state.name_editing = true;
    state.on_name_text_input("照明_メイン");
    let action = state.finish_name_edit();
    assert_eq!(
        action,
        Some(InspectorAction::SetNodeField {
            entity_id: 42,
            field_id: NODE_PROP_NAME,
            value: PropValue::Bytes("照明_メイン".as_bytes().to_vec()),
        })
    );
}

#[test]
fn s24_spatial_lens_cjk_name_emits_tier2_glyphs() {
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore};

    let mut store = SceneStore::new();
    assert!(store.seed_node(42, None));
    let _ = store.apply_sparse(CrdtOp::SetProperty {
        ts: OpTimestamp::new(1, 1),
        node: 42,
        prop_key: NODE_PROP_NAME,
        value: PropValue::Bytes("照明_メイン".as_bytes().to_vec()),
    });
    let frame = FrameViewPair::new(None, Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState::default();
    state.visible = true;
    state.selected_entity_id = Some(42);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    let mut atlas = alchemy_ui_text::Tier2Atlas::new();
    atlas.begin_frame();
    let _ = pack_personal_lens_with_frame_tier2(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
        Some((&mut atlas, crate::spatial_lens::Tier2GpuSlot::Boards)),
    );
    assert!(
        prims.iter().any(|p| {
            ((p.panel_and_kind >> 24) as u8 & alchemy_ui_text::FLAG_TIER2_RASTER) != 0
        }),
        "CJK entity name must emit Tier-2 raster glyph prims when atlas is wired"
    );
}

#[test]
fn s28_hierarchy_filter_matches_ascii_cjk_and_entity_id() {
    let mut store = SceneStore::new();
    for (id, name) in [
        (10, "Main_Light"),
        (20, "照明_メイン"),
        (30, "Door_Entrance"),
    ] {
        assert!(store.seed_node(id, None));
        let _ = store.apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(1, u64::from(id)),
            node: id,
            prop_key: NODE_PROP_NAME,
            value: PropValue::Bytes(name.as_bytes().to_vec()),
        });
    }
    let frame = FrameViewPair::new(None, Arc::new(store));
    let mut state = SpatialLensState::default();

    // Unfiltered: all 3 rows visible.
    assert_eq!(state.ensure_hierarchy_cache(&frame).len(), 3);

    // Case-insensitive ASCII substring.
    state.set_hierarchy_filter("  main_l ");
    let rows = state.ensure_hierarchy_cache(&frame);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entity_id, 10);

    // CJK substring.
    state.set_hierarchy_filter("メイン");
    let rows = state.ensure_hierarchy_cache(&frame);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entity_id, 20);

    // Decimal entity ID match.
    state.set_hierarchy_filter("30");
    let rows = state.ensure_hierarchy_cache(&frame);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entity_id, 30);

    // Clear restores all rows.
    state.clear_hierarchy_filter();
    assert_eq!(state.ensure_hierarchy_cache(&frame).len(), 3);
}

#[test]
fn p2_2_hierarchy_filter_field_accepts_keyboard_and_filters_rows() {
    let mut store = SceneStore::new();
    for (id, name) in [(10, "Main_Light"), (30, "Door_Entrance")] {
        assert!(store.seed_node(id, None));
        let _ = store.apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(1, u64::from(id)),
            node: id,
            prop_key: NODE_PROP_NAME,
            value: PropValue::Bytes(name.as_bytes().to_vec()),
        });
    }
    let frame = FrameViewPair::new(None, Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::default();
    let mut state = SpatialLensState::default();
    state.visible = true;

    let (consumed, act) =
        state.handle_click_with_frame(INSPECT_ACTION_HIERARCHY_FILTER, &frame, &pending, &epoch);
    assert!(consumed);
    assert!(act.is_none());
    assert!(state.is_editing_hierarchy_filter());
    assert!(state.hierarchy_root_open);

    state.on_hierarchy_filter_text_input("door");
    assert_eq!(state.hierarchy_filter(), "door");
    let rows = state.ensure_hierarchy_cache(&frame);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entity_id, 30);

    state.finish_hierarchy_filter_edit();
    assert!(!state.is_editing_hierarchy_filter());
    assert_eq!(state.hierarchy_filter(), "door");

    state.begin_hierarchy_filter_edit();
    state.cancel_hierarchy_filter_edit();
    assert!(!state.is_editing_hierarchy_filter());
    assert_eq!(state.hierarchy_filter(), "");
    assert_eq!(state.ensure_hierarchy_cache(&frame).len(), 2);
}

#[test]
fn s716_attach_browser_emits_attach_for_each_mvp_kind_and_skips_empty_categories() {
    use alchemy_shared_sim::category_path_children;

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let frame = frame_with_entity(42);
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(42),
        attach_menu_open: true,
        ..Default::default()
    };

    // UI listing path (same cache + 4-bit cap helper as paint / click · DoD: empty categories hidden).
    let listed: Vec<&'static str> = {
        let (entries, _) = state.ensure_attach_browser_cache();
        attach_browser_subcategories_capped(entries).to_vec()
    };
    for &seg in &listed {
        assert!(
            ALL_COMPONENT_SPECS
                .iter()
                .any(|spec| spec.category_path.first() == Some(&seg)),
            "listed root category {seg:?} must have at least one spec"
        );
    }
    assert!(
        !listed.is_empty(),
        "browser must list at least one root category"
    );
    for &cat in ComponentCategory::ALL {
        let nonempty = ALL_COMPONENT_SPECS
            .iter()
            .any(|spec| spec.category_path.first() == Some(&cat.title()));
        assert_eq!(
            listed.contains(&cat.title()),
            nonempty,
            "empty categories must not appear in browser listing ({cat:?})"
        );
    }

    // Category drill-down → Back returns to root list.
    let (consumed, act) =
        state.handle_click_with_frame(attach_category_binding(0), &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert_eq!(state.attach_browser_path, vec![listed[0]]);
    assert!(state.attach_menu_open);
    let (consumed, act) =
        state.handle_click_with_frame(INSPECT_ACTION_ATTACH_BROWSER_BACK, &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert!(state.attach_browser_path.is_empty());
    assert!(state.attach_menu_open);

    // Every registered MVP kind is reachable via category_path drill-down and fires AttachComponent.
    for spec in ALL_COMPONENT_SPECS {
        state.attach_menu_open = true;
        state.attach_browser_path.clear();
        for &seg in spec.category_path {
            let children = category_path_children(&state.attach_browser_path);
            let idx = children
                .subcategories
                .iter()
                .position(|&s| s == seg)
                .unwrap_or_else(|| {
                    panic!(
                        "segment {seg:?} missing under {:?}",
                        state.attach_browser_path
                    )
                });
            let (c, a) = state.handle_click_with_frame(
                attach_category_binding(idx as u16),
                &frame,
                &pending,
                &epoch,
            );
            assert!(c && a.is_none());
        }
        assert_eq!(state.attach_browser_path.as_slice(), spec.category_path);
        {
            let (entries, _) = state.ensure_attach_browser_cache();
            assert!(
                entries.components.iter().any(|s| s.kind == spec.kind),
                "reached category_path {:?} must list kind {:?}",
                spec.category_path,
                spec.kind
            );
        }
        let (consumed, act) = state.handle_click_with_frame(
            attach_kind_binding(spec.kind.as_u16()),
            &frame,
            &pending,
            &epoch,
        );
        assert!(consumed, "kind {:?}", spec.kind);
        match act {
            Some(InspectorAction::AttachComponent {
                entity_id: 42,
                component_id,
                kind,
            }) => {
                assert_ne!(component_id, 0);
                assert_eq!(kind, spec.kind);
            }
            other => panic!("expected AttachComponent({:?}), got {other:?}", spec.kind),
        }
        assert!(!state.attach_menu_open);
        assert!(state.attach_browser_path.is_empty());
    }
}

/// s-718: Context → New Entity 後の選択 Empty に対し、Attach browser が設計 6 Kind を発火する。
///
/// Create 本体（ルート Empty）は `context_radial` の `CreateEntity` と SceneStore `SpawnNode`
/// テストが固定。ここではホスト採番後の選択 Entity への Attach UI のみを固定する。
#[test]
fn s718_authoring_ui_attach_six_kinds_on_selected_empty() {
    use alchemy_shared_sim::ComponentKind;

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    // 718 = Context New Entity 後にホストが採番したルート Empty（選択対象）。
    let created = 718u32;
    let frame = frame_with_entity(created);
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(created),
        hierarchy_root_open: true,
        ..Default::default()
    };

    // Feel 手順どおりの 6 Kind（表示名は PBS Metallic = Material）。
    let authoring_kinds = [
        ComponentKind::ObjectRoot,
        ComponentKind::Grabbable,
        ComponentKind::BoxMesh,
        ComponentKind::Material,
        ComponentKind::MeshRenderer,
        ComponentKind::BoxCollider,
    ];
    for kind in authoring_kinds {
        let spec = ALL_COMPONENT_SPECS
            .iter()
            .find(|s| s.kind == kind)
            .unwrap_or_else(|| panic!("missing registry spec for {kind:?}"));
        state.attach_menu_open = true;
        state.attach_browser_path = spec.category_path.to_vec();
        state.selected_entity_id = Some(created);
        let (consumed, act) = state.handle_click_with_frame(
            attach_kind_binding(spec.kind.as_u16()),
            &frame,
            &pending,
            &epoch,
        );
        assert!(consumed, "kind {kind:?}");
        match act {
            Some(InspectorAction::AttachComponent {
                entity_id,
                component_id,
                kind: got,
            }) => {
                assert_eq!(entity_id, created);
                assert_ne!(component_id, 0);
                assert_eq!(got, kind);
            }
            other => panic!("expected AttachComponent({kind:?}), got {other:?}"),
        }
        assert!(!state.attach_menu_open);
    }
}

#[test]
fn s717_inspector_child_and_parent_create_actions() {
    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    // entity 42 under parent 7
    let mut store = SceneStore::new();
    assert!(store.seed_node(7, None));
    assert!(store.seed_node(42, Some(7)));
    let frame = FrameViewPair::new(None, Arc::new(store));
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(42),
        hierarchy_root_open: true,
        ..Default::default()
    };

    let (consumed, act) =
        state.handle_click_with_frame(INSPECT_ACTION_CREATE_CHILD_ENTITY, &frame, &pending, &epoch);
    assert!(consumed);
    assert_eq!(
        act,
        Some(InspectorAction::CreateNode {
            parent_entity_id: 42,
            name: "Empty".to_string(),
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: false,
            reparent_child_after_create: None,
        })
    );

    let (consumed, act) = state.handle_click_with_frame(
        INSPECT_ACTION_CREATE_PARENT_ENTITY,
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed);
    assert_eq!(
        act,
        Some(InspectorAction::CreateNode {
            parent_entity_id: 7,
            name: "Empty".to_string(),
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: false,
            reparent_child_after_create: Some(42),
        })
    );
    // Click 直後は選択が元ノードのまま（Reparent 成功後に bus が新親へ切替）。
    assert_eq!(state.selected_entity_id, Some(42));
}

#[test]
fn s717_parent_create_requires_selection() {
    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let frame = frame_with_entity(42);
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: None,
        ..Default::default()
    };
    let (consumed, act) = state.handle_click_with_frame(
        INSPECT_ACTION_CREATE_PARENT_ENTITY,
        &frame,
        &pending,
        &epoch,
    );
    assert!(!consumed);
    assert!(act.is_none());
    let (consumed, act) =
        state.handle_click_with_frame(INSPECT_ACTION_CREATE_CHILD_ENTITY, &frame, &pending, &epoch);
    assert!(!consumed);
    assert!(act.is_none());
}

#[test]
fn s770_component_ref_picker_filters_by_role_and_blocks_wrong_role_assignment() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    let mut lamport = 1u64;
    let mut next_ts = || {
        let t = OpTimestamp::new(lamport, 1);
        lamport += 1;
        t
    };

    // Entity 10: render slot with MeshRenderer.
    // Entity 20: mixed asset slot with BoxMesh(ci=0, id=101), Material(ci=1, id=102),
    //            BoxCollider(ci=2, id=103), Light(ci=3, id=104).
    // Entity 30: material-only slot with Material(id=201) (for 3D laser wrong-role test).
    // Entity 40: logic slot with Logic(id=301) (for unconstrained `accepts: None` check).
    for eid in [10u32, 20, 30, 40] {
        assert!(store.seed_node(eid, None));
    }
    for (eid, cid, kind) in [
        (10u32, 100u64, ComponentKind::MeshRenderer),
        (20, 101, ComponentKind::BoxMesh),
        (20, 102, ComponentKind::Material),
        (20, 103, ComponentKind::BoxCollider),
        (20, 104, ComponentKind::Light),
        (30, 201, ComponentKind::Material),
        (40, 301, ComponentKind::Logic),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: cid,
                owner: eid,
                kind,
            })
            .is_success());
    }

    let frame = FrameViewPair::new(None, Arc::new(store));
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(10),
        hierarchy_root_open: true,
        ..Default::default()
    };

    let mr_spec = ComponentSpec::lookup(ComponentKind::MeshRenderer);
    let mesh_fi = mr_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::MESH_RENDERER_MESH)
        .expect("MeshRenderer.Mesh field") as u16;
    let mat_fi = mr_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::MESH_RENDERER_MATERIAL)
        .expect("MeshRenderer.Material field") as u16;

    // 1) Start bind on MeshRenderer.Mesh (`accepts: Some(ComponentRole::Mesh)`).
    let (consumed, act) = state.handle_click_with_frame(
        comp_field_binding(0, mesh_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed && act.is_none());
    assert!(state.is_ref_bind_pending());

    // 3D laser click on Material-only Entity 30 must NOT bind wrong role and keeps bind pending.
    assert_eq!(state.try_complete_world_ref_bind(30, &frame), None);
    assert!(
        state.is_ref_bind_pending(),
        "wrong-role world pick must keep bind pending"
    );

    // Switch Inspector to mixed Entity 20 via select_entity (keeps ComponentRef bind pending).
    // Collapse all 4 component cards so every header sits inside the visible clip rect (no false
    // negative from vertical scroll clipping when asserting [Pick] absence on slots 1..=3).
    state.select_entity(20, &epoch);
    state.collapsed_components.extend([101u64, 102, 103, 104]);
    assert!(state.is_ref_bind_pending());

    // Pack Inspector UI: only ci=0 (BoxMesh) should expose [Pick]; ci=1..=3 must NOT.
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert!(
        prims
            .iter()
            .any(|p| p.binding_id == comp_pick_ref_binding(0)),
        "BoxMesh (ComponentRole::Mesh) must expose [Pick] for MeshRenderer.Mesh"
    );
    for disallowed_ci in [1usize, 2, 3] {
        assert!(
            !prims
                .iter()
                .any(|p| p.binding_id == comp_pick_ref_binding(disallowed_ci)),
            "disallowed component slot {disallowed_ci} must not expose [Pick] for MeshRenderer.Mesh"
        );
        // Even a direct click on a disallowed pick binding must fail closed and keep bind pending.
        let (c, a) = state.handle_click_with_frame(
            comp_pick_ref_binding(disallowed_ci),
            &frame,
            &pending,
            &epoch,
        );
        assert!(
            !c && a.is_none(),
            "direct click on wrong-role slot {disallowed_ci} must be rejected"
        );
        assert!(state.is_ref_bind_pending());
    }

    // Valid pick on ci=0 (BoxMesh id=101) completes the bind.
    let (consumed, act) =
        state.handle_click_with_frame(comp_pick_ref_binding(0), &frame, &pending, &epoch);
    assert!(consumed);
    assert_eq!(
        act,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(101),
        })
    );
    assert!(!state.is_ref_bind_pending());

    // 2) Start bind on MeshRenderer.Material (`accepts: Some(ComponentRole::Material)`).
    state.select_entity(10, &epoch);
    let (consumed, _) = state.handle_click_with_frame(
        comp_field_binding(0, mat_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed && state.is_ref_bind_pending());
    // 3D laser click on mixed Entity 20 picks Material(102), NOT BoxMesh(101).
    let act_mat = state.try_complete_world_ref_bind(20, &frame);
    assert_eq!(
        act_mat,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(102),
        })
    );
    assert!(!state.is_ref_bind_pending());

    // 3) Logic Dst Comp (`accepts: None`) continues to expose [Pick] on all component roles.
    let logic_spec = ComponentSpec::lookup(ComponentKind::Logic);
    let dst_fi = logic_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::LOGIC_TARGET_COMPONENT)
        .expect("Logic.Dst Comp field") as u16;
    state.select_entity(40, &epoch);
    let (consumed, _) = state.handle_click_with_frame(
        comp_field_binding(0, dst_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed && state.is_ref_bind_pending());
    state.select_entity(20, &epoch);
    state.collapsed_components.extend([101u64, 102, 103, 104]);
    headers.clear();
    prims.clear();
    pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    for ci in 0..4 {
        assert!(
            prims
                .iter()
                .any(|p| p.binding_id == comp_pick_ref_binding(ci)),
            "unconstrained Logic ComponentRef must expose [Pick] on component slot {ci}"
        );
    }
}

/// s-770 (review hardening): ComponentRef picker rejects disabled components (3D pick, `[Pick]`
/// hidden, direct click), trashed owners on `COMP_HEADER_PICK_REF`, and mismatched
/// `RefBindPending { field_id, target }`.
#[test]
fn s770_component_ref_picker_rejects_disabled_trashed_and_mismatched_target() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentRole, ComponentSpec, CrdtOp, OpTimestamp};

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    let mut lamport = 1u64;
    let mut next_ts = || {
        let t = OpTimestamp::new(lamport, 1);
        lamport += 1;
        t
    };

    for eid in [10u32, 20, 30] {
        assert!(store.seed_node(eid, None));
    }
    // Entity 10: MeshRenderer(100) + Logic(101)
    for (eid, cid, kind) in [
        (10u32, 100u64, ComponentKind::MeshRenderer),
        (10, 101, ComponentKind::Logic),
        (20, 200, ComponentKind::BoxMesh),
        (20, 201, ComponentKind::Light),
        (30, 300, ComponentKind::BoxMesh),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: cid,
                owner: eid,
                kind,
            })
            .is_success());
    }
    // Disable both components on Entity 20.
    for cid in [200u64, 201] {
        assert!(store
            .apply_sparse(CrdtOp::SetComponentEnabled {
                ts: next_ts(),
                component_id: cid,
                enabled: false,
            })
            .is_success());
    }
    // Trash Entity 30 (its BoxMesh(300) remains enabled on a trashed owner).
    store
        .move_to_trash_sparse(30, next_ts())
        .expect("trash entity 30");

    let frame = FrameViewPair::new(None, Arc::new(store));
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(10),
        hierarchy_root_open: true,
        ..Default::default()
    };

    let mr_spec = ComponentSpec::lookup(ComponentKind::MeshRenderer);
    let mesh_fi = mr_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::MESH_RENDERER_MESH)
        .expect("MeshRenderer.Mesh") as u16;
    let logic_spec = ComponentSpec::lookup(ComponentKind::Logic);
    let dst_fi = logic_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::LOGIC_TARGET_COMPONENT)
        .expect("Logic.Dst") as u16;

    // 1) Constrained Mesh bind: disabled BoxMesh(200) must be rejected on 3D pick, hidden in UI,
    // and rejected on direct COMP_HEADER_PICK_REF click.
    let (consumed, _) = state.handle_click_with_frame(
        comp_field_binding(0, mesh_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed && state.is_ref_bind_pending());
    assert_eq!(state.try_complete_world_ref_bind(20, &frame), None);
    assert!(state.is_ref_bind_pending());

    state.select_entity(20, &epoch);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert!(
        !prims
            .iter()
            .any(|p| p.binding_id == comp_pick_ref_binding(0)),
        "disabled BoxMesh must not expose [Pick]"
    );
    let (c, a) = state.handle_click_with_frame(comp_pick_ref_binding(0), &frame, &pending, &epoch);
    assert!(!c && a.is_none());
    assert!(state.is_ref_bind_pending());

    // 2) Trashed entity 30: direct COMP_HEADER_PICK_REF click must fail closed.
    state.selected_entity_id = Some(30);
    let (c, a) = state.handle_click_with_frame(comp_pick_ref_binding(0), &frame, &pending, &epoch);
    assert!(
        !c && a.is_none(),
        "trashed owner must reject COMP_HEADER_PICK_REF"
    );
    assert!(state.is_ref_bind_pending());

    // 3) Unconstrained Logic ComponentRef intentionally allows binding an initially-OFF Light(201)
    //    so S15 gimmicks can toggle it on via pulse.
    state.ref_bind_pending = None;
    state.select_entity(10, &epoch);
    let (consumed, _) = state.handle_click_with_frame(
        comp_field_binding(1, dst_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed && state.is_ref_bind_pending());
    assert_eq!(
        state.try_complete_world_ref_bind(20, &frame),
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::LOGIC_TARGET_COMPONENT,
            value: alchemy_shared_sim::PropValue::ComponentRef(201),
        })
    );

    // 4) Mismatched RefBindPending (field_id=MESH_RENDERER_MESH vs target=accepts:None) fails closed.
    let mismatched = RefBindPending {
        owner_entity_id: 10,
        component_id: 100,
        field_id: edit_field_id::MESH_RENDERER_MESH,
        target: RefBindTarget::Component { accepts: None },
    };
    assert_eq!(mismatched.validated_component_accepts(), None);
    assert!(!mismatched.accepts_component_candidate(ComponentKind::BoxMesh, true, true));
    assert!(!mismatched.accepts_component_candidate(ComponentKind::Material, true, true));

    // Also mismatched against wrong role.
    let wrong_role = RefBindPending {
        owner_entity_id: 10,
        component_id: 100,
        field_id: edit_field_id::MESH_RENDERER_MESH,
        target: RefBindTarget::Component {
            accepts: Some(ComponentRole::Material),
        },
    };
    assert_eq!(wrong_role.validated_component_accepts(), None);
    assert!(!wrong_role.accepts_component_candidate(ComponentKind::Material, true, true));
    assert!(!wrong_role.accepts_component_candidate(ComponentKind::BoxMesh, true, true));
}

/// s-771: hierarchical `category_path` Attach browser navigation (root -> Assets ->
/// Procedural Meshes -> BoxMesh Attach -> 1-step Back), display-only breadcrumb, mixed-level
/// display order (subcategories before direct components), and fail-closed edge cases.
#[test]
fn s771_attach_browser_multi_level_navigation_mixed_order_and_breadcrumb() {
    use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
    use alchemy_shared_sim::{
        category_path_children, category_path_children_from, ComponentCategory, ComponentKind,
        ComponentRole, ComponentSpec,
    };

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let frame = frame_with_entity(42);
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(42),
        hierarchy_root_open: true,
        ..Default::default()
    };

    // Open Attach browser from footer button -> starts at root (`[]`).
    let (consumed, act) =
        state.handle_click_with_frame(INSPECT_ACTION_TOGGLE_ATTACH_MENU, &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert!(state.attach_menu_open);
    assert!(state.attach_browser_path.is_empty());

    // Pack view at root (`[]`): neither breadcrumb nor Back button may be emitted, while root
    // subcategories are present.
    let mut layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);
    assert!(
        !layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == INSPECT_ACTION_ATTACH_BROWSER_BACK),
        "root attach browser must not emit Back button"
    );
    assert!(
        layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == attach_category_binding(0)),
        "root attach browser must emit subcategory rows"
    );
    assert!(
        !layout.meta.iter().any(|m| m
            .label
            .as_ref()
            .is_some_and(|l| l.text.as_str().contains(" > "))),
        "root attach browser must not emit a breadcrumb trail"
    );

    // Drill down: [] -> ["Assets"] -> ["Assets", "Procedural Meshes"].
    let root = category_path_children(&[]);
    let assets_idx = root
        .subcategories
        .iter()
        .position(|&s| s == "Assets")
        .expect("Assets root category");
    let (c, a) = state.handle_click_with_frame(
        attach_category_binding(assets_idx as u16),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c && a.is_none());
    assert_eq!(state.attach_browser_path, vec!["Assets"]);

    let assets = category_path_children(&["Assets"]);
    let proc_idx = assets
        .subcategories
        .iter()
        .position(|&s| s == "Procedural Meshes")
        .expect("Procedural Meshes subcategory");
    let (c, a) = state.handle_click_with_frame(
        attach_category_binding(proc_idx as u16),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c && a.is_none());
    assert_eq!(
        state.attach_browser_path,
        vec!["Assets", "Procedural Meshes"]
    );

    // Pack view at ["Assets", "Procedural Meshes"]: verify display-only breadcrumb, Back button,
    // and BoxMesh attach binding are emitted.
    let _ = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);
    let crumb_idx = layout
        .meta
        .iter()
        .position(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "Assets > Procedural Meshes")
        })
        .expect("breadcrumb label must be emitted at sublevel");
    assert_eq!(
        layout.paint.prims[crumb_idx].key.0, 0,
        "breadcrumb must be display-only (binding = 0)"
    );
    assert!(
        layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == INSPECT_ACTION_ATTACH_BROWSER_BACK),
        "sublevel must emit Back button"
    );
    assert!(
        layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == attach_kind_binding(ComponentKind::BoxMesh.as_u16())),
        "Procedural Meshes must emit BoxMesh attach row"
    );

    // Unknown ComponentKind discriminant while browser is open fails closed (consumed, keeps path & popup).
    for bad_disc in [0u16, 999u16] {
        let (c, a) =
            state.handle_click_with_frame(attach_kind_binding(bad_disc), &frame, &pending, &epoch);
        assert!(
            c && a.is_none(),
            "unknown discriminant {bad_disc} must consume fail-closed without action"
        );
        assert!(state.attach_menu_open);
        assert_eq!(
            state.attach_browser_path,
            vec!["Assets", "Procedural Meshes"]
        );
    }

    // Cache reuse check: consecutive calls at the same path return the exact same Arc<str> (0 alloc).
    let crumb_ptr_1 = Arc::clone(state.ensure_attach_browser_cache().1);
    let crumb_ptr_2 = Arc::clone(state.ensure_attach_browser_cache().1);
    assert!(
        Arc::ptr_eq(&crumb_ptr_1, &crumb_ptr_2),
        "steady-state cache hit must reuse existing breadcrumb Arc without reallocation"
    );

    // Clicking popup background (where display-only breadcrumb sits) keeps popup open and path intact.
    let (c, a) =
        state.handle_click_with_frame(INSPECT_ACTION_ATTACH_MENU_BG, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert!(state.attach_menu_open);
    assert_eq!(
        state.attach_browser_path,
        vec!["Assets", "Procedural Meshes"]
    );

    // Single-step Back: ["Assets", "Procedural Meshes"] -> ["Assets"] -> [].
    let (c, a) =
        state.handle_click_with_frame(INSPECT_ACTION_ATTACH_BROWSER_BACK, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert_eq!(state.attach_browser_path, vec!["Assets"]);
    assert!(state.attach_menu_open);

    let (c, a) =
        state.handle_click_with_frame(INSPECT_ACTION_ATTACH_BROWSER_BACK, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert!(state.attach_browser_path.is_empty());
    assert!(state.attach_menu_open);

    // Back at root is a safe no-op keeping browser open.
    let (c, a) =
        state.handle_click_with_frame(INSPECT_ACTION_ATTACH_BROWSER_BACK, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert!(state.attach_browser_path.is_empty());

    // Out-of-range sub_slot index fails closed (path unchanged, browser stays open).
    let (c, a) =
        state.handle_click_with_frame(attach_category_binding(15), &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert!(state.attach_browser_path.is_empty());
    assert!(state.attach_menu_open);

    // Re-enter Assets -> Procedural Meshes -> Attach BoxMesh closes browser & resets path.
    let (c, _) = state.handle_click_with_frame(
        attach_category_binding(assets_idx as u16),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c);
    let (c, _) = state.handle_click_with_frame(
        attach_category_binding(proc_idx as u16),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c);
    let (c, act) = state.handle_click_with_frame(
        attach_kind_binding(ComponentKind::BoxMesh.as_u16()),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c);
    assert!(matches!(
        act,
        Some(InspectorAction::AttachComponent {
            entity_id: 42,
            kind: ComponentKind::BoxMesh,
            ..
        })
    ));
    assert!(!state.attach_menu_open);
    assert!(state.attach_browser_path.is_empty());

    // Closed browser rejects BG / Back / Category / Kind clicks fail-closed.
    for b in [
        INSPECT_ACTION_ATTACH_MENU_BG,
        INSPECT_ACTION_ATTACH_BROWSER_BACK,
        attach_category_binding(0),
        attach_kind_binding(ComponentKind::BoxMesh.as_u16()),
    ] {
        let (c, a) = state.handle_click_with_frame(b, &frame, &pending, &epoch);
        assert!(
            !c && a.is_none(),
            "closed browser must reject binding {b:#x}"
        );
    }

    // No selected entity: even if attach_menu_open were true, all browser bindings fail closed.
    state.selected_entity_id = None;
    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets"];
    for b in [
        INSPECT_ACTION_ATTACH_MENU_BG,
        INSPECT_ACTION_ATTACH_BROWSER_BACK,
        attach_category_binding(0),
        attach_kind_binding(ComponentKind::BoxMesh.as_u16()),
    ] {
        let (c, a) = state.handle_click_with_frame(b, &frame, &pending, &epoch);
        assert!(
            !c && a.is_none(),
            "unselected state must reject browser binding {b:#x}"
        );
    }
    state.selected_entity_id = Some(42);
    state.close_attach_browser();

    // Transient reset paths: select_entity, outside click (binding == 0), CLOSE_PANEL, and
    // prune_dead_multi_selected all close the browser and clear attach_browser_path.
    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets", "Procedural Meshes"];
    state.select_entity(42, &epoch);
    assert!(!state.attach_menu_open && state.attach_browser_path.is_empty());

    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets"];
    let _ = state.handle_click_with_frame(0, &frame, &pending, &epoch);
    assert!(!state.attach_menu_open && state.attach_browser_path.is_empty());

    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets"];
    let (c, _) =
        state.handle_click_with_frame(INSPECT_ACTION_CLOSE_PANEL, &frame, &pending, &epoch);
    assert!(c && !state.attach_menu_open && state.attach_browser_path.is_empty());
    state.visible = true;

    // prune_dead_multi_selected must close browser when primary dies (both promote & None cases).
    let mut prune_store = SceneStore::new();
    assert!(prune_store.seed_node(99, None));
    state.selected_entity_id = Some(42); // dead in prune_store
    state.multi_selected = vec![99];
    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets", "Procedural Meshes"];
    state.prune_dead_multi_selected(&prune_store);
    assert_eq!(state.selected_entity_id, Some(99));
    assert!(
        !state.attach_menu_open && state.attach_browser_path.is_empty(),
        "primary death/promotion must reset attach browser state"
    );

    // Also verify None case (no multi_selected fallback when primary dies).
    state.selected_entity_id = Some(42); // dead in prune_store
    state.multi_selected.clear();
    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets"];
    state.prune_dead_multi_selected(&prune_store);
    assert_eq!(state.selected_entity_id, None);
    assert!(
        !state.attach_menu_open && state.attach_browser_path.is_empty(),
        "primary death with empty multi_selected must reset attach browser state"
    );

    // toggle_multi_select promoting next primary also resets attach browser state.
    state.selected_entity_id = Some(42);
    state.multi_selected = vec![99];
    state.attach_menu_open = true;
    state.attach_browser_path = vec!["Assets", "Procedural Meshes"];
    state.toggle_multi_select(42, &epoch);
    assert_eq!(state.selected_entity_id, Some(99));
    assert!(
        !state.attach_menu_open && state.attach_browser_path.is_empty(),
        "toggle_multi_select promotion must reset attach browser state"
    );

    // Mixed-level rendering test: subcategories ("Colliders", "Joints") must appear strictly
    // above direct components ("AlphaDirect", "ZetaDirect"), under display-only breadcrumb + Back.
    static DIRECT_B: ComponentSpec = ComponentSpec {
        kind: ComponentKind::Grabbable,
        title: "ZetaDirect",
        category: ComponentCategory::Physics,
        category_path: &["Physics"],
        role: ComponentRole::Grab,
        arena_summary_bit: None,
        fields: &[],
    };
    static DIRECT_A: ComponentSpec = ComponentSpec {
        kind: ComponentKind::ObjectRoot,
        title: "AlphaDirect",
        category: ComponentCategory::Physics,
        category_path: &["Physics"],
        role: ComponentRole::Marker,
        arena_summary_bit: None,
        fields: &[],
    };
    static SUB_COLLIDER: ComponentSpec = ComponentSpec {
        kind: ComponentKind::BoxCollider,
        title: "BoxCollider",
        category: ComponentCategory::Physics,
        category_path: &["Physics", "Colliders"],
        role: ComponentRole::Collider,
        arena_summary_bit: None,
        fields: &[],
    };
    static SUB_JOINTS: ComponentSpec = ComponentSpec {
        kind: ComponentKind::Logic,
        title: "HingeJoint",
        category: ComponentCategory::Physics,
        category_path: &["Physics", "Joints"],
        role: ComponentRole::Logic,
        arena_summary_bit: None,
        fields: &[],
    };

    let mixed_entries = category_path_children_from(
        &[&DIRECT_B, &SUB_JOINTS, &SUB_COLLIDER, &DIRECT_A],
        &["Physics"],
    );
    let mut mixed_layout = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut mixed_layout);
        let crumb = attach_browser_breadcrumb_text(&["Physics"]);
        push_attach_browser_popup(
            &mut view,
            &mixed_entries,
            Some(&crumb),
            0,
            0,
            276.0,
            476.0,
            40.0,
            480.0,
        );
    }

    let y_of_label = |text: &str| -> (f32, u32) {
        let idx = mixed_layout
            .meta
            .iter()
            .position(|m| m.label.as_ref().is_some_and(|l| l.text.as_str() == text))
            .unwrap_or_else(|| panic!("missing label {text:?}"));
        (
            mixed_layout.paint.prims[idx].rect[1],
            mixed_layout.paint.prims[idx].key.0,
        )
    };
    let y_of_binding = |binding: u32| -> f32 {
        mixed_layout
            .paint
            .prims
            .iter()
            .find(|p| p.key.0 == binding)
            .unwrap_or_else(|| panic!("missing binding {binding:#x}"))
            .rect[1]
    };

    let (y_crumb, crumb_binding) = y_of_label("Physics");
    assert_eq!(crumb_binding, 0, "mixed breadcrumb must be display-only");
    let y_back = y_of_binding(INSPECT_ACTION_ATTACH_BROWSER_BACK);
    let y_sub0 = y_of_binding(attach_category_binding(0)); // Colliders
    let y_sub1 = y_of_binding(attach_category_binding(1)); // Joints
    let y_comp0 = y_of_binding(attach_kind_binding(ComponentKind::ObjectRoot.as_u16())); // AlphaDirect
    let y_comp1 = y_of_binding(attach_kind_binding(ComponentKind::Grabbable.as_u16())); // ZetaDirect
    assert!(
        y_crumb < y_back && y_back < y_sub0 && y_sub0 < y_sub1 && y_sub1 < y_comp0 && y_comp0 < y_comp1,
        "mixed level must render in strict top-to-bottom order: breadcrumb ({y_crumb}) < back ({y_back}) < sub0 ({y_sub0}) < sub1 ({y_sub1}) < comp0 ({y_comp0}) < comp1 ({y_comp1})"
    );
    let (y_colliders_lbl, _) = y_of_label("Colliders");
    let (y_joints_lbl, _) = y_of_label("Joints");
    let (y_alpha_lbl, _) = y_of_label("AlphaDirect");
    let (y_zeta_lbl, _) = y_of_label("ZetaDirect");
    assert!(
        y_colliders_lbl < y_joints_lbl && y_joints_lbl < y_alpha_lbl && y_alpha_lbl < y_zeta_lbl,
        "subcategories must precede direct components in alphabetical order"
    );

    // Panel geometry bounds check (Desktop / VR shared layout): popup stays inside right pane
    // and never yields non-positive rect widths even when right_w is narrow.
    let bg_rect = mixed_layout
        .paint
        .prims
        .iter()
        .find(|p| p.key.0 == INSPECT_ACTION_ATTACH_MENU_BG)
        .expect("attach menu bg rect")
        .rect;
    assert!(bg_rect[0] >= 276.0);
    assert!(bg_rect[0] + bg_rect[2] <= 276.0 + 476.0);
    assert!(bg_rect[1] >= 40.0);
    assert!(bg_rect[2] > 0.0 && bg_rect[3] > 0.0);

    let mut narrow_layout = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut narrow_layout);
        let crumb = attach_browser_breadcrumb_text(&["Physics"]);
        push_attach_browser_popup(
            &mut view,
            &mixed_entries,
            Some(&crumb),
            0,
            0,
            10.0,
            12.0,
            40.0,
            480.0,
        );
    }
    for prim in &narrow_layout.paint.prims {
        assert!(
            prim.rect[2] > 0.0 && prim.rect[3] > 0.0,
            "narrow panel must keep positive primitive dimensions: {:?}",
            prim.rect
        );
    }
}

/// s-772 benchmark proof: without modifying any `spatial_lens` UI production code,
/// `SphereMesh` and `SphereCollider` automatically appear in the hierarchical Attach browser,
/// participate in `MeshRenderer.Mesh` role-filtered ComponentRef picking alongside `BoxMesh`,
/// and expose editable `Radius` / `Segments` rows in the Inspector.
#[test]
fn s772_sphere_components_work_in_attach_browser_role_picker_and_inspector_without_ui_changes() {
    use crate::system_ui::paint::AdaptedLayout;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        category_path_children, ComponentKind, ComponentSpec, CrdtOp, OpTimestamp,
    };

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    let mut lamport = 1u64;
    let mut next_ts = || {
        let t = OpTimestamp::new(lamport, 1);
        lamport += 1;
        t
    };

    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, Some(10)));
    for (eid, cid, kind) in [
        (10u32, 100u64, ComponentKind::MeshRenderer),
        (20, 201, ComponentKind::BoxMesh),
        (20, 202, ComponentKind::SphereMesh),
        (20, 203, ComponentKind::SphereCollider),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: cid,
                owner: eid,
                kind,
            })
            .is_success());
    }
    let frame = FrameViewPair::new(None, Arc::new(store));

    // 1) Attach browser automatically surfaces SphereMesh under Assets > Procedural Meshes
    //    and SphereCollider under Physics > Colliders.
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(20),
        hierarchy_root_open: true,
        attach_menu_open: true,
        attach_browser_path: vec!["Assets", "Procedural Meshes"],
        ..Default::default()
    };
    let proc_children = category_path_children(&state.attach_browser_path);
    assert!(proc_children
        .components
        .iter()
        .any(|s| s.kind == ComponentKind::SphereMesh));
    let mut layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);
    assert!(
        layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == attach_kind_binding(ComponentKind::SphereMesh.as_u16())),
        "Assets > Procedural Meshes must render SphereMesh attach button"
    );

    state.attach_browser_path = vec!["Physics", "Colliders"];
    let mut col_layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut col_layout, &mut state, &frame, &pending, &epoch);
    assert!(
        col_layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == attach_kind_binding(ComponentKind::SphereCollider.as_u16())),
        "Physics > Colliders must render SphereCollider attach button"
    );

    // 2) Inspector extracts SphereMesh (Radius + Segments) and SphereCollider (Radius) fields
    //    on entity 20 with no UI changes.
    state.attach_menu_open = false;
    state.attach_browser_path.clear();
    // Collapse BoxMesh (201) so its newly rendered F32x3 fields do not push SphereCollider past the visible clip.
    state.collapsed_components.insert(201);
    let mut insp_layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut insp_layout, &mut state, &frame, &pending, &epoch);
    let labels: Vec<&str> = insp_layout
        .meta
        .iter()
        .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
        .collect();
    assert!(
        labels.iter().any(|t| t.contains("SphereMesh")),
        "Inspector must display SphereMesh header; got {labels:?}"
    );
    assert!(
        labels.iter().any(|t| t.contains("SphereCollider")),
        "Inspector must display SphereCollider header; got {labels:?}"
    );
    assert!(
        labels.iter().any(|t| t.contains("Radius")),
        "Inspector must display Radius field"
    );
    assert!(
        labels.iter().any(|t| t.contains("Segments")),
        "Inspector must display Segments enum field"
    );

    // 3) MeshRenderer.Mesh role-filtered ComponentRef picker accepts both BoxMesh (ci=0) and
    //    SphereMesh (ci=1, cid=202), and rejects SphereCollider (ci=2, cid=203).
    state.selected_entity_id = Some(10);
    let mr_spec = ComponentSpec::lookup(ComponentKind::MeshRenderer);
    let mesh_fi = mr_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::MESH_RENDERER_MESH)
        .expect("MeshRenderer.Mesh") as u16;
    let (consumed, act) = state.handle_click_with_frame(
        comp_field_binding(0, mesh_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed && act.is_none());
    assert!(state.is_ref_bind_pending());

    // Switch Inspector to entity 20 (sorted by ComponentId: 0=BoxMesh, 1=SphereMesh, 2=SphereCollider).
    state.select_entity(20, &epoch);
    state.collapsed_components.extend([201u64, 202, 203]);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert!(
        prims
            .iter()
            .any(|p| p.binding_id == comp_pick_ref_binding(0)),
        "BoxMesh (ComponentRole::Mesh) must expose [Pick]"
    );
    assert!(
        prims
            .iter()
            .any(|p| p.binding_id == comp_pick_ref_binding(1)),
        "SphereMesh (ComponentRole::Mesh) must expose [Pick]"
    );
    assert!(
        !prims
            .iter()
            .any(|p| p.binding_id == comp_pick_ref_binding(2)),
        "SphereCollider (ComponentRole::Collider) must NOT expose [Pick] for MeshRenderer.Mesh"
    );

    // Direct click on SphereCollider (ci=2) fails closed and keeps bind pending.
    let (c_bad, a_bad) =
        state.handle_click_with_frame(comp_pick_ref_binding(2), &frame, &pending, &epoch);
    assert!(
        !c_bad && a_bad.is_none(),
        "direct click on SphereCollider must be rejected for MeshRenderer.Mesh"
    );
    assert!(state.is_ref_bind_pending());

    // Clicking [Pick] on SphereMesh (ci=1) completes bind with cid=202.
    let (consumed_pick, action) =
        state.handle_click_with_frame(comp_pick_ref_binding(1), &frame, &pending, &epoch);
    assert!(consumed_pick);
    assert!(
        matches!(
            action,
            Some(InspectorAction::SetComponentField {
                entity_id: 10,
                component_id: 100,
                field_id: edit_field_id::MESH_RENDERER_MESH,
                value: alchemy_shared_sim::PropValue::ComponentRef(202),
                ..
            })
        ),
        "MeshRenderer.Mesh picker must bind SphereMesh (cid=202), got {action:?}"
    );
}

#[test]
fn ui_text_utf8_field_inline_edit_supports_utf8_cap_commit_and_cancel() {
    use alchemy_protocol::{edit_field_id, MAX_UI_TEXT_BYTES};
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 10,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        owner: 10,
        component_id: 100,
        kind: ComponentKind::Text,
    });

    let frame = FrameViewPair {
        scene: Arc::new(store),
        display: None,
    };
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState::default();
    state.visible = true;
    state.select_entity(10, &epoch);

    let text_spec = ComponentSpec::lookup(ComponentKind::Text);
    let content_fi = text_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::UI_TEXT_CONTENT)
        .expect("Text.UI_TEXT_CONTENT") as u16;
    let content_binding = comp_field_binding(0, content_fi, COMP_FIELD_SUB_PRIMARY);

    // Pack exposes clickable binding for Utf8Text field.
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert!(
        prims.iter().any(|p| p.binding_id == content_binding),
        "Text.UI_TEXT_CONTENT row must expose clickable binding"
    );

    // Clicking the Utf8Text field starts inline edit with default "Label".
    let (consumed, act) = state.handle_click_with_frame(content_binding, &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert!(state.is_editing_name());
    assert!(state.is_editing_text());

    // Clear "Label" via backspace and type Japanese UTF-8 + control char (control rejected).
    for _ in 0..5 {
        state.on_name_backspace();
    }
    state.on_name_text_input("こんにちは\n!ABC");
    let committed = state.finish_name_edit();
    assert_eq!(
        committed,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: edit_field_id::UI_TEXT_CONTENT,
            value: PropValue::Bytes("こんにちは!ABC".as_bytes().to_vec()),
        })
    );
    assert!(!state.is_editing_name());

    // Verify MAX_UI_TEXT_BYTES cap preserves valid UTF-8 boundaries and Esc cancels cleanly.
    let (consumed2, _) = state.handle_click_with_frame(content_binding, &frame, &pending, &epoch);
    assert!(consumed2);
    for _ in 0..5 {
        state.on_name_backspace();
    }
    let long_jp = "あ".repeat(120); // 360 bytes > MAX_UI_TEXT_BYTES (256)
    state.on_name_text_input(&long_jp);
    match &state.draft {
        Some(InspectorDraft::Text { text, .. }) => {
            assert!(text.len() <= MAX_UI_TEXT_BYTES);
            assert_eq!(text.len(), (MAX_UI_TEXT_BYTES / 3) * 3);
        }
        other => panic!("expected Text draft, got {other:?}"),
    }
    state.cancel_name_edit();
    assert!(!state.is_editing_name());
    assert!(state.draft.is_none());
}

#[test]
fn utf8_text_and_node_name_one_click_focus_transitions_and_reclick_retention() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 10,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        owner: 10,
        component_id: 100,
        kind: ComponentKind::Text,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        owner: 10,
        component_id: 101,
        kind: ComponentKind::Text,
    });

    let frame = FrameViewPair {
        scene: Arc::new(store),
        display: None,
    };
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState::default();
    state.visible = true;
    state.select_entity(10, &epoch);

    let text_spec = ComponentSpec::lookup(ComponentKind::Text);
    let content_fi = text_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::UI_TEXT_CONTENT)
        .expect("Text.UI_TEXT_CONTENT") as u16;
    let text_a = comp_field_binding(0, content_fi, COMP_FIELD_SUB_PRIMARY);
    let text_b = comp_field_binding(1, content_fi, COMP_FIELD_SUB_PRIMARY);

    // 1) Node Name -> Utf8Text A in one click commits Name and immediately focuses Utf8Text A.
    let (c, a) = state.handle_click_with_frame(INSPECT_FIELD_NAME, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    state.on_name_text_input("Board");
    let (c, committed_name) = state.handle_click_with_frame(text_a, &frame, &pending, &epoch);
    assert!(c);
    assert_eq!(
        committed_name,
        Some(InspectorAction::SetNodeField {
            entity_id: 10,
            field_id: NODE_PROP_NAME,
            value: PropValue::Bytes(b"Board".to_vec()),
        })
    );
    assert!(state.is_editing_name());
    assert!(matches!(
        state.draft,
        Some(InspectorDraft::Text {
            component_id: Some(100),
            ..
        })
    ));

    // 2) Re-clicking the same Utf8Text A keeps focus and preserves typed draft without committing.
    state.on_name_text_input("_A");
    let (c, a) = state.handle_click_with_frame(text_a, &frame, &pending, &epoch);
    assert!(c && a.is_none());
    assert!(state.is_editing_name());
    assert!(matches!(
        &state.draft,
        Some(InspectorDraft::Text {
            component_id: Some(100),
            text,
            ..
        }) if text == "Label_A"
    ));

    // 3) Utf8Text A -> Utf8Text B in one click commits A and immediately focuses B.
    let (c, committed_a) = state.handle_click_with_frame(text_b, &frame, &pending, &epoch);
    assert!(c);
    assert_eq!(
        committed_a,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: edit_field_id::UI_TEXT_CONTENT,
            value: PropValue::Bytes(b"Label_A".to_vec()),
        })
    );
    assert!(state.is_editing_name());
    assert!(matches!(
        state.draft,
        Some(InspectorDraft::Text {
            component_id: Some(101),
            ..
        })
    ));

    // 4) Utf8Text B -> Node Name in one click commits B and immediately focuses Node Name.
    state.on_name_text_input("_B");
    let (c, committed_b) =
        state.handle_click_with_frame(INSPECT_FIELD_NAME, &frame, &pending, &epoch);
    assert!(c);
    assert_eq!(
        committed_b,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::UI_TEXT_CONTENT,
            value: PropValue::Bytes(b"Label_B".to_vec()),
        })
    );
    assert!(state.is_editing_name());
    assert!(matches!(
        state.draft,
        Some(InspectorDraft::Text {
            component_id: None,
            field_id: NODE_PROP_NAME,
            ..
        })
    ));
}

/// s-787: without modifying any `spatial_lens` UI production code, `RigidBody` automatically
/// surfaces under `Physics > Dynamics` in the hierarchical Attach browser, emits
/// `InspectorAction::AttachComponent { kind: RigidBody }` on click, and exposes editable
/// `MotionType` (enum) and `Mass` (positive f32) rows in the Inspector.
#[test]
fn s787_rigid_body_works_in_attach_browser_and_inspector_without_ui_changes() {
    use crate::system_ui::paint::AdaptedLayout;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        category_path_children, ComponentKind, ComponentSpec, CrdtOp, OpTimestamp,
    };

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 101,
            owner: 10,
            kind: ComponentKind::RigidBody,
        })
        .is_success());
    let frame = FrameViewPair::new(None, Arc::new(store));

    // 1) Attach browser surfaces Dynamics under Physics and RigidBody under Physics > Dynamics.
    let physics = category_path_children(&["Physics"]);
    assert_eq!(physics.subcategories, vec!["Colliders", "Dynamics"]);
    let dynamics = category_path_children(&["Physics", "Dynamics"]);
    assert!(dynamics
        .components
        .iter()
        .any(|s| s.kind == ComponentKind::RigidBody));

    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(10),
        hierarchy_root_open: true,
        attach_menu_open: true,
        attach_browser_path: vec!["Physics", "Dynamics"],
        ..Default::default()
    };
    let mut attach_layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut attach_layout, &mut state, &frame, &pending, &epoch);
    let rb_attach_binding = attach_kind_binding(ComponentKind::RigidBody.as_u16());
    assert!(
        attach_layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == rb_attach_binding),
        "Physics > Dynamics must render RigidBody attach button"
    );

    // Clicking the RigidBody attach button emits AttachComponent for RigidBody.
    let (consumed, act) =
        state.handle_click_with_frame(rb_attach_binding, &frame, &pending, &epoch);
    assert!(consumed);
    assert!(matches!(
        act,
        Some(InspectorAction::AttachComponent {
            entity_id: 10,
            kind: ComponentKind::RigidBody,
            ..
        })
    ));

    // 2) Inspector renders RigidBody header, MotionType enum row, and Mass row with no UI changes.
    state.attach_menu_open = false;
    state.attach_browser_path.clear();
    let mut insp_layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut insp_layout, &mut state, &frame, &pending, &epoch);
    let labels: Vec<&str> = insp_layout
        .meta
        .iter()
        .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
        .collect();
    assert!(
        labels.iter().any(|t| t.contains("RigidBody")),
        "Inspector must display RigidBody header; got {labels:?}"
    );
    assert!(
        labels.iter().any(|t| t.contains("MotionType")),
        "Inspector must display MotionType enum field; got {labels:?}"
    );
    assert!(
        labels.iter().any(|t| t.contains("Mass")),
        "Inspector must display Mass field; got {labels:?}"
    );

    // 3) Clicking MotionType cycles 0 (Dynamic) -> 1 (Kinematic) via SetComponentField.
    let rb_spec = ComponentSpec::lookup(ComponentKind::RigidBody);
    let motion_fi = rb_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::RIGID_BODY_MOTION_TYPE)
        .expect("RigidBody.MotionType") as u16;
    let (consumed, motion_act) = state.handle_click_with_frame(
        comp_field_binding(0, motion_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed);
    assert_eq!(
        motion_act,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::RIGID_BODY_MOTION_TYPE,
            value: PropValue::U32(1),
        })
    );

    // 4) Dragging Mass (F32Positive) commits SetComponentField without any UI changes.
    let mass_fi = rb_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::RIGID_BODY_MASS)
        .expect("RigidBody.Mass") as u16;
    let mass_binding = comp_field_binding(0, mass_fi, COMP_FIELD_SUB_PRIMARY);
    let base_mass = state
        .scalar_value_for_binding(mass_binding, &frame, &pending, &epoch)
        .expect("Mass F32Positive row must support scalar drag");
    assert!((base_mass - 1.0).abs() < 1e-6);
    assert!(state.apply_scalar_drag_for_binding(
        mass_binding,
        &frame,
        &pending,
        base_mass,
        0.0,
        15.0,
    ));
    let mass_act = state.finish_scalar_drag(&epoch);
    assert_eq!(
        mass_act,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(2.5),
        })
    );
}

#[test]
fn s814_inspector_static_mesh_asset_uri_display_inline_edit_and_fail_closed() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None));
    store.apply(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        owner: 10,
        component_id: 901,
        kind: ComponentKind::StaticMesh,
    });
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let frame = FrameViewPair::new(None, std::sync::Arc::new(store));

    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(10),
        hierarchy_root_open: true,
        ..Default::default()
    };

    // 1) Inspector exposes StaticMesh header + AssetUri field with placeholder when unset.
    let mut insp_layout = crate::system_ui::paint::AdaptedLayout::default();
    let _ = build_lens_view(&mut insp_layout, &mut state, &frame, &pending, &epoch);
    let labels: Vec<&str> = insp_layout
        .meta
        .iter()
        .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
        .collect();
    assert!(
        labels.iter().any(|t| t.contains("StaticMesh")),
        "Inspector must display StaticMesh header; got {labels:?}"
    );
    assert!(
        labels.iter().any(|t| t.contains("(alch:///blob/...)")),
        "Unset AssetUri field must show alch placeholder; got {labels:?}"
    );

    // 2) Clicking the AssetUri primary control begins inline editing; valid mixed-case URI
    //    commits normalized lowercase canonical bytes.
    let sm_spec = ComponentSpec::lookup(ComponentKind::StaticMesh);
    let uri_fi = sm_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::STATIC_MESH_ASSET_URI)
        .expect("StaticMesh.AssetUri") as u16;
    let uri_binding = comp_field_binding(0, uri_fi, COMP_FIELD_SUB_PRIMARY);

    let (consumed, act) = state.handle_click_with_frame(uri_binding, &frame, &pending, &epoch);
    assert!(consumed);
    assert!(act.is_none());
    assert!(state.is_editing_name());

    let mixed_uri = "alch://ASSETS.Example.COM/blob/FA24848FA7B971718CE6E8DC9BD2D211808FD64E4DDF555FEB66D4F82EE1E72A";
    state.on_name_text_input(mixed_uri);
    let committed = state.finish_name_edit();
    assert_eq!(
        committed,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 901,
            field_id: edit_field_id::STATIC_MESH_ASSET_URI,
            value: PropValue::Bytes(
                "alch://assets.example.com/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
                    .as_bytes()
                    .to_vec()
            ),
        })
    );

    // 3) Invalid URI (http:// or private IP) fails closed and emits None on commit.
    let (consumed2, _) = state.handle_click_with_frame(uri_binding, &frame, &pending, &epoch);
    assert!(consumed2);
    state.on_name_text_input("https://evil.example.com/mesh.glb");
    assert_eq!(state.finish_name_edit(), None);
}

#[test]
fn s866_inspector_f32x4_displays_four_slots_edits_and_rejects_out_of_range() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 10,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        component_id: 201,
        owner: 10,
        kind: ComponentKind::RectTransform,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: 202,
        owner: 10,
        kind: ComponentKind::VerticalLayout,
    });

    let frame = FrameViewPair::new(None, Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(10),
        hierarchy_root_open: true,
        ..Default::default()
    };

    // 1) Inspector emits 4 distinct sub-slot bindings (0..=3) for Anchors, Offsets, and Padding.
    let mut insp_layout = crate::system_ui::paint::AdaptedLayout::default();
    let _ = build_lens_view(&mut insp_layout, &mut state, &frame, &pending, &epoch);

    let rect_spec = ComponentSpec::lookup(ComponentKind::RectTransform);
    let Some(anchors_fi) = rect_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::UI_RECT_ANCHORS)
    else {
        panic!("missing RectTransform.Anchors");
    };
    let Some(offsets_fi) = rect_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::UI_RECT_OFFSETS)
    else {
        panic!("missing RectTransform.Offsets");
    };
    let vlayout_spec = ComponentSpec::lookup(ComponentKind::VerticalLayout);
    let Some(pad_fi) = vlayout_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::VERTICAL_LAYOUT_PADDING)
    else {
        panic!("missing VerticalLayout.Padding");
    };

    for (comp_slot, fi) in [(0u16, anchors_fi as u16), (0u16, offsets_fi as u16)] {
        for sub in 0..4u8 {
            let b = comp_field_binding(comp_slot, fi, sub);
            assert!(
                insp_layout.paint.prims.iter().any(|p| p.key.0 == b),
                "expected 4-element F32x4 binding comp={comp_slot} fi={fi} sub={sub}"
            );
        }
    }

    // Scroll Inspector down to bring VerticalLayout.Padding into viewport and verify 4 slots.
    state.inspector_scroll = 240.0;
    let mut insp_scrolled = crate::system_ui::paint::AdaptedLayout::default();
    let _ = build_lens_view(&mut insp_scrolled, &mut state, &frame, &pending, &epoch);
    for sub in 0..4u8 {
        let b = comp_field_binding(1, pad_fi as u16, sub);
        assert!(
            insp_scrolled.paint.prims.iter().any(|p| p.key.0 == b),
            "expected 4-element F32x4 binding comp=1 fi={pad_fi} sub={sub}"
        );
    }

    // 2) Valid edit on Anchors X0 (sub_slot 0): 0.0 -> 0.25 commits PropValue::F32x4([0.25, 0.0, 1.0, 1.0]).
    let anchor_x0 = comp_field_binding(0, anchors_fi as u16, 0);
    let Some(base_x0) = state.scalar_value_for_binding(anchor_x0, &frame, &pending, &epoch) else {
        panic!("expected scalar_value_for_binding for Anchors.X0");
    };
    assert!((base_x0 - 0.0).abs() < 1e-6);
    assert!(state.apply_scalar_drag_for_binding(anchor_x0, &frame, &pending, base_x0, 0.0, 50.0));
    assert_eq!(
        state.finish_scalar_drag(&epoch),
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 201,
            field_id: edit_field_id::UI_RECT_ANCHORS,
            value: PropValue::F32x4([0.25, 0.0, 1.0, 1.0]),
        })
    );

    // 3) Out-of-range drag on Anchors X0 (negative / > 1.0) and Padding (< 0 / > 512) fails closed.
    assert!(!state.apply_scalar_drag_for_binding(anchor_x0, &frame, &pending, 0.0, 0.0, -20.0));
    assert!(!state.apply_scalar_drag_for_binding(anchor_x0, &frame, &pending, 0.0, 0.0, 500.0));
    assert_eq!(state.finish_scalar_drag(&epoch), None);

    // 4) Pending-overlay preservation & inverted Anchors (min_x > max_x / min_y > max_y) fail closed.
    let mut pending_anchors = PendingEditOverlay::default();
    pending_anchors.push(
        401,
        alchemy_client_core::pending_edits::PendingEditOp::SetComponentField {
            entity_id: 10,
            component_id: 201,
            field_id: edit_field_id::UI_RECT_ANCHORS,
            value: PropValue::F32x4([0.4, 0.2, 0.8, 0.7]),
        },
    );
    // Dragging X0 from 0.4 to 0.9 (> X1=0.8) fails closed.
    assert!(!state.apply_scalar_drag_for_binding(
        anchor_x0,
        &frame,
        &pending_anchors,
        0.4,
        0.0,
        100.0,
    ));
    // Dragging Y0 from 0.2 to 0.8 (> Y1=0.7) fails closed.
    let anchor_y0 = comp_field_binding(0, anchors_fi as u16, 1);
    assert!(!state.apply_scalar_drag_for_binding(
        anchor_y0,
        &frame,
        &pending_anchors,
        0.2,
        0.0,
        120.0,
    ));
    assert_eq!(state.finish_scalar_drag(&epoch), None);
    // Valid drag on Y0 from 0.2 -> 0.3 preserves pending X0=0.4, X1=0.8, Y1=0.7.
    assert!(state.apply_scalar_drag_for_binding(
        anchor_y0,
        &frame,
        &pending_anchors,
        0.2,
        0.0,
        20.0,
    ));
    assert_eq!(
        state.finish_scalar_drag(&epoch),
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 201,
            field_id: edit_field_id::UI_RECT_ANCHORS,
            value: PropValue::F32x4([0.4, 0.3, 0.8, 0.7]),
        })
    );

    let pad_top = comp_field_binding(1, pad_fi as u16, 0);
    let Some(base_pad) = state.scalar_value_for_binding(pad_top, &frame, &pending, &epoch) else {
        panic!("expected scalar_value_for_binding for Padding.T");
    };
    assert!((base_pad - 12.0).abs() < 1e-6);
    assert!(!state.apply_scalar_drag_for_binding(pad_top, &frame, &pending, base_pad, 0.0, -100.0));
    assert!(!state.apply_scalar_drag_for_binding(pad_top, &frame, &pending, base_pad, 0.0, 2000.0));
    assert_eq!(state.finish_scalar_drag(&epoch), None);

    // Valid Padding edit: 12.0 + 20 * 0.5 = 22.0.
    assert!(state.apply_scalar_drag_for_binding(pad_top, &frame, &pending, base_pad, 0.0, 20.0));
    assert_eq!(
        state.finish_scalar_drag(&epoch),
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 202,
            field_id: edit_field_id::VERTICAL_LAYOUT_PADDING,
            value: PropValue::F32x4([22.0, 12.0, 12.0, 12.0]),
        })
    );
}

#[test]
fn s866_inspector_bool_component_field_toggles_layout_element_and_mask() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 20,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        component_id: 301,
        owner: 20,
        kind: ComponentKind::LayoutElement,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: 302,
        owner: 20,
        kind: ComponentKind::Mask,
    });

    let frame = FrameViewPair::new(None, Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(20),
        hierarchy_root_open: true,
        ..Default::default()
    };

    let le_spec = ComponentSpec::lookup(ComponentKind::LayoutElement);
    let Some(ignore_fi) = le_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT)
    else {
        panic!("missing LayoutElement.IgnoreLayout");
    };
    let mask_spec = ComponentSpec::lookup(ComponentKind::Mask);
    let Some(show_fi) = mask_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::MASK_SHOW_MASK_GRAPHIC)
    else {
        panic!("missing Mask.ShowMaskGraphic");
    };

    // LayoutElement.IgnoreLayout defaults to false -> click toggles to true.
    let ignore_binding = comp_field_binding(0, ignore_fi as u16, COMP_FIELD_SUB_PRIMARY);
    assert_eq!(
        state.handle_click_with_frame(ignore_binding, &frame, &pending, &epoch),
        (
            true,
            Some(InspectorAction::SetComponentField {
                entity_id: 20,
                component_id: 301,
                field_id: edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT,
                value: PropValue::Bool(true),
            })
        )
    );

    // Mask.ShowMaskGraphic defaults to true -> click toggles to false.
    let show_binding = comp_field_binding(1, show_fi as u16, COMP_FIELD_SUB_PRIMARY);
    assert_eq!(
        state.handle_click_with_frame(show_binding, &frame, &pending, &epoch),
        (
            true,
            Some(InspectorAction::SetComponentField {
                entity_id: 20,
                component_id: 302,
                field_id: edit_field_id::MASK_SHOW_MASK_GRAPHIC,
                value: PropValue::Bool(false),
            })
        )
    );
}

#[test]
fn s884_inspector_canvas_collider_ref_picker_and_driven_box_collider_lock() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 30,
        parent: None,
    });
    // Attach order: comp_slot 0 = Canvas (401), comp_slot 1 = BoxCollider (402).
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        component_id: 401,
        owner: 30,
        kind: ComponentKind::Canvas,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: 402,
        owner: 30,
        kind: ComponentKind::BoxCollider,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(4, 1),
        component_id: 401,
        prop_key: edit_field_id::UI_CANVAS_WIDTH_M,
        value: PropValue::F32(2.0),
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(5, 1),
        component_id: 401,
        prop_key: edit_field_id::UI_CANVAS_HEIGHT_M,
        value: PropValue::F32(1.0),
    });

    let canvas_spec = ComponentSpec::lookup(ComponentKind::Canvas);
    let Some(collider_fi) = canvas_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::UI_CANVAS_COLLIDER)
    else {
        panic!("missing Canvas.Collider field");
    };
    let box_spec = ComponentSpec::lookup(ComponentKind::BoxCollider);
    let Some(size_fi) = box_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::BOX_COLLIDER_SIZE)
    else {
        panic!("missing BoxCollider.Size field");
    };
    let Some(offset_fi) = box_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::BOX_COLLIDER_OFFSET)
    else {
        panic!("missing BoxCollider.Offset field");
    };

    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(30),
        hierarchy_root_open: true,
        ..Default::default()
    };

    // 1) Ref Picker: click Canvas.Collider Bind -> click BoxCollider [Pick] -> emits SetComponentField(402).
    let frame_undriven = FrameViewPair::new(None, Arc::new(store.clone()));
    let bind_btn = comp_field_binding(0, collider_fi as u16, COMP_FIELD_SUB_PRIMARY);
    assert_eq!(
        state.handle_click_with_frame(bind_btn, &frame_undriven, &pending, &epoch),
        (true, None)
    );
    assert!(state.is_ref_bind_pending());

    let pick_box = comp_pick_ref_binding(1);
    assert_eq!(
        state.handle_click_with_frame(pick_box, &frame_undriven, &pending, &epoch),
        (
            true,
            Some(InspectorAction::SetComponentField {
                entity_id: 30,
                component_id: 401,
                field_id: edit_field_id::UI_CANVAS_COLLIDER,
                value: PropValue::ComponentRef(402),
            })
        )
    );
    assert!(!state.is_ref_bind_pending());

    // Clear button emits ComponentRef(0).
    let clr_btn = comp_field_binding(0, collider_fi as u16, COMP_FIELD_SUB_CLEAR);
    assert_eq!(
        state.handle_click_with_frame(clr_btn, &frame_undriven, &pending, &epoch),
        (
            true,
            Some(InspectorAction::SetComponentField {
                entity_id: 30,
                component_id: 401,
                field_id: edit_field_id::UI_CANVAS_COLLIDER,
                value: PropValue::ComponentRef(0),
            })
        )
    );

    // Undriven BoxCollider.Size X is editable via scalar scrub.
    let size_x_b = comp_field_binding(1, size_fi as u16, 0);
    let offset_x_b = comp_field_binding(1, offset_fi as u16, 0);
    assert_eq!(
        state.scalar_value_for_binding(size_x_b, &frame_undriven, &pending, &epoch),
        Some(0.5)
    );
    assert!(state.apply_scalar_drag_for_binding(
        size_x_b,
        &frame_undriven,
        &pending,
        0.5,
        0.0,
        25.0
    ));
    assert_eq!(
        state.finish_scalar_drag(&epoch),
        Some(InspectorAction::SetComponentField {
            entity_id: 30,
            component_id: 402,
            field_id: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3([0.75, 0.5, 0.5]),
        })
    );

    // 2) Driven state: bind Canvas(401).Collider -> BoxCollider(402).
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(6, 1),
        component_id: 401,
        prop_key: edit_field_id::UI_CANVAS_COLLIDER,
        value: PropValue::ComponentRef(402),
    });
    let frame_driven = FrameViewPair::new(None, Arc::new(store));

    // Pack Inspector with Canvas collapsed so BoxCollider rows are inside visible clip.
    state.collapsed_components.insert(401);
    let mut driven_layout = crate::system_ui::paint::AdaptedLayout::default();
    let _ = build_lens_view(
        &mut driven_layout,
        &mut state,
        &frame_driven,
        &pending,
        &epoch,
    );
    let driven_labels: Vec<&str> = driven_layout
        .meta
        .iter()
        .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
        .collect();
    assert!(
        driven_labels.iter().filter(|&&t| t == "Driven").count() >= 2,
        "driven BoxCollider must render Driven badges for Size and Offset; got {driven_labels:?}"
    );
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack_personal_lens_with_frame(
        &mut state,
        &frame_driven,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );

    // None of BoxCollider's Size/Offset sub-slots may be emitted with interactive bindings.
    for fi in [size_fi, offset_fi] {
        for sub in 0u8..3u8 {
            let b = comp_field_binding(1, fi as u16, sub);
            assert!(
                !prims.iter().any(|p| p.binding_id == b),
                "driven BoxCollider field (fi={fi}, sub={sub}) must be locked (binding_id=0)"
            );
        }
    }

    // Even if handlers are invoked directly with BoxCollider Size/Offset bindings, no action is emitted.
    for b in [size_x_b, offset_x_b] {
        assert_eq!(
            state.handle_click_with_frame(b, &frame_driven, &pending, &epoch),
            (false, None)
        );
        assert_eq!(
            state.scalar_value_for_binding(b, &frame_driven, &pending, &epoch),
            None
        );
        assert!(!state.apply_scalar_drag_for_binding(b, &frame_driven, &pending, 0.5, 0.0, 20.0));
        assert_eq!(state.finish_scalar_drag(&epoch), None);
    }
}

#[test]
fn s904_hierarchy_collapse_chevron_render_toggle_filter_prune_and_scroll_clamp() {
    use crate::system_ui::paint::AdaptedLayout;

    let epoch = epoch_with_one_row();
    let pending = PendingEditOverlay::default();
    let mut store = SceneStore::new();
    // Root 10 ("ParentA") -> children 11 ("ChildOne"), 12 ("ChildTwo"), 13 ("ChildThree")
    // Root 20 ("LeafB") (no children)
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(11, Some(10)));
    assert!(store.seed_node(12, Some(10)));
    assert!(store.seed_node(13, Some(10)));
    assert!(store.seed_node(20, None));
    for (nid, name) in [
        (10u32, "ParentA"),
        (11, "ChildOne"),
        (12, "ChildTwo"),
        (13, "ChildThree"),
        (20, "LeafB"),
    ] {
        store.apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(1, nid as u64),
            node: nid,
            prop_key: NODE_PROP_NAME,
            value: PropValue::Bytes(name.as_bytes().to_vec()),
        });
    }
    let frame = FrameViewPair::new(None, Arc::new(store));

    let mut state = SpatialLensState {
        visible: true,
        hierarchy_root_open: true,
        ..Default::default()
    };
    state.select_entity(20, &epoch);

    // 1) Initial expanded view: row 0 (ParentA, has_children=true) has collapse toggle + chevron_down;
    //    rows 1..=4 (children & LeafB, has_children=false) must NOT emit collapse toggles.
    let mut layout = AdaptedLayout::default();
    let count = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);
    assert_eq!(count, 5);
    assert!(
        layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == hierarchy_collapse_binding(0)),
        "parent row 0 must render collapse toggle binding"
    );
    for leaf_idx in 1u32..5u32 {
        assert!(
            !layout
                .paint
                .prims
                .iter()
                .any(|p| p.key.0 == hierarchy_collapse_binding(leaf_idx)),
            "leaf row {leaf_idx} must not render collapse toggle"
        );
    }
    assert!(
        layout.meta.iter().any(|m| m.icon == Some("chevron_down")),
        "expanded parent row must show chevron_down icon"
    );

    // 2) Scroll down to row 4, then click row 0 collapse toggle:
    //    must collapse ParentA, keep selection=20 unchanged, emit no network action,
    //    and clamp hierarchy_scroll within the new 2-row range (0..=1).
    state.hierarchy_scroll = 4;
    let (consumed, act) =
        state.handle_click_with_frame(hierarchy_collapse_binding(0), &frame, &pending, &epoch);
    assert!(consumed && act.is_none());
    assert_eq!(
        state.selected_entity_id,
        Some(20),
        "collapse toggle must not change selected_entity_id"
    );
    assert!(state.collapsed_entities.contains(&10));
    assert!(
        state.hierarchy_scroll <= 1,
        "hierarchy_scroll ({}) must clamp to new row range after collapse",
        state.hierarchy_scroll
    );

    // Reset scroll to 0 and verify collapsed row shows chevron_right and only 2 rows remain.
    state.hierarchy_scroll = 0;
    let mut collapsed_layout = AdaptedLayout::default();
    let collapsed_count =
        build_lens_view(&mut collapsed_layout, &mut state, &frame, &pending, &epoch);
    assert_eq!(collapsed_count, 2);
    assert!(
        collapsed_layout
            .meta
            .iter()
            .any(|m| m.icon == Some("chevron_right")),
        "collapsed parent row must show chevron_right icon"
    );

    // 3) Search filter bypasses collapse so matching descendants are visible,
    //    and hides/disables collapse toggles fail-closed while active.
    state.set_hierarchy_filter("ParentA");
    let mut filtered_parent_layout = AdaptedLayout::default();
    let _ = build_lens_view(
        &mut filtered_parent_layout,
        &mut state,
        &frame,
        &pending,
        &epoch,
    );
    assert!(
        !filtered_parent_layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == hierarchy_collapse_binding(0)),
        "collapse toggle must not render while search filter is active"
    );
    assert_eq!(
        state.handle_click_with_frame(hierarchy_collapse_binding(0), &frame, &pending, &epoch),
        (false, None),
        "collapse toggle click must fail closed while search filter is active"
    );
    assert!(
        state.collapsed_entities.contains(&10),
        "collapsed_entities must stay unchanged while search filter is active"
    );

    state.set_hierarchy_filter("ChildTwo");
    let filtered_ids: Vec<u32> = state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .map(|r| r.entity_id)
        .collect();
    assert_eq!(filtered_ids, vec![12]);
    state.clear_hierarchy_filter();
    let after_clear_ids: Vec<u32> = state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .map(|r| r.entity_id)
        .collect();
    assert_eq!(after_clear_ids, vec![10, 20]);

    // 4) Non-live (deleted) entity IDs are pruned from collapsed_entities on cache refresh.
    let mut store_deleted = SceneStore::new();
    assert!(store_deleted.seed_node(20, None));
    let frame_deleted = FrameViewPair::new(None, Arc::new(store_deleted));
    let _ = state.ensure_hierarchy_cache(&frame_deleted);
    assert!(
        !state.collapsed_entities.contains(&10),
        "non-live entity 10 must be pruned from collapsed_entities"
    );

    // 5) Read-only panel rejects collapse toggle fail-closed.
    state.read_only = true;
    let (ro_consumed, ro_act) =
        state.handle_click_with_frame(hierarchy_collapse_binding(0), &frame, &pending, &epoch);
    assert!(!ro_consumed && ro_act.is_none());
    assert!(state.collapsed_entities.is_empty());
}

#[test]
fn s909_u32_range_fields_render_and_scrub_with_bounds() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue};

    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 100,
            owner: 10,
            kind: ComponentKind::FormulaRoot,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(3),
            component_id: 101,
            owner: 10,
            kind: ComponentKind::FormulaNode,
        })
        .is_success());

    let frame = FrameViewPair::new(None, Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState::default();
    state.visible = true;
    state.selected_entity_id = Some(10);

    // 1) Inspector view builds cleanly with FormulaRoot (U32Range 1..=1) & FormulaNode (U32Range 0..=100_000).
    let mut layout = crate::system_ui::paint::AdaptedLayout::default();
    let _ = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);

    // FormulaRoot field 2 is FORMULA_ROOT_SCHEMA_VERSION (min==max==1): drag must fail closed (false).
    let root_spec = ComponentSpec::lookup(ComponentKind::FormulaRoot);
    let Some(ver_idx) = root_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::FORMULA_ROOT_SCHEMA_VERSION)
    else {
        panic!("missing FORMULA_ROOT_SCHEMA_VERSION");
    };
    let ver_binding = comp_field_binding(0, ver_idx as u16, 0);
    assert_eq!(
        state.scalar_value_for_binding(ver_binding, &frame, &pending, &epoch),
        Some(1.0)
    );
    assert!(!state.apply_scalar_drag_for_binding(ver_binding, &frame, &pending, 1.0, 0.0, 5.0));

    // FormulaNode field FORMULA_NODE_SOURCE_FIELD_ID (0..=100_000): scrub updates draft and commits U32.
    let node_spec = ComponentSpec::lookup(ComponentKind::FormulaNode);
    let Some(src_fid_idx) = node_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID)
    else {
        panic!("missing FORMULA_NODE_SOURCE_FIELD_ID");
    };
    let src_fid_binding = comp_field_binding(1, src_fid_idx as u16, 0);
    assert_eq!(
        state.scalar_value_for_binding(src_fid_binding, &frame, &pending, &epoch),
        Some(0.0)
    );
    assert!(state.apply_scalar_drag_for_binding(src_fid_binding, &frame, &pending, 0.0, 0.0, 24.4));
    let act = state.finish_scalar_drag(&epoch);
    assert_eq!(
        act,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
            value: PropValue::U32(24),
        })
    );

    // Non-finite du_px must fail closed.
    assert!(!state.apply_scalar_drag_for_binding(
        src_fid_binding,
        &frame,
        &pending,
        0.0,
        0.0,
        f32::NAN
    ));

    // Values above 2^24 (near u32::MAX) must preserve exact ±1 integer steps without f32 precision loss.
    let mut hi_store = SceneStore::new();
    assert!(hi_store
        .apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        })
        .is_success());
    assert!(hi_store
        .apply(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 101,
            owner: 10,
            kind: ComponentKind::FormulaNode,
        })
        .is_success());
    assert!(hi_store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(3),
            component_id: 101,
            prop_key: edit_field_id::FORMULA_NODE_CONST_U32,
            value: PropValue::U32(u32::MAX - 1),
        })
        .is_success());
    let hi_frame = FrameViewPair::new(None, Arc::new(hi_store));
    let Some(const_u32_idx) = node_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::FORMULA_NODE_CONST_U32)
    else {
        panic!("missing FORMULA_NODE_CONST_U32");
    };
    let const_u32_binding = comp_field_binding(0, const_u32_idx as u16, 0);
    assert!(state.apply_scalar_drag_for_binding(
        const_u32_binding,
        &hi_frame,
        &pending,
        (u32::MAX - 1) as f32,
        0.0,
        1.0
    ));
    let hi_act = state.finish_scalar_drag(&epoch);
    assert_eq!(
        hi_act,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::FORMULA_NODE_CONST_U32,
            value: PropValue::U32(u32::MAX),
        })
    );
}
