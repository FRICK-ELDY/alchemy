//! Integration tests for `SpatialLens` `MeshRenderer` per-submesh `Material[0..N]` slot rows,
//! `s-905` reference grab binding, wrong-role fail-closed rejection, `Clr`, and `+ Add Slot` (s-1103).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::{
    decode_component_ref_list, edit_field_id, encode_component_ref_list, MAX_MESH_MATERIAL_SLOTS,
};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

use super::super::binding::{
    mesh_material_slot_binding, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY,
    MESH_MATERIAL_SLOT_SUB_ADD,
};
use super::super::frame_view::FrameViewPair;
use super::layout::build_lens_view;
use super::state::{GrabbedRefPayload, HeldRefGrab, InspectorAction, SpatialLensState};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::AdaptedLayout;

fn build_mesh_material_slots_scene() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    for node in [1u32, 2, 3, 4] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: None,
                ts,
            })
            .is_success());
    }
    // Entity 1: MeshRenderer (cid 100) with initial slot [200]
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 100,
            kind: ComponentKind::MeshRenderer,
            ts,
        })
        .is_success());
    // Entity 2: Material A (cid 200) and Material B (cid 201)
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 200,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 201,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    // Entity 3: disabled Material (cid 202)
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 3,
            component_id: 202,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 202,
            enabled: false,
            ts: OpTimestamp::new(2, 1),
        })
        .is_success());
    // Entity 4: Texture2D (cid 300) — wrong role for Material slot
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 4,
            component_id: 300,
            kind: ComponentKind::Texture2D,
            ts,
        })
        .is_success());

    let Some(encoded) = encode_component_ref_list(&[200, 0]) else {
        panic!("encode initial slots");
    };
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MESH_RENDERER_MATERIALS,
            value: PropValue::Bytes(encoded),
            ts: OpTimestamp::new(3, 1),
        })
        .is_success());
    store
}

fn make_frame(store: SceneStore) -> FrameViewPair {
    FrameViewPair::new(None, Arc::new(store))
}

#[test]
fn s1103_inspector_emits_material_slot_rows_and_applies_ref_grab_and_clear() {
    let store = build_mesh_material_slots_scene();
    let frame = make_frame(store);
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();
    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(1),
        height_px: 960.0,
        ..SpatialLensState::default()
    };

    // 1. Inspector emits bindings for Material[0], Material[1], Clr buttons, and + Add Slot.
    let mut layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);
    let b_slot0 = mesh_material_slot_binding(0, 0, COMP_FIELD_SUB_PRIMARY);
    let b_slot1 = mesh_material_slot_binding(0, 1, COMP_FIELD_SUB_PRIMARY);
    let b_clr0 = mesh_material_slot_binding(0, 0, COMP_FIELD_SUB_CLEAR);
    let b_add = mesh_material_slot_binding(0, 2, MESH_MATERIAL_SLOT_SUB_ADD);
    for (label, b) in [
        ("Material[0]", b_slot0),
        ("Material[1]", b_slot1),
        ("Material[0] Clr", b_clr0),
        ("+ Add Material Slot", b_add),
    ] {
        assert!(
            layout.paint.prims.iter().any(|p| p.key.0 == b),
            "{label} binding missing"
        );
    }

    // 2. s-905 ref grab of valid Material (cid 201) onto Material[1] produces [200, 201].
    let held_mat_b = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 2,
            component_id: 201,
            kind: ComponentKind::Material,
        },
        source_slot_entity_id: None,
    };
    let (consumed, action) =
        state.handle_click_with_held_ref(b_slot1, &frame, &pending, &epoch, Some(held_mat_b));
    assert!(consumed);
    let Some(InspectorAction::SetComponentField {
        entity_id: 1,
        component_id: 100,
        field_id,
        value: PropValue::Bytes(raw),
    }) = action
    else {
        panic!("expected SetComponentField for Material[1] ref grab");
    };
    assert_eq!(field_id, edit_field_id::MESH_RENDERER_MATERIALS);
    assert_eq!(decode_component_ref_list(&raw), Some(vec![200, 201]));

    // 3. Wrong-role (Texture2D), disabled Material, and Entity payloads are rejected fail-closed.
    for bad_payload in [
        GrabbedRefPayload::Component {
            owner_entity_id: 4,
            component_id: 300,
            kind: ComponentKind::Texture2D,
        },
        GrabbedRefPayload::Component {
            owner_entity_id: 3,
            component_id: 202,
            kind: ComponentKind::Material,
        },
        GrabbedRefPayload::Entity { entity_id: 2 },
    ] {
        let bad_held = HeldRefGrab {
            payload: bad_payload,
            source_slot_entity_id: None,
        };
        let (bad_consumed, bad_action) =
            state.handle_click_with_held_ref(b_slot1, &frame, &pending, &epoch, Some(bad_held));
        assert!(!bad_consumed, "bad payload must not be consumed");
        assert!(
            bad_action.is_none(),
            "bad payload must be rejected fail-closed"
        );
    }

    // 4. Clr on Material[0] clears slot 0 -> [0, 0] while keeping slot count.
    let (clr_consumed, clr_action) =
        state.handle_click_with_held_ref(b_clr0, &frame, &pending, &epoch, None);
    assert!(clr_consumed);
    let Some(InspectorAction::SetComponentField {
        field_id: clr_fid,
        value: PropValue::Bytes(clr_raw),
        ..
    }) = clr_action
    else {
        panic!("expected SetComponentField on Clr");
    };
    assert_eq!(clr_fid, edit_field_id::MESH_RENDERER_MATERIALS);
    assert_eq!(decode_component_ref_list(&clr_raw), Some(vec![0, 0]));

    // 5. + Add Material Slot appends a new 0 slot -> [200, 0, 0].
    let (add_consumed, add_action) =
        state.handle_click_with_held_ref(b_add, &frame, &pending, &epoch, None);
    assert!(add_consumed);
    let Some(InspectorAction::SetComponentField {
        value: PropValue::Bytes(add_raw),
        ..
    }) = add_action
    else {
        panic!("expected SetComponentField on + Add Material Slot");
    };
    assert_eq!(decode_component_ref_list(&add_raw), Some(vec![200, 0, 0]));

    // 6. Out-of-range slot index (>= MAX_MESH_MATERIAL_SLOTS) is rejected fail-closed.
    let b_oob =
        mesh_material_slot_binding(0, MAX_MESH_MATERIAL_SLOTS as u16, COMP_FIELD_SUB_PRIMARY);
    let (_, oob_action) =
        state.handle_click_with_held_ref(b_oob, &frame, &pending, &epoch, Some(held_mat_b));
    assert!(
        oob_action.is_none(),
        "slot_idx >= MAX_MESH_MATERIAL_SLOTS must fail closed"
    );
}
