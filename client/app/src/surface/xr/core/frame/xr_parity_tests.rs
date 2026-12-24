//! XR parity tests for Formula / Shader two-phase Apply and catalog thumbnail atlas wiring (s-1113).

use std::sync::Arc;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, edit_reject, DuplicateComponentMapping, DuplicateEntityMapping, EditCommit,
    EditOp, EditSpawnPrefab,
};
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, FORMULA_ROOT_SCHEMA_VERSION_V1,
    SHADER_ROOT_SCHEMA_VERSION_V1,
};

use super::super::XrFrameCore;
use crate::api::assets_fetch::THUMBNAIL_TILE_RGBA_BYTES;
use crate::prefs::operator::Endpoints;
use crate::scene::SharedState;
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, XrTextApplyKind, XrTextApplyPayload,
    XrTextApplyPublishResult,
};
use crate::system_ui::catalog_thumbnails::ThumbnailFetchOutcome;
use crate::system_ui::{
    DashTab, MainHubTab, OnboardingShell, WorldsCatalogRow, WorldsCatalogState,
};

fn make_root_store(
    root: u32,
    cid: u64,
    kind: ComponentKind,
    schema_key: u32,
    schema_ver: u32,
) -> SceneStore {
    let mut store = SceneStore::default();
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(2, 1),
        node: root,
        parent: None,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: cid,
        owner: root,
        kind,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(4, 1),
        component_id: cid,
        prop_key: schema_key,
        value: PropValue::U32(schema_ver),
    });
    store
}

fn make_formula_root_store() -> SceneStore {
    make_root_store(
        10,
        100,
        ComponentKind::FormulaRoot,
        edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
        FORMULA_ROOT_SCHEMA_VERSION_V1,
    )
}

fn make_shader_root_store() -> SceneStore {
    make_root_store(
        20,
        200,
        ComponentKind::ShaderRoot,
        edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
        SHADER_ROOT_SCHEMA_VERSION_V1,
    )
}

fn apply_formula(core: &mut XrFrameCore, frame: &FrameViewPair, shared: &SharedState, root: u32) {
    core.route_xr_lens_commands(
        vec![SpatialLensCommand::Action(
            InspectorAction::ApplyFormulaText {
                root_entity_id: root,
            },
        )],
        frame,
        shared,
    );
}

fn take_lens_commands(shared: &SharedState) -> Vec<SpatialLensCommand> {
    match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    }
}

fn push_publish_ok(
    shared: &SharedState,
    request_id: u64,
    kind: XrTextApplyKind,
    phase_b: bool,
    op_id: u64,
) {
    if let Ok(mut q) = shared.xr_text_apply_publish_results.lock() {
        q.push(XrTextApplyPublishResult {
            request_id,
            kind,
            phase_b,
            result: Ok(op_id),
        });
    }
}

fn push_commit(shared: &SharedState, commit: EditCommit) {
    if let Ok(mut q) = shared.xr_formula_apply_commits.lock() {
        q.push(commit);
    }
}

fn make_phase_a_commit(
    op_id: u64,
    spawn: &EditSpawnPrefab,
    base_eid: u32,
    base_cid: u64,
) -> EditCommit {
    let entity_remap = spawn
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| DuplicateEntityMapping {
            old_entity_id: n.local_entity_id,
            new_entity_id: base_eid + i as u32,
        })
        .collect();
    let component_remap = spawn
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| DuplicateComponentMapping {
            old_component_id: c.local_component_id,
            new_component_id: base_cid + i as u64,
        })
        .collect();
    EditCommit {
        op_id,
        accepted: true,
        reject_reason: edit_reject::NONE,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(EditSpawnPrefab {
                entity_remap,
                component_remap,
                ..Default::default()
            })),
        }],
        ..Default::default()
    }
}

#[test]
fn s1113_xr_formula_two_phase_apply_completes_and_reconciles_controller_state() {
    let shared = SharedState::new_for_test();
    shared.presentation.set_vr_active(true);
    let store = Arc::new(make_formula_root_store());
    let frame = FrameViewPair::new(None, Arc::clone(&store));

    let mut core = XrFrameCore::new_for_test(&shared);
    core.lens.state.visible = true;
    core.lens.state.read_only = false;
    core.lens
        .state
        .formula_text
        .sync_from_scene(&store, Some(10));
    core.lens.state.formula_text.begin_edit(false);
    core.lens.state.formula_text.set_buffer(
        "var a: f32 = 1.0;\nvar b: f32 = 0.5;\nlet out: f32 = a + b;\n",
        false,
    );

    apply_formula(&mut core, &frame, &shared, 10);

    let cmds = take_lens_commands(&shared);
    assert_eq!(cmds.len(), 1);
    let (req_a, phase_a_spawn) = match &cmds[0] {
        SpatialLensCommand::PublishXrTextApply {
            request_id,
            kind: XrTextApplyKind::Formula,
            phase_b: false,
            payload: XrTextApplyPayload::PhaseASpawnPrefab(spawn),
        } => (*request_id, spawn.clone()),
        other => panic!("expected Formula Phase A SpawnPrefab command, got {other:?}"),
    };
    assert!(!phase_a_spawn.nodes.is_empty());

    // Duplicate Apply while Phase A publish is pending must be suppressed.
    apply_formula(&mut core, &frame, &shared, 10);
    assert!(take_lens_commands(&shared).is_empty());

    push_publish_ok(&shared, req_a, XrTextApplyKind::Formula, false, 701);
    push_commit(
        &shared,
        make_phase_a_commit(701, &phase_a_spawn, 9001, 9501),
    );
    core.drain_xr_text_apply_results_and_commits(&shared);

    let cmds_b = take_lens_commands(&shared);
    assert_eq!(cmds_b.len(), 1);
    let req_b = match &cmds_b[0] {
        SpatialLensCommand::PublishXrTextApply {
            request_id,
            kind: XrTextApplyKind::Formula,
            phase_b: true,
            payload: XrTextApplyPayload::PhaseBBatch(ops),
        } => {
            assert!(!ops.is_empty());
            *request_id
        }
        other => panic!("expected Formula Phase B batch command, got {other:?}"),
    };

    push_publish_ok(&shared, req_b, XrTextApplyKind::Formula, true, 702);
    push_commit(
        &shared,
        EditCommit {
            op_id: 702,
            accepted: true,
            reject_reason: edit_reject::NONE,
            ..Default::default()
        },
    );
    core.drain_xr_text_apply_results_and_commits(&shared);

    assert!(!core.lens.state.formula_text.is_applying());
    assert!(!core.lens.state.formula_text.dirty);
    assert!(core.lens.state.formula_text.diagnostics().is_empty());
}

#[test]
fn s1113_xr_shader_two_phase_apply_completes_and_reconciles_controller_state() {
    let shared = SharedState::new_for_test();
    shared.presentation.set_vr_active(true);
    let store = Arc::new(make_shader_root_store());
    let frame = FrameViewPair::new(None, Arc::clone(&store));

    let mut core = XrFrameCore::new_for_test(&shared);
    core.lens.state.visible = true;
    core.lens.state.read_only = false;
    core.lens
        .state
        .shader_text
        .sync_from_scene(&store, Some(20));
    core.lens.state.shader_text.begin_edit(false);
    core.lens
        .state
        .shader_text
        .set_buffer("param local_edit: float = 0.5;\n", false);

    core.route_xr_lens_commands(
        vec![SpatialLensCommand::Action(
            InspectorAction::ApplyShaderText { root_entity_id: 20 },
        )],
        &frame,
        &shared,
    );

    let cmds = take_lens_commands(&shared);
    assert_eq!(cmds.len(), 1);
    let (req_a, spawn) = match &cmds[0] {
        SpatialLensCommand::PublishXrTextApply {
            request_id,
            kind: XrTextApplyKind::Shader,
            phase_b: false,
            payload: XrTextApplyPayload::PhaseASpawnPrefab(s),
        } => (*request_id, s.clone()),
        other => panic!("expected Shader Phase A SpawnPrefab command, got {other:?}"),
    };

    push_publish_ok(&shared, req_a, XrTextApplyKind::Shader, false, 801);
    push_commit(&shared, make_phase_a_commit(801, &spawn, 9101, 9601));
    core.drain_xr_text_apply_results_and_commits(&shared);

    let cmds_b = take_lens_commands(&shared);
    assert_eq!(cmds_b.len(), 1);
    let req_b = match &cmds_b[0] {
        SpatialLensCommand::PublishXrTextApply {
            request_id,
            kind: XrTextApplyKind::Shader,
            phase_b: true,
            payload: XrTextApplyPayload::PhaseBBatch(_),
        } => *request_id,
        other => panic!("expected Shader Phase B batch command, got {other:?}"),
    };
    push_publish_ok(&shared, req_b, XrTextApplyKind::Shader, true, 802);
    push_commit(
        &shared,
        EditCommit {
            op_id: 802,
            accepted: true,
            reject_reason: edit_reject::NONE,
            ..Default::default()
        },
    );
    core.drain_xr_text_apply_results_and_commits(&shared);

    assert!(!core.lens.state.shader_text.is_applying());
    assert!(!core.lens.state.shader_text.dirty);
    assert!(core.lens.state.shader_text.diagnostics().is_empty());
}

#[test]
fn s1113_xr_formula_syntax_error_surfaces_diagnostic_and_emits_no_proposal() {
    let shared = SharedState::new_for_test();
    shared.presentation.set_vr_active(true);
    let store = Arc::new(make_formula_root_store());
    let frame = FrameViewPair::new(None, Arc::clone(&store));

    let mut core = XrFrameCore::new_for_test(&shared);
    core.lens.state.visible = true;
    core.lens.state.read_only = false;
    core.lens
        .state
        .formula_text
        .sync_from_scene(&store, Some(10));
    core.lens.state.formula_text.begin_edit(false);
    core.lens
        .state
        .formula_text
        .set_buffer("var broken: f32 = ???;", false);

    apply_formula(&mut core, &frame, &shared, 10);

    assert!(take_lens_commands(&shared).is_empty());
    assert!(!core.lens.state.formula_text.diagnostics().is_empty());
    assert!(!core.lens.state.formula_text.is_applying());
}

#[test]
fn s1113_xr_read_only_missing_capability_and_hotswitch_yield_fail_closed() {
    let shared = SharedState::new_for_test();
    let store = Arc::new(make_formula_root_store());
    let frame = FrameViewPair::new(None, Arc::clone(&store));

    let mut core = XrFrameCore::new_for_test(&shared);
    core.lens.state.visible = true;
    core.lens
        .state
        .formula_text
        .sync_from_scene(&store, Some(10));
    core.lens.state.formula_text.begin_edit(false);
    core.lens
        .state
        .formula_text
        .set_buffer("var a: f32 = 1.0;", false);

    // 1) Missing EDIT_SCENE capability (connected room with non-editor token).
    shared.presentation.set_vr_active(true);
    shared
        .room_bus_started
        .store(true, std::sync::atomic::Ordering::Release);
    if let Ok(mut gate) = shared.auth.lock() {
        gate.room_token = Some("viewer-only-token".into());
    }
    core.lens.state.read_only = false;
    apply_formula(&mut core, &frame, &shared, 10);
    assert!(take_lens_commands(&shared).is_empty());
    assert!(!core.lens.state.formula_text.diagnostics().is_empty());

    // 2) read_only room (even when local/editable).
    shared
        .room_bus_started
        .store(false, std::sync::atomic::Ordering::Release);
    if let Ok(mut gate) = shared.auth.lock() {
        gate.room_token = None;
    }
    core.lens.state.read_only = true;
    apply_formula(&mut core, &frame, &shared, 10);
    assert!(take_lens_commands(&shared).is_empty());
    assert!(!core.lens.state.formula_text.diagnostics().is_empty());

    // 3) Hotswitch yield (`vr_active == false`) suppresses Apply.
    core.lens.state.read_only = false;
    shared.presentation.set_vr_active(false);
    apply_formula(&mut core, &frame, &shared, 10);
    assert!(take_lens_commands(&shared).is_empty());
}

#[test]
fn s1113_xr_catalog_thumbnails_uv_boundary_clear_and_external_url_fail_closed() {
    let shared = Arc::new(SharedState::new_for_test());
    shared.apply_endpoints(&Endpoints {
        auth_url: "https://auth.example.com".into(),
        world_url: "https://world.example.com".into(),
        assets_url: "https://assets.example.com".into(),
        zenoh_connect: String::new(),
    });
    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = true;
    core.ui.state.tab = DashTab::Home;
    core.ui.state.connection.shell = OnboardingShell::MainHub;
    core.ui.state.main_hub_tab = MainHubTab::Participation;
    core.ui.state.connection.home_logged_in_as = Some("alice".into());
    core.ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;

    // Establish initial scope through the public sync entrypoint (clears empty atlas once).
    core.sync_catalog_thumbnails(&shared);
    let _ = core.catalog_thumbnails.take_gpu_updates();

    let valid_uri = "alch:///blob/1111111111111111111111111111111111111111111111111111111111111111";
    let external_uri = "https://evil.example.org/thumb.png";
    core.ui.state.room.worlds_rooms = vec![
        WorldsCatalogRow::new("room-valid", "public", "joinable", "host-1")
            .with_preview(Some("Valid Room"), None)
            .with_thumbnail_uri(Some(valid_uri)),
        WorldsCatalogRow::new("room-ext", "public", "joinable", "host-2")
            .with_preview(Some("External Room"), None)
            .with_thumbnail_uri(Some(external_uri)),
    ];

    // Unapproved external URL spawns zero HTTP fetches.
    let mut spawned = Vec::new();
    core.catalog_thumbnails.sync_visible_rows_with(
        &core.ui.state.room.worlds_rooms,
        "https://assets.example.com",
        Some("tok"),
        true,
        |ep, key, _, _| {
            spawned.push((ep, key));
            true
        },
    );
    assert_eq!(spawned.len(), 1);
    assert_eq!(spawned[0].1.room_id, "room-valid");

    let (ep, key) = spawned[0].clone();
    assert!(core
        .catalog_thumbnails
        .apply_outcome(ThumbnailFetchOutcome {
            scope_epoch: ep,
            key,
            result: Ok(vec![200u8; THUMBNAIL_TILE_RGBA_BYTES]),
        }));
    core.sync_catalog_thumbnails(&shared);
    assert!(core
        .ui
        .state
        .room
        .worlds_thumbnail_uvs
        .contains_key("room-valid"));
    assert!(!core
        .ui
        .state
        .room
        .worlds_thumbnail_uvs
        .contains_key("room-ext"));
    let (clear_before, dirty_before) = core.catalog_thumbnails.take_gpu_updates();
    assert!(!clear_before);
    assert_eq!(dirty_before.len(), 1);

    // 1) Operator / endpoint switch triggers immediate GPU atlas zero-clear.
    shared.apply_endpoints(&Endpoints {
        auth_url: "https://auth.other.example".into(),
        world_url: "https://world.other.example".into(),
        assets_url: "https://assets.other.example".into(),
        zenoh_connect: String::new(),
    });
    core.sync_catalog_thumbnails(&shared);
    assert!(core.ui.state.room.worlds_thumbnail_uvs.is_empty());
    let (clear_ep, dirty_ep) = core.catalog_thumbnails.take_gpu_updates();
    assert!(clear_ep && dirty_ep.is_empty());

    // 2) Account switch ("alice" -> "bob") triggers immediate GPU atlas zero-clear.
    core.ui.state.connection.home_logged_in_as = Some("bob".into());
    core.sync_catalog_thumbnails(&shared);
    let (clear_acct, dirty_acct) = core.catalog_thumbnails.take_gpu_updates();
    assert!(clear_acct && dirty_acct.is_empty());

    // 3) Logout triggers immediate GPU atlas zero-clear.
    core.ui.state.connection.home_logged_in_as = None;
    core.sync_catalog_thumbnails(&shared);
    let (clear_logout, dirty_logout) = core.catalog_thumbnails.take_gpu_updates();
    assert!(clear_logout && dirty_logout.is_empty());
}
