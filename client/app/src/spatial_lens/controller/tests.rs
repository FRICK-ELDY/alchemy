use super::*;
use crate::spatial_lens::extract::{InspectorScalarScrub, SoftLeaseChrome};
use crate::spatial_lens::laser::LaserCursorKind;
use crate::spatial_lens::prim::{pack_panel_kind, GpuPanelHeader, GpuUiPrim, UiPrimKind};

#[test]
fn append_rebased_panels_offsets_headers_and_prim_panel_indices() {
    let mut dst_headers = vec![GpuPanelHeader {
        prim_start_index: 0,
        prim_count: 2,
        ..Default::default()
    }];
    let mut dst_prims = vec![
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            ..Default::default()
        },
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(0, UiPrimKind::MsdfGlyph, 3),
            ..Default::default()
        },
    ];

    let src_headers = vec![
        GpuPanelHeader {
            prim_start_index: 0,
            prim_count: 1,
            ..Default::default()
        },
        GpuPanelHeader {
            prim_start_index: 1,
            prim_count: 1,
            ..Default::default()
        },
    ];
    let src_prims = vec![
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(0, UiPrimKind::FlatRect, 5),
            binding_id: 101,
            ..Default::default()
        },
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(1, UiPrimKind::MsdfGlyph, 7),
            binding_id: 202,
            ..Default::default()
        },
    ];

    append_rebased_panels(&src_headers, &src_prims, &mut dst_headers, &mut dst_prims);

    assert_eq!(dst_headers.len(), 3);
    assert_eq!(dst_headers[1].prim_start_index, 2);
    assert_eq!(dst_headers[2].prim_start_index, 3);
    assert_eq!(dst_prims.len(), 4);
    assert_eq!(
        dst_prims[2].panel_and_kind,
        pack_panel_kind(1, UiPrimKind::FlatRect, 5)
    );
    assert_eq!(
        dst_prims[3].panel_and_kind,
        pack_panel_kind(2, UiPrimKind::MsdfGlyph, 7)
    );
    assert_eq!(dst_prims[2].binding_id, 101);
    assert_eq!(dst_prims[3].binding_id, 202);
}

#[test]
fn append_rebased_panels_rejects_out_of_range_panel_index_atomically() {
    let mut dst_headers = vec![GpuPanelHeader::default()];
    let mut dst_prims = vec![GpuUiPrim::default()];
    let src_headers = vec![GpuPanelHeader {
        prim_start_index: 0,
        prim_count: 1,
        ..Default::default()
    }];
    let bad_prims = vec![GpuUiPrim {
        panel_and_kind: pack_panel_kind(2, UiPrimKind::FlatRect, 0),
        ..Default::default()
    }];
    append_rebased_panels(&src_headers, &bad_prims, &mut dst_headers, &mut dst_prims);
    assert_eq!(dst_headers.len(), 1);
    assert_eq!(dst_prims.len(), 1);
}

#[test]
fn cursor_kind_tracks_binding_and_scrub_states() {
    let mut ctrl = SpatialLensController::new();
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Default);

    ctrl.state.hovered_binding = 1;
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Interaction);

    ctrl.state.scalar_scrub = Some(InspectorScalarScrub {
        field_binding: 99,
        start_u: 10.0,
        base_value: 1.0,
    });
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Slider);

    ctrl.state.soft_lease = Some(SoftLeaseChrome {
        holder_actor_id: 77,
        is_mine: false,
    });
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::PeerLocked);

    ctrl.state.soft_lease = Some(SoftLeaseChrome {
        holder_actor_id: 10,
        is_mine: true,
    });
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Slider);
}

fn s905_next_ts(lamport: &mut u64) -> alchemy_shared_sim::OpTimestamp {
    *lamport += 1;
    alchemy_shared_sim::OpTimestamp {
        lamport: *lamport,
        actor_id: 1,
    }
}

fn s905_build_test_scene() -> (
    std::sync::Arc<alchemy_shared_sim::SceneStore>,
    crate::sync::epoch_view::EpochViewState,
) {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, PropValue, SceneStore, TRASH_ENTITY_ID};
    let mut store = SceneStore::new();
    let mut lamport = 0u64;
    // Entity 10: Logic (cid=100) + MeshRenderer (cid=101)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: s905_next_ts(&mut lamport),
        node: 10,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 10,
        component_id: 100,
        kind: ComponentKind::Logic,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 10,
        component_id: 101,
        kind: ComponentKind::MeshRenderer,
    });
    // Entity 15: MeshRenderer only (cid=150) — compact top-of-inspector target for layout/ray tests.
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: s905_next_ts(&mut lamport),
        node: 15,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 15,
        component_id: 150,
        kind: ComponentKind::MeshRenderer,
    });
    // Entity 20: BoxMesh (cid=200, enabled), Material (cid=201, enabled), Disabled BoxMesh (cid=202)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: s905_next_ts(&mut lamport),
        node: 20,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 20,
        component_id: 200,
        kind: ComponentKind::BoxMesh,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 20,
        component_id: 201,
        kind: ComponentKind::Material,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 20,
        component_id: 202,
        kind: ComponentKind::BoxMesh,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentEnabled {
        ts: s905_next_ts(&mut lamport),
        component_id: 202,
        enabled: false,
    });
    // Entity 30: Light (cid=300, detached)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: s905_next_ts(&mut lamport),
        node: 30,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 30,
        component_id: 300,
        kind: ComponentKind::Light,
    });
    let _ = store.apply_sparse(CrdtOp::DetachComponent {
        ts: s905_next_ts(&mut lamport),
        component_id: 300,
    });
    // Entity 40: Trashed (non-live)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: s905_next_ts(&mut lamport),
        node: 40,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::MoveNode {
        ts: s905_next_ts(&mut lamport),
        node: 40,
        new_parent: Some(TRASH_ENTITY_ID),
    });
    // Entity 50: Canvas (cid=500) driving BoxCollider (cid=501) for Driven lock check
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: s905_next_ts(&mut lamport),
        node: 50,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 50,
        component_id: 500,
        kind: ComponentKind::Canvas,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: s905_next_ts(&mut lamport),
        owner: 50,
        component_id: 501,
        kind: ComponentKind::BoxCollider,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: s905_next_ts(&mut lamport),
        component_id: 500,
        prop_key: alchemy_protocol::edit_field_id::UI_CANVAS_COLLIDER,
        value: PropValue::ComponentRef(501),
    });

    (
        std::sync::Arc::new(store),
        crate::sync::epoch_view::EpochViewState::new(),
    )
}

fn s905_field_index(kind: alchemy_shared_sim::ComponentKind, field_id: u32) -> u16 {
    let spec = alchemy_shared_sim::ComponentSpec::lookup(kind);
    match spec.fields.iter().position(|f| f.field_id == field_id) {
        Some(idx) => idx as u16,
        None => panic!("missing field_id {field_id} on {kind:?}"),
    }
}

fn s905_ray_to_prim_center(header: &GpuPanelHeader, prim: &GpuUiPrim) -> crate::world_hit::Ray {
    let u = prim.rect[0] + prim.rect[2] * 0.5;
    let v = header.dimensions[1] - (prim.rect[1] + prim.rect[3] * 0.5);
    let target = crate::spatial_lens::canvas_uv_to_world_pos(header, u, v, 0.0);
    let m = glam::Mat4::from_cols_array_2d(&header.world_matrix);
    let normal = m.transform_vector3(glam::Vec3::Z).normalize_or_zero();
    let origin = target + normal * 1.0;
    crate::world_hit::Ray {
        origin,
        dir: (target - origin).normalize_or_zero(),
    }
}

#[test]
fn s905_controller_ref_grab_multi_apply_fail_closed_and_release_no_apply() {
    use crate::spatial_lens::binding::{
        comp_field_binding, comp_header_binding, encode_hierarchy_binding, COMP_FIELD_SUB_PRIMARY,
        COMP_HEADER_COLLAPSE,
    };
    use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab, InspectorAction};
    use crate::spatial_lens::frame_view::FrameViewPair;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let (scene, epoch) = s905_build_test_scene();
    let frame = FrameViewPair::new(None, scene);
    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.select_entity(20, &epoch);

    // 1) Grab BoxMesh(200) from component header on Entity 20.
    let grabbed_mesh =
        ctrl.try_begin_ref_grab_at_binding(comp_header_binding(0, COMP_HEADER_COLLAPSE), &frame);
    assert_eq!(
        grabbed_mesh,
        Some(HeldRefGrab {
            payload: GrabbedRefPayload::Component {
                owner_entity_id: 20,
                component_id: 200,
                kind: ComponentKind::BoxMesh,
            },
            source_slot_entity_id: None,
        })
    );
    assert!(ctrl.is_holding_ref());

    // 2) Switch to Entity 10 via Hierarchy Primary click while keeping HeldRefGrab.
    let target_vis_idx = match ctrl
        .state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 10)
    {
        Some(idx) => idx as u32,
        None => panic!("entity 10 missing from hierarchy"),
    };
    let pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
    let (consumed_sel, act_sel) = ctrl.state.handle_click_with_held_ref(
        encode_hierarchy_binding(target_vis_idx),
        &frame,
        &pending,
        &epoch,
        ctrl.held_ref(),
    );
    assert!(consumed_sel && act_sel.is_none());
    assert_eq!(ctrl.state.selected_entity_id, Some(10));
    assert!(ctrl.is_holding_ref(), "Hierarchy click must keep held_ref");

    // 3) Apply same held BoxMesh(200) to two compatible fields in sequence (Logic.TargetComp & MeshRenderer.Mesh).
    let logic_src_fi =
        s905_field_index(ComponentKind::Logic, edit_field_id::LOGIC_SOURCE_COMPONENT);
    let logic_dst_fi =
        s905_field_index(ComponentKind::Logic, edit_field_id::LOGIC_TARGET_COMPONENT);
    let logic_ent_fi = s905_field_index(ComponentKind::Logic, edit_field_id::LOGIC_TARGET_ENTITY);
    let mr_mesh_fi = s905_field_index(
        ComponentKind::MeshRenderer,
        edit_field_id::MESH_RENDERER_MESH,
    );
    let mr_mat_fi = s905_field_index(
        ComponentKind::MeshRenderer,
        edit_field_id::MESH_RENDERER_MATERIAL,
    );

    let act1 = ctrl.try_apply_held_ref_at_binding(
        comp_field_binding(0, logic_dst_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
    );
    assert_eq!(
        act1,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: edit_field_id::LOGIC_TARGET_COMPONENT,
            value: PropValue::ComponentRef(200),
        })
    );
    assert!(ctrl.is_holding_ref(), "apply must not release held_ref");

    let act2 = ctrl.try_apply_held_ref_at_binding(
        comp_field_binding(1, mr_mesh_fi, COMP_FIELD_SUB_PRIMARY),
        &frame,
    );
    assert_eq!(
        act2,
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 101,
            field_id: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(200),
        })
    );

    // 4) Fail-closed checks while holding BoxMesh(200):
    // - Component -> EntityRef (strict type mismatch)
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(0, logic_ent_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None
    );
    // - ComponentRole mismatch (BoxMesh -> MeshRenderer.Material)
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(1, mr_mat_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None
    );

    // 5) Releasing held_ref never emits an action, and subsequent Primary click does not apply.
    assert!(ctrl.release_held_ref());
    assert!(!ctrl.is_holding_ref());
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(0, logic_src_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None
    );

    // 6) Grab Entity 20 from Hierarchy row: applies to EntityRef, rejects ComponentRef.
    let assets_vis_idx = match ctrl
        .state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 20)
    {
        Some(idx) => idx as u32,
        None => panic!("entity 20 missing from hierarchy"),
    };
    let grabbed_ent =
        ctrl.try_begin_ref_grab_at_binding(encode_hierarchy_binding(assets_vis_idx), &frame);
    assert_eq!(
        grabbed_ent,
        Some(HeldRefGrab {
            payload: GrabbedRefPayload::Entity { entity_id: 20 },
            source_slot_entity_id: None,
        })
    );
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(0, logic_ent_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        Some(InspectorAction::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: edit_field_id::LOGIC_TARGET_ENTITY,
            value: PropValue::EntityRef(20),
        })
    );
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(1, mr_mesh_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None,
        "Entity payload must fail closed on ComponentRef field"
    );

    // 7) Disabled role-constrained component, detached component, non-live entity, and read_only fail closed.
    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 202,
            kind: ComponentKind::BoxMesh,
        },
        source_slot_entity_id: None,
    });
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(1, mr_mesh_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None,
        "disabled BoxMesh must fail closed for role-constrained MeshRenderer.Mesh"
    );
    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 30,
            component_id: 300,
            kind: ComponentKind::Light,
        },
        source_slot_entity_id: None,
    });
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(0, logic_dst_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None,
        "detached component must fail closed"
    );
    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 40 },
        source_slot_entity_id: None,
    });
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(0, logic_ent_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None,
        "non-live (trashed) entity must fail closed"
    );
    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 20 },
        source_slot_entity_id: None,
    });
    ctrl.state.read_only = true;
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(
            comp_field_binding(0, logic_ent_fi, COMP_FIELD_SUB_PRIMARY),
            &frame,
        ),
        None,
        "read_only panel must fail closed on ref apply"
    );
    assert_eq!(
        ctrl.try_begin_ref_grab_at_binding(encode_hierarchy_binding(assets_vis_idx), &frame),
        None,
        "read_only panel must fail closed on ref grab begin"
    );

    // 7) Canvas-driven BoxCollider fields on Entity 50 fail closed on ref apply (s-884 + s-905).
    ctrl.state.read_only = false;
    ctrl.state.select_entity(50, &epoch);
    assert!(
        alchemy_shared_sim::is_box_collider_field_driven(
            frame.scene.as_ref(),
            501,
            edit_field_id::BOX_COLLIDER_SIZE,
        ),
        "BoxCollider(501).Size must be driven by Canvas(500)"
    );
    let col_size_fi =
        s905_field_index(ComponentKind::BoxCollider, edit_field_id::BOX_COLLIDER_SIZE);
    let driven_binding = comp_field_binding(1, col_size_fi, COMP_FIELD_SUB_PRIMARY);
    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 200,
            kind: ComponentKind::BoxMesh,
        },
        source_slot_entity_id: None,
    });
    assert_eq!(
        ctrl.try_apply_held_ref_at_binding(driven_binding, &frame),
        None,
        "Canvas-driven BoxCollider field must fail closed on try_apply_held_ref_at_binding"
    );
    let pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
    let (_, driven_action) = ctrl.state.handle_click_with_held_ref(
        driven_binding,
        &frame,
        &pending,
        &epoch,
        ctrl.held_ref(),
    );
    assert_eq!(
        driven_action, None,
        "Canvas-driven BoxCollider field must fail closed on handle_click_with_held_ref"
    );
}

#[test]
fn s905_controller_visual_feedback_highlights_compatible_and_shows_local_chip() {
    use crate::spatial_lens::binding::{
        comp_field_binding, comp_header_binding, COMP_FIELD_SUB_PRIMARY, COMP_HEADER_COLLAPSE,
    };
    use crate::spatial_lens::extract::pack_personal_lens_with_frame_tier2_with_held_ref;
    use crate::spatial_lens::frame_view::FrameViewPair;
    use crate::spatial_lens::glass::{ACCENT, FIELD_IDLE, ROW_SELECT, SHELL_BORDER};
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::ComponentKind;

    let (scene, epoch) = s905_build_test_scene();
    let frame = FrameViewPair::new(None, scene);
    let pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.select_entity(20, &epoch);
    let held =
        ctrl.try_begin_ref_grab_at_binding(comp_header_binding(0, COMP_HEADER_COLLAPSE), &frame);
    assert!(held.is_some());
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::RefGrab);

    // Inspect Entity 15 (MeshRenderer) while holding BoxMesh(200).
    ctrl.state.select_entity(15, &epoch);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    let held_copy = ctrl.held_ref();
    pack_personal_lens_with_frame_tier2_with_held_ref(
        &mut ctrl.state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
        None,
        held_copy,
    );

    // Local held-ID chip emits a DirectNumber primitive carrying component_id=200.
    let expected_num = crate::spatial_lens::prim::pack_direct_number(200.0, 0);
    let has_chip_num = prims.iter().any(|p| {
        let kind = (p.panel_and_kind >> 16) & 0xff;
        kind == UiPrimKind::DirectNumber as u32 && p.binding_id == 0 && p.payload == expected_num
    });
    assert!(
        has_chip_num,
        "title bar must render local held-ref chip with DirectNumber 200"
    );

    // MeshRenderer.Mesh (compatible Mesh role) is highlighted with ROW_SELECT + ACCENT border;
    // MeshRenderer.Material (incompatible Material role) is de-emphasized with FIELD_IDLE + SHELL_BORDER.
    let mr_mesh_fi = s905_field_index(
        ComponentKind::MeshRenderer,
        edit_field_id::MESH_RENDERER_MESH,
    );
    let mr_mat_fi = s905_field_index(
        ComponentKind::MeshRenderer,
        edit_field_id::MESH_RENDERER_MATERIAL,
    );
    let compat_b = comp_field_binding(0, mr_mesh_fi, COMP_FIELD_SUB_PRIMARY);
    let incompat_b = comp_field_binding(0, mr_mat_fi, COMP_FIELD_SUB_PRIMARY);

    let compat_prim = match prims.iter().find(|p| p.binding_id == compat_b) {
        Some(p) => p,
        None => panic!("compatible MeshRenderer.Mesh rect missing"),
    };
    assert_eq!(compat_prim.color_rgba, ROW_SELECT.packed());
    assert_eq!(compat_prim.border_rgba, ACCENT.packed());

    let incompat_prim = match prims.iter().find(|p| p.binding_id == incompat_b) {
        Some(p) => p,
        None => panic!("incompatible MeshRenderer.Material rect missing"),
    };
    assert_eq!(incompat_prim.color_rgba, FIELD_IDLE.packed());
    assert_eq!(incompat_prim.border_rgba, SHELL_BORDER.packed());
}

#[test]
fn s905_controller_cross_panel_grab_apply_and_margin_fallback() {
    use crate::spatial_lens::binding::{
        comp_field_binding, comp_header_binding, COMP_FIELD_SUB_PRIMARY, COMP_HEADER_COLLAPSE,
    };
    use crate::spatial_lens::extract::{GrabbedRefPayload, InspectorAction, SpatialLensState};
    use crate::spatial_lens::frame_view::FrameViewPair;
    use crate::spatial_lens::laser::InteractionLaserConfig;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let (scene, _epoch) = s905_build_test_scene();
    let shared = crate::scene::SharedState::new_for_test();
    let frame = FrameViewPair::new(None, scene);

    let mut ctrl = SpatialLensController::new();
    // Panel A (active, panel_index=0) at x = -1.2 inspecting Entity 20 (Assets: BoxMesh 200).
    ctrl.state.visible = true;
    ctrl.state.shared_slot_entity_id = Some(901);
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.selected_entity_id = Some(20);
    ctrl.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(-1.2, 1.4, -1.5));

    // Panel B (extra, panel_index=1) at x = +1.2 inspecting Entity 15 (MeshRenderer 150).
    let mut panel_b = SpatialLensState::default();
    panel_b.visible = true;
    panel_b.shared_slot_entity_id = Some(902);
    panel_b.hierarchy_root_open = true;
    panel_b.selected_entity_id = Some(15);
    panel_b.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(1.2, 1.4, -1.5));
    ctrl.extra_slots.push(panel_b);

    ctrl.pack_all_panels(&shared, &frame, None);
    assert_eq!(ctrl.headers.len(), 2);

    // 1) Ray hitting Panel A's top-left margin (binding_id == 0) returns None -> allows panel Grab.
    let panel_a_hdr = ctrl.headers[0];
    let margin_prim = GpuUiPrim {
        rect: [4.0, 4.0, 2.0, 2.0],
        ..Default::default()
    };
    let margin_ray = s905_ray_to_prim_center(&panel_a_hdr, &margin_prim);
    assert_eq!(
        ctrl.try_begin_ref_grab_for_ray(margin_ray, &frame),
        None,
        "panel margin must not start ref grab (must fall through to panel Grab)"
    );

    // 2) Ray hitting Panel A's BoxMesh(200) component header starts HeldRefGrab.
    let hdr_binding = comp_header_binding(0, COMP_HEADER_COLLAPSE);
    let a_start = panel_a_hdr.prim_start_index as usize;
    let a_end = a_start + panel_a_hdr.prim_count as usize;
    let box_hdr_prim = match ctrl.prims[a_start..a_end]
        .iter()
        .find(|p| p.binding_id == hdr_binding)
    {
        Some(p) => *p,
        None => panic!("Panel A BoxMesh header prim missing"),
    };
    let grab_ray = s905_ray_to_prim_center(&panel_a_hdr, &box_hdr_prim);
    let held = match ctrl.try_begin_ref_grab_for_ray(grab_ray, &frame) {
        Some(h) => h,
        None => panic!("expected ref grab on Panel A BoxMesh header"),
    };
    assert_eq!(
        held.payload,
        GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 200,
            kind: ComponentKind::BoxMesh,
        }
    );
    assert_eq!(held.source_slot_entity_id, Some(901));

    // 3) Point ray at Panel B's MeshRenderer.Mesh field and Primary click via tick_without_slot_sync.
    let panel_b_hdr = ctrl.headers[1];
    let mr_mesh_fi = s905_field_index(
        ComponentKind::MeshRenderer,
        edit_field_id::MESH_RENDERER_MESH,
    );
    let dst_binding = comp_field_binding(0, mr_mesh_fi, COMP_FIELD_SUB_PRIMARY);
    let b_start = panel_b_hdr.prim_start_index as usize;
    let b_end = b_start + panel_b_hdr.prim_count as usize;
    let dst_prim = match ctrl.prims[b_start..b_end]
        .iter()
        .find(|p| p.binding_id == dst_binding)
    {
        Some(p) => *p,
        None => panic!("Panel B MeshRenderer.Mesh prim missing"),
    };
    let apply_ray = s905_ray_to_prim_center(&panel_b_hdr, &dst_prim);
    let laser_cfg = InteractionLaserConfig::default();
    let cmds = ctrl.tick_without_slot_sync(
        SpatialLensPointerInput {
            eye_pos: apply_ray.origin,
            ray: Some(apply_ray),
            ray_already_smoothed: true,
            primary_down: true,
            trigger_analog: 1.0,
            active_grab_entity: None,
        },
        &shared,
        &frame,
        &laser_cfg,
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SpatialLensCommand::Action(InspectorAction::SetComponentField {
                entity_id: 15,
                component_id: 150,
                field_id,
                value: PropValue::ComponentRef(200),
            }) if *field_id == edit_field_id::MESH_RENDERER_MESH
        )),
        "expected cross-panel SetComponentField(200), got {cmds:?}"
    );
    assert!(
        ctrl.is_holding_ref(),
        "cross-panel Primary apply must keep held_ref active until Grab release"
    );
}
