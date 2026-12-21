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

fn s906_build_hierarchy_scene() -> (
    std::sync::Arc<alchemy_shared_sim::SceneStore>,
    crate::sync::epoch_view::EpochViewState,
) {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut store = SceneStore::new();
    // Root children: 10 (parent of 11 -> 12 -> 13) and 20 (sibling root).
    for (idx, (node, parent)) in [
        (10u32, None),
        (11, Some(10)),
        (12, Some(11)),
        (13, Some(12)),
        (20, None),
        (30, None),
    ]
    .into_iter()
    .enumerate()
    {
        let _ = store.apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp {
                lamport: (idx + 1) as u64,
                actor_id: 1,
            },
            node,
            parent,
        });
    }
    // Attach BoxMesh(200) on Entity 20 and MeshRenderer(201) on Entity 20 for isolation tests.
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp {
            lamport: 20,
            actor_id: 1,
        },
        owner: 20,
        component_id: 200,
        kind: ComponentKind::BoxMesh,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp {
            lamport: 21,
            actor_id: 1,
        },
        owner: 20,
        component_id: 201,
        kind: ComponentKind::MeshRenderer,
    });
    // Trash Entity 30 so it exists in store but is non-live.
    let _ = store.apply_sparse(CrdtOp::MoveNode {
        ts: OpTimestamp {
            lamport: 22,
            actor_id: 1,
        },
        node: 30,
        new_parent: Some(alchemy_shared_sim::TRASH_ENTITY_ID),
    });

    (
        std::sync::Arc::new(store),
        crate::sync::epoch_view::EpochViewState::new(),
    )
}

#[test]
fn s906_drop_reparent_valid_target_and_root() {
    use crate::spatial_lens::binding::encode_hierarchy_binding;
    use crate::spatial_lens::extract::{
        GrabbedRefPayload, InspectorAction, INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::frame_view::FrameViewPair;

    let (scene, _epoch) = s906_build_hierarchy_scene();
    let shared = crate::scene::SharedState::new_for_test();
    let frame = FrameViewPair::new(None, scene);

    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.4, -1.5));
    ctrl.pack_all_panels(&shared, &frame, None);

    let vis_idx_of = |ctrl: &mut SpatialLensController, eid: u32| -> u32 {
        match ctrl
            .state
            .ensure_hierarchy_cache(&frame)
            .iter()
            .position(|r| r.entity_id == eid)
        {
            Some(i) => i as u32,
            None => panic!("entity {eid} missing in hierarchy cache"),
        }
    };

    // 1) Grab Entity 11 (child of 10) and drop onto Entity 20 -> ReparentNode(11 -> 20).
    let idx_11 = vis_idx_of(&mut ctrl, 11);
    let idx_20 = vis_idx_of(&mut ctrl, 20);
    let grabbed_11 = ctrl.try_begin_ref_grab_at_binding(encode_hierarchy_binding(idx_11), &frame);
    assert_eq!(
        grabbed_11.map(|h| h.payload),
        Some(GrabbedRefPayload::Entity { entity_id: 11 })
    );
    ctrl.pack_all_panels(&shared, &frame, None);
    let hdr = ctrl.headers[0];
    let b_20 = encode_hierarchy_binding(idx_20);
    let prim_20 = match ctrl.prims.iter().find(|p| p.binding_id == b_20) {
        Some(p) => *p,
        None => panic!("hierarchy row 20 prim missing"),
    };
    let ray_20 = s905_ray_to_prim_center(&hdr, &prim_20);
    let cmd_20 = ctrl.release_held_ref_for_ray(Some(ray_20), &frame);
    assert!(
        matches!(
            cmd_20,
            Some(SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 20,
            }))
        ),
        "expected ReparentNode(11 -> 20), got {cmd_20:?}"
    );
    assert!(
        !ctrl.is_holding_ref(),
        "release_held_ref_for_ray must clear held_ref"
    );

    // 2) Grab Entity 11 (child of 10) and drop onto `* Root` -> ReparentNode(11 -> 0).
    assert!(ctrl
        .try_begin_ref_grab_at_binding(encode_hierarchy_binding(idx_11), &frame)
        .is_some());
    ctrl.pack_all_panels(&shared, &frame, None);
    let hdr = ctrl.headers[0];
    let prim_root = match ctrl
        .prims
        .iter()
        .find(|p| p.binding_id == INSPECT_ACTION_REPARENT_ROOT)
    {
        Some(p) => *p,
        None => panic!("* Root drop prim missing while holding child entity"),
    };
    let ray_root = s905_ray_to_prim_center(&hdr, &prim_root);
    let cmd_root = ctrl.release_held_ref_for_ray(Some(ray_root), &frame);
    assert!(
        matches!(
            cmd_root,
            Some(SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 0,
            }))
        ),
        "expected ReparentNode(11 -> 0), got {cmd_root:?}"
    );
    assert!(!ctrl.is_holding_ref());
}

#[test]
fn s906_drop_reparent_fail_closed_invalid_targets() {
    use crate::spatial_lens::binding::encode_hierarchy_binding;
    use crate::spatial_lens::extract::{
        GrabbedRefPayload, HeldRefGrab, INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::frame_view::FrameViewPair;

    let (scene, _epoch) = s906_build_hierarchy_scene();
    let frame = FrameViewPair::new(None, scene);

    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.hierarchy_root_open = true;

    let vis_idx_of = |ctrl: &mut SpatialLensController, eid: u32| -> u32 {
        match ctrl
            .state
            .ensure_hierarchy_cache(&frame)
            .iter()
            .position(|r| r.entity_id == eid)
        {
            Some(i) => i as u32,
            None => panic!("entity {eid} missing in hierarchy cache"),
        }
    };
    let idx_10 = vis_idx_of(&mut ctrl, 10);
    let idx_11 = vis_idx_of(&mut ctrl, 11);
    let idx_12 = vis_idx_of(&mut ctrl, 12);
    let idx_13 = vis_idx_of(&mut ctrl, 13);
    let idx_20 = vis_idx_of(&mut ctrl, 20);

    let held_10 = HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 10 },
        source_slot_entity_id: None,
    };
    let held_11 = HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 11 },
        source_slot_entity_id: None,
    };

    // Self-drop (10 -> 10) rejected.
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(encode_hierarchy_binding(idx_10), held_10, &frame),
        None
    );
    // Direct child drop (10 -> 11) rejected (cycle).
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(encode_hierarchy_binding(idx_11), held_10, &frame),
        None
    );
    // 2-level and 3-level deep descendant drops (10 -> 12, 10 -> 13) rejected (cycle).
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(encode_hierarchy_binding(idx_12), held_10, &frame),
        None
    );
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(encode_hierarchy_binding(idx_13), held_10, &frame),
        None
    );
    // Current parent no-op: child 11 -> parent 10 rejected, and root child 10 -> * Root rejected.
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(encode_hierarchy_binding(idx_10), held_11, &frame),
        None
    );
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(INSPECT_ACTION_REPARENT_ROOT, held_10, &frame),
        None
    );
    // Non-live source (trashed entity 30 / unknown 999) rejected.
    let held_dead = HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 30 },
        source_slot_entity_id: None,
    };
    assert_eq!(
        ctrl.state.try_drop_reparent_at_binding(
            encode_hierarchy_binding(idx_20),
            held_dead,
            &frame
        ),
        None
    );
    assert!(!GrabbedRefPayload::Entity { entity_id: 999 }.can_reparent_to(&frame.scene, 20));
    // Non-live target (trashed entity 30 / unknown 999) rejected.
    assert!(!held_11.payload.can_reparent_to(&frame.scene, 30));
    assert!(!held_11.payload.can_reparent_to(&frame.scene, 999));

    // Read-only panel rejects otherwise valid drop (11 -> 20 and 11 -> * Root).
    ctrl.state.read_only = true;
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(encode_hierarchy_binding(idx_20), held_11, &frame),
        None
    );
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(INSPECT_ACTION_REPARENT_ROOT, held_11, &frame),
        None
    );
}

#[test]
fn s906_drop_reparent_operation_isolation() {
    use crate::spatial_lens::binding::{
        comp_field_binding, encode_hierarchy_binding, COMP_FIELD_SUB_PRIMARY,
    };
    use crate::spatial_lens::extract::{
        GrabbedRefPayload, HeldRefGrab, INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::frame_view::FrameViewPair;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::ComponentKind;

    let (scene, _epoch) = s906_build_hierarchy_scene();
    let shared = crate::scene::SharedState::new_for_test();
    let frame = FrameViewPair::new(None, scene);

    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.selected_entity_id = Some(20);
    ctrl.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.4, -1.5));
    ctrl.pack_all_panels(&shared, &frame, None);

    let idx_11 = match ctrl
        .state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 11)
    {
        Some(i) => i as u32,
        None => panic!("entity 11 missing"),
    };

    // 1) Releasing a held Component over a Hierarchy row or * Root never emits ReparentNode.
    let held_comp = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 200,
            kind: ComponentKind::BoxMesh,
        },
        source_slot_entity_id: None,
    };
    assert_eq!(
        ctrl.state.try_drop_reparent_at_binding(
            encode_hierarchy_binding(idx_11),
            held_comp,
            &frame
        ),
        None
    );
    assert_eq!(
        ctrl.state
            .try_drop_reparent_at_binding(INSPECT_ACTION_REPARENT_ROOT, held_comp, &frame),
        None
    );

    // 2) Releasing over a compatible reference field emits neither SetComponentField nor ReparentNode.
    let mr_mesh_fi = s905_field_index(
        ComponentKind::MeshRenderer,
        edit_field_id::MESH_RENDERER_MESH,
    );
    let ref_field_b = comp_field_binding(1, mr_mesh_fi, COMP_FIELD_SUB_PRIMARY);
    let hdr = ctrl.headers[0];
    let ref_field_prim = match ctrl.prims.iter().find(|p| p.binding_id == ref_field_b) {
        Some(p) => *p,
        None => panic!("MeshRenderer.Mesh prim missing"),
    };
    let ray_ref_field = s905_ray_to_prim_center(&hdr, &ref_field_prim);
    ctrl.held_ref = Some(held_comp);
    assert!(
        ctrl.release_held_ref_for_ray(Some(ray_ref_field), &frame)
            .is_none(),
        "releasing Component over reference field must not apply reference or reparent"
    );
    assert!(!ctrl.is_holding_ref());

    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 11 },
        source_slot_entity_id: None,
    });
    assert!(
        ctrl.release_held_ref_for_ray(Some(ray_ref_field), &frame)
            .is_none(),
        "releasing Entity over reference field must not apply reference or reparent"
    );
    assert!(!ctrl.is_holding_ref());

    // 3) Releasing in open space outside the panel only clears held_ref.
    ctrl.held_ref = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 11 },
        source_slot_entity_id: None,
    });
    let miss_ray = crate::world_hit::Ray {
        origin: glam::Vec3::new(0.0, 1.4, 0.0),
        dir: glam::Vec3::Y,
    };
    assert!(ctrl
        .release_held_ref_for_ray(Some(miss_ray), &frame)
        .is_none());
    assert!(!ctrl.is_holding_ref());
}

#[test]
fn s906_drop_reparent_cross_panel_a_to_b() {
    use crate::spatial_lens::binding::encode_hierarchy_binding;
    use crate::spatial_lens::extract::{
        GrabbedRefPayload, InspectorAction, SpatialLensState, INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::frame_view::FrameViewPair;

    let (scene, _epoch) = s906_build_hierarchy_scene();
    let shared = crate::scene::SharedState::new_for_test();
    let frame = FrameViewPair::new(None, scene);

    let mut ctrl = SpatialLensController::new();
    // Panel A (active, panel_index=0) at x = -1.2.
    ctrl.state.visible = true;
    ctrl.state.shared_slot_entity_id = Some(901);
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(-1.2, 1.4, -1.5));

    // Panel B (extra, panel_index=1) at x = +1.2.
    let mut panel_b = SpatialLensState::default();
    panel_b.visible = true;
    panel_b.shared_slot_entity_id = Some(902);
    panel_b.hierarchy_root_open = true;
    panel_b.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(1.2, 1.4, -1.5));
    ctrl.extra_slots.push(panel_b);

    ctrl.pack_all_panels(&shared, &frame, None);
    assert_eq!(ctrl.headers.len(), 2);

    let idx_11 = match ctrl
        .state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 11)
    {
        Some(i) => i as u32,
        None => panic!("entity 11 missing on Panel A"),
    };
    let idx_20 = match ctrl.extra_slots[0]
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 20)
    {
        Some(i) => i as u32,
        None => panic!("entity 20 missing on Panel B"),
    };

    // Grab Entity 11 from Panel A via ray.
    let hdr_a = ctrl.headers[0];
    let a_start = hdr_a.prim_start_index as usize;
    let a_end = a_start + hdr_a.prim_count as usize;
    let b_11 = encode_hierarchy_binding(idx_11);
    let prim_a_11 = match ctrl.prims[a_start..a_end]
        .iter()
        .find(|p| p.binding_id == b_11)
    {
        Some(p) => *p,
        None => panic!("Panel A row 11 missing"),
    };
    let grabbed =
        ctrl.try_begin_ref_grab_for_ray(s905_ray_to_prim_center(&hdr_a, &prim_a_11), &frame);
    assert_eq!(
        grabbed.map(|h| (h.payload, h.source_slot_entity_id)),
        Some((GrabbedRefPayload::Entity { entity_id: 11 }, Some(901)))
    );

    // Drop onto Panel B's Entity 20 row -> emits ReparentNode(11 -> 20).
    ctrl.pack_all_panels(&shared, &frame, None);
    let hdr_b = ctrl.headers[1];
    let b_start = hdr_b.prim_start_index as usize;
    let b_end = b_start + hdr_b.prim_count as usize;
    let b_20 = encode_hierarchy_binding(idx_20);
    let prim_b_20 = match ctrl.prims[b_start..b_end]
        .iter()
        .find(|p| p.binding_id == b_20)
    {
        Some(p) => *p,
        None => panic!("Panel B row 20 missing"),
    };
    let cmd =
        ctrl.release_held_ref_for_ray(Some(s905_ray_to_prim_center(&hdr_b, &prim_b_20)), &frame);
    assert!(
        matches!(
            cmd,
            Some(SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 20,
            }))
        ),
        "expected cross-panel ReparentNode(11 -> 20), got {cmd:?}"
    );
    assert!(!ctrl.is_holding_ref());

    // Grab Entity 11 from Panel A again and drop onto Panel B's `* Root` -> ReparentNode(11 -> 0).
    assert!(ctrl
        .try_begin_ref_grab_for_ray(s905_ray_to_prim_center(&hdr_a, &prim_a_11), &frame)
        .is_some());
    ctrl.pack_all_panels(&shared, &frame, None);
    let hdr_b = ctrl.headers[1];
    let b_start = hdr_b.prim_start_index as usize;
    let b_end = b_start + hdr_b.prim_count as usize;
    let prim_b_root = match ctrl.prims[b_start..b_end]
        .iter()
        .find(|p| p.binding_id == INSPECT_ACTION_REPARENT_ROOT)
    {
        Some(p) => *p,
        None => panic!("Panel B * Root prim missing"),
    };
    let cmd_root =
        ctrl.release_held_ref_for_ray(Some(s905_ray_to_prim_center(&hdr_b, &prim_b_root)), &frame);
    assert!(
        matches!(
            cmd_root,
            Some(SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 0,
            }))
        ),
        "expected cross-panel ReparentNode(11 -> 0), got {cmd_root:?}"
    );
}

#[test]
fn s906_drop_reparent_hover_highlight_primitives() {
    use crate::spatial_lens::binding::encode_hierarchy_binding;
    use crate::spatial_lens::extract::{
        pack_personal_lens_with_frame_tier2_with_held_ref, GrabbedRefPayload, HeldRefGrab,
        INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::frame_view::FrameViewPair;
    use crate::spatial_lens::glass::{ACCENT, CONTROL_HOT, CONTROL_IDLE, SHELL_BORDER};
    use crate::spatial_lens::prim::{unpack_kind, UiPrimKind};

    let (scene, epoch) = s906_build_hierarchy_scene();
    let frame = FrameViewPair::new(None, scene);
    let pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();

    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.hierarchy_root_open = true;

    let vis_idx_of = |ctrl: &mut SpatialLensController, eid: u32| -> u32 {
        match ctrl
            .state
            .ensure_hierarchy_cache(&frame)
            .iter()
            .position(|r| r.entity_id == eid)
        {
            Some(i) => i as u32,
            None => panic!("entity {eid} missing in hierarchy cache"),
        }
    };
    let b_10 = encode_hierarchy_binding(vis_idx_of(&mut ctrl, 10));
    let b_11 = encode_hierarchy_binding(vis_idx_of(&mut ctrl, 11));
    let b_12 = encode_hierarchy_binding(vis_idx_of(&mut ctrl, 12));
    let b_20 = encode_hierarchy_binding(vis_idx_of(&mut ctrl, 20));

    let held_11 = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 11 },
        source_slot_entity_id: None,
    });
    let mut headers = Vec::new();
    let mut prims = Vec::new();

    // 1) Hover valid target row 20 while holding Entity 11 -> CONTROL_HOT + ACCENT border.
    ctrl.state.hovered_binding = b_20;
    pack_personal_lens_with_frame_tier2_with_held_ref(
        &mut ctrl.state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
        None,
        held_11,
    );
    let prim_20 = match prims
        .iter()
        .find(|p| p.binding_id == b_20 && unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox)
    {
        Some(p) => *p,
        None => panic!("row 20 rect missing"),
    };
    assert_eq!(prim_20.color_rgba, CONTROL_HOT.packed());
    assert_eq!(prim_20.border_rgba, ACCENT.packed());

    // 2) Hover invalid targets (self=11, descendant=12, current parent=10) -> NO valid highlight.
    for invalid_b in [b_11, b_12, b_10] {
        ctrl.state.hovered_binding = invalid_b;
        pack_personal_lens_with_frame_tier2_with_held_ref(
            &mut ctrl.state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
            None,
            held_11,
        );
        let prim = match prims.iter().find(|p| {
            p.binding_id == invalid_b && unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox
        }) {
            Some(p) => *p,
            None => panic!("invalid target rect missing for binding {invalid_b}"),
        };
        assert_eq!(prim.color_rgba, CONTROL_IDLE.packed());
        assert_eq!(prim.border_rgba, SHELL_BORDER.packed());
    }

    // 3) Hover `* Root` while holding child Entity 11 (valid) -> CONTROL_HOT + ACCENT border.
    ctrl.state.hovered_binding = INSPECT_ACTION_REPARENT_ROOT;
    pack_personal_lens_with_frame_tier2_with_held_ref(
        &mut ctrl.state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
        None,
        held_11,
    );
    let root_rect = match prims.iter().find(|p| {
        p.binding_id == INSPECT_ACTION_REPARENT_ROOT
            && unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox
    }) {
        Some(p) => *p,
        None => panic!("* Root valid drop rect missing"),
    };
    assert_eq!(root_rect.color_rgba, CONTROL_HOT.packed());
    assert_eq!(root_rect.border_rgba, ACCENT.packed());

    // 4) Hover `* Root` while holding root child Entity 10 (invalid no-op) -> no valid highlight rect.
    let held_10 = Some(HeldRefGrab {
        payload: GrabbedRefPayload::Entity { entity_id: 10 },
        source_slot_entity_id: None,
    });
    pack_personal_lens_with_frame_tier2_with_held_ref(
        &mut ctrl.state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
        None,
        held_10,
    );
    assert!(
        !prims.iter().any(|p| {
            p.binding_id == INSPECT_ACTION_REPARENT_ROOT
                && unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox
                && p.border_rgba == ACCENT.packed()
        }),
        "* Root must not show valid drop highlight for an entity already at root"
    );

    // 5) Read-only panel suppresses drop highlight even for valid target 20.
    ctrl.state.read_only = true;
    ctrl.state.hovered_binding = b_20;
    pack_personal_lens_with_frame_tier2_with_held_ref(
        &mut ctrl.state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
        None,
        held_11,
    );
    let prim_20_ro = match prims
        .iter()
        .find(|p| p.binding_id == b_20 && unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox)
    {
        Some(p) => *p,
        None => panic!("row 20 rect missing in read_only"),
    };
    assert_eq!(prim_20_ro.border_rgba, SHELL_BORDER.packed());
}
