//! Unit tests for Desktop `app_frame` Context Radial + Common Tools integration (s-935).

use std::time::Instant;

use alchemy_client_core::gizmo::GizmoMode;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp,
    SceneStore,
};
use glam::{Quat, Vec3};

use crate::context_radial::{
    build_items_with_history, ContextEvent, ContextItemId, ContextRadialItemsInput,
    ContextRadialState,
};
use crate::spatial_lens::SpatialLensState;
use crate::surface::desktop::hud_toast::HudToastState;
use crate::tools::{
    build_dev_tool_prefab, resolve_grabbed_common_tool, CommonToolKind, ToolEquipOutcome,
    ToolEquipState,
};

use super::context_radial::apply_context_gizmo_mode_cycle;
use super::dev_tool::{apply_equip_common_tool, apply_unequip_common_tool};

fn spawn_live_dev_tool(scene: &mut SceneStore, base_eid: u32, base_cid: u64) -> u32 {
    let Some(prefab) = build_dev_tool_prefab(Vec3::new(0.0, 1.2, -1.0), Quat::IDENTITY) else {
        panic!("build_dev_tool_prefab must succeed for finite pose");
    };
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("DevTool prefab must pass fail-closed wire validation");
    };
    let entity_map: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.local_entity_id, base_eid + i as u32))
        .collect();
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.local_component_id, base_cid + i as u64))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &doc.prefab,
        Some(None),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(1, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(apply_duplicate_plan_sparse(scene, &plan));
    plan.remap.root_entity_id
}

fn spawn_plain_box(scene: &mut SceneStore, eid: u32, cid: u64) {
    let ts = OpTimestamp::new(10, 1);
    let _ = scene.apply_sparse(CrdtOp::SpawnNode {
        ts,
        node: eid,
        parent: None,
    });
    let _ = scene.apply_sparse(CrdtOp::AttachComponent {
        ts,
        component_id: cid,
        owner: eid,
        kind: ComponentKind::BoxCollider,
    });
}

fn fire_sector(radial: &mut ContextRadialState, target_id: ContextItemId) -> ContextEvent {
    let Some(idx) = radial.items.iter().position(|it| it.id == target_id) else {
        panic!("expected ContextItemId::{target_id:?} in radial items");
    };
    let step = 360.0_f32 / (radial.items.len() as f32);
    let angle = (-90.0_f32 + (idx as f32 + 0.5) * step).to_radians();
    let cx = radial.canvas_w * 0.5;
    let cy = radial.canvas_h * 0.5;
    radial.set_pointer(cx + 120.0 * angle.cos(), cy + 120.0 * angle.sin());
    radial.primary_down = true;
    assert_eq!(radial.tick_interaction(), ContextEvent::None);
    radial.primary_down = false;
    radial.tick_interaction()
}

#[test]
fn desktop_context_radial_equips_grabbed_dev_tool_and_unequips_back_to_default() {
    let mut scene = SceneStore::new();
    let dev_tool_eid = spawn_live_dev_tool(&mut scene, 100, 1000);
    spawn_plain_box(&mut scene, 200, 2000);

    // Non-tool entity grab does not offer ToolEquip (fail-closed).
    assert_eq!(resolve_grabbed_common_tool(&scene, Some(200)), None);
    assert_eq!(
        resolve_grabbed_common_tool(&scene, Some(dev_tool_eid)),
        Some(CommonToolKind::DevTool)
    );

    let mut tools = ToolEquipState::new();
    let mut hud_toast = HudToastState::default();
    let lens_state = SpatialLensState::default();
    let mut radial = ContextRadialState::default();
    radial.open = true;
    radial.canvas_w = 960.0;
    radial.canvas_h = 540.0;

    // 1. Grabbing the live DevTool entity while unequipped exposes ToolEquip ("Equip").
    let grabbed_tool = resolve_grabbed_common_tool(&scene, Some(dev_tool_eid));
    radial.set_items(build_items_with_history(ContextRadialItemsInput {
        grab_save_enabled: Some(true),
        grab_duplicate_enabled: Some(true),
        create_entity_enabled: true,
        equipped_tool: tools.equipped_kind(),
        grabbed_tool,
        gizmo_mode: lens_state.gizmo_mode,
        ..Default::default()
    }));
    assert_eq!(
        fire_sector(&mut radial, ContextItemId::ToolEquip),
        ContextEvent::Fired(ContextItemId::ToolEquip)
    );
    assert!(!radial.open, "ToolEquip closes radial on press");

    let Some(kind) = grabbed_tool else {
        panic!("expected grabbed DevTool kind");
    };
    let outcome = apply_equip_common_tool(
        &mut tools,
        &mut hud_toast,
        kind,
        &scene,
        true,
        Instant::now(),
    );
    assert_eq!(
        outcome,
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: dev_tool_eid,
        }
    );
    assert!(tools.is_equipped_kind(CommonToolKind::DevTool));

    // 2. Re-open Context Radial while DevTool is equipped -> Unequip + DevTool actions appear.
    radial.open = true;
    radial.set_items(build_items_with_history(ContextRadialItemsInput {
        create_entity_enabled: true,
        equipped_tool: tools.equipped_kind(),
        grabbed_tool: None,
        gizmo_mode: lens_state.gizmo_mode,
        ..Default::default()
    }));
    assert!(radial
        .items
        .iter()
        .any(|it| it.id == ContextItemId::ToolUnequip));
    assert!(radial
        .items
        .iter()
        .any(|it| it.id == ContextItemId::CreateEntity));
    assert!(radial
        .items
        .iter()
        .any(|it| it.id == ContextItemId::GizmoMode));

    assert_eq!(
        fire_sector(&mut radial, ContextItemId::ToolUnequip),
        ContextEvent::Fired(ContextItemId::ToolUnequip)
    );
    assert!(!radial.open, "ToolUnequip closes radial on press");
    assert_eq!(
        apply_unequip_common_tool(&mut tools, &mut hud_toast, Instant::now()),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(tools.equipped_kind(), None);

    // 3. Immediately after unequip, Context Radial items revert to default unequipped layout.
    radial.set_items(build_items_with_history(ContextRadialItemsInput {
        create_entity_enabled: true,
        equipped_tool: tools.equipped_kind(),
        grabbed_tool: None,
        gizmo_mode: lens_state.gizmo_mode,
        ..Default::default()
    }));
    assert_eq!(
        radial.items.iter().map(|it| it.id).collect::<Vec<_>>(),
        vec![
            ContextItemId::Undo,
            ContextItemId::Redo,
            ContextItemId::Inspector,
            ContextItemId::Scale,
        ]
    );
    assert_eq!(radial.items[2].label, "Inspector");
}

#[test]
fn desktop_context_radial_gizmo_mode_cycles_lens_state_and_radial_label_immediately() {
    let mut lens_state = SpatialLensState::default();
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Translate);

    let mut radial = ContextRadialState::default();
    radial.open = true;
    radial.canvas_w = 960.0;
    radial.canvas_h = 540.0;

    let sync_items = |radial: &mut ContextRadialState, mode: GizmoMode| {
        radial.set_items(build_items_with_history(ContextRadialItemsInput {
            create_entity_enabled: true,
            equipped_tool: Some(CommonToolKind::DevTool),
            grabbed_tool: None,
            gizmo_mode: mode,
            ..Default::default()
        }));
    };

    sync_items(&mut radial, lens_state.gizmo_mode);
    let expected_steps = [
        (GizmoMode::Rotate, "Gizmo: Rotate"),
        (GizmoMode::Scale, "Gizmo: Scale"),
        (GizmoMode::Translate, "Gizmo: Move"),
    ];
    for (expected_mode, expected_label) in expected_steps {
        assert_eq!(
            fire_sector(&mut radial, ContextItemId::GizmoMode),
            ContextEvent::Fired(ContextItemId::GizmoMode)
        );
        assert!(radial.open, "GizmoMode cycle keeps radial open");
        let next = apply_context_gizmo_mode_cycle(&mut lens_state, &mut radial);
        assert_eq!(next, expected_mode);
        assert_eq!(lens_state.gizmo_mode, expected_mode);
        assert_eq!(radial.status, expected_label);

        sync_items(&mut radial, lens_state.gizmo_mode);
        let Some(gizmo_item) = radial
            .items
            .iter()
            .find(|it| it.id == ContextItemId::GizmoMode)
        else {
            panic!("GizmoMode item must remain visible while DevTool is equipped");
        };
        assert_eq!(gizmo_item.label, expected_label);
    }
}

#[test]
fn desktop_avatar_wear_radial_owner_wear_cancel_non_owner_and_target_disappear() {
    use alchemy_protocol::{edit_field_id as fid, AVATAR_SCHEMA_VERSION_V1};
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue};

    use crate::avatar_wear::{
        evaluate_avatar_wear_access, resolve_avatar_root_entity, AvatarWearAccess,
    };
    use crate::context_radial::{build_avatar_wear_items, ContextRadialMode};

    const HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 100,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(2, 1),
        node: 500,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: 5001,
        owner: 500,
        kind: ComponentKind::AvatarRoot,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(4, 1),
        component_id: 5001,
        prop_key: fid::AVATAR_OWNER_SUB,
        value: PropValue::Bytes(b"alice".to_vec()),
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(5, 1),
        component_id: 5001,
        prop_key: fid::AVATAR_ASSET_URI,
        value: PropValue::Bytes(format!("alch:///blob/{HEX_A}").into_bytes()),
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(6, 1),
        component_id: 5001,
        prop_key: fid::AVATAR_SCHEMA_VERSION,
        value: PropValue::U32(AVATAR_SCHEMA_VERSION_V1),
    });

    // 1. Trigger hit resolves AvatarRoot and opens Desktop avatar wear radial for owner.
    let target = resolve_avatar_root_entity(&store, 500);
    assert_eq!(target, Some(500));

    let mut radial = ContextRadialState::default();
    radial.canvas_w = 960.0;
    radial.canvas_h = 540.0;
    radial.open_avatar_wear_desktop(500);
    assert_eq!(
        evaluate_avatar_wear_access(&store, 500, Some("alice"), true, true, 100),
        AvatarWearAccess::Allowed
    );
    radial.set_items(build_avatar_wear_items(true));
    assert_eq!(
        fire_sector(&mut radial, ContextItemId::AvatarWear),
        ContextEvent::Fired(ContextItemId::AvatarWear)
    );
    assert!(!radial.open);
    assert_eq!(radial.mode, ContextRadialMode::Standard);

    // 2. Non-owner sees disabled Wear sector + denial reason, and Cancel exits cleanly.
    radial.open_avatar_wear_desktop(500);
    match evaluate_avatar_wear_access(&store, 500, Some("bob"), true, true, 100) {
        AvatarWearAccess::Denied(reason) => {
            radial.set_items(build_avatar_wear_items(false));
            radial.set_status(reason);
        }
        other => panic!("expected Denied for non-owner, got {other:?}"),
    }
    assert!(!radial.items[0].enabled);
    assert_eq!(
        fire_sector(&mut radial, ContextItemId::AvatarCancel),
        ContextEvent::Fired(ContextItemId::AvatarCancel)
    );
    assert!(!radial.open);

    // 3. Target disappearing mid-interaction reports TargetMissing so Desktop closes safely.
    radial.open_avatar_wear_desktop(500);
    let _ = store.move_to_trash_sparse(500, OpTimestamp::new(10, 1));
    assert_eq!(
        evaluate_avatar_wear_access(&store, 500, Some("alice"), true, true, 100),
        AvatarWearAccess::TargetMissing
    );
    radial.close();
    assert!(!radial.open);
    assert_eq!(radial.mode, ContextRadialMode::Standard);
}
