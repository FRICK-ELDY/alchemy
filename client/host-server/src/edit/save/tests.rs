//! Integration tests for s-1104 Room Save persistence and ColdStart restoration.
//!
//! Covers:
//! - Volatile UI subtree exclusion (`SceneInspector=29`, `ContextRadialRoot=30`, `NodeBrowser=41`)
//!   and `clear_save_pending_matching` idempotency on second Save.
//! - Full ColdStart roundtrip of procedural Box (`ObjectRoot` + `RigidBody` + `BoxMesh` + `BoxCollider`),
//!   `SphereMesh` / `ConeMesh`, `LilToonMaterial` + `Texture2D`, `ShaderRoot` / `ShaderNode`
//!   (`NODE_NAME` + `MATERIAL_DYNAMIC_PARAMS`), `FormulaRoot` / `FormulaNode`, `NODE_ACTIVE = false`,
//!   and `EDIT_SCOPE_OWNER_SUB` (S22 ACL).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use alchemy_protocol::edit_field_id;
use alchemy_protocol::wire_crypto::generate_signing_key;
use alchemy_shared_sim::{ComponentKind, PropValue};

use super::save_patches_from_ledger;
use crate::boot_session::seed_live_edit_ledger;
use crate::live_edit::LiveEditLedger;
use crate::room_token::{RoomScene, SceneEntryMeta, SceneSavePatches};

fn apply_patches_to_scene(base: &RoomScene, patches: &SceneSavePatches) -> RoomScene {
    let mut entries = base.entries.clone();
    let mut entry_meta = base.entry_meta.clone();
    for c in &patches.created_nodes {
        entries.push(c.entry.clone());
        let meta = SceneEntryMeta {
            name: c.name.clone(),
            active: c.active,
            edit_scope_owner_sub: c.edit_scope_owner_sub.clone(),
        };
        if !meta.is_default() {
            entry_meta.insert(c.entry.entity_id, meta);
        }
    }
    for f in &patches.fields {
        if let Some(e) = entries.iter_mut().find(|e| e.entity_id == f.entity_id) {
            if let Some(x) = f.x {
                e.x = x;
            }
            if let Some(y) = f.y {
                e.y = y;
            }
            if let Some(z) = f.z {
                e.z = z;
            }
        }
        let meta = entry_meta.entry(f.entity_id).or_default();
        if let Some(ref name) = f.name {
            meta.name = name.clone();
        }
        if let Some(active) = f.active {
            meta.active = active;
        }
        if let Some(ref sub) = f.edit_scope_owner_sub {
            meta.edit_scope_owner_sub = sub.clone();
        }
        if meta.is_default() {
            entry_meta.remove(&f.entity_id);
        }
    }
    let components = patches
        .components
        .clone()
        .unwrap_or_else(|| base.components.clone());
    RoomScene {
        revision: base.revision + 1,
        entries,
        locomotion: base.locomotion,
        owner_sub: base.owner_sub.clone(),
        components,
        entry_meta,
    }
}

#[test]
fn volatile_ui_subtrees_excluded_from_save_and_second_save_is_idempotent() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(200, 0, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(200);
    assert!(led
        .apply_set_field(
            200,
            edit_field_id::NODE_NAME,
            PropValue::Bytes(b"PersistentBox".to_vec())
        )
        .is_success());

    // Volatile UI root (SceneInspector=29) + child (202)
    assert!(led.note_spawn_with_parent(201, 0, 0, [1.0; 4], String::new()));
    assert!(led.note_spawn_with_parent(202, 201, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(201);
    led.session_created_nodes.insert(202);
    assert!(led
        .apply_attach_component(201, 1, ComponentKind::SceneInspector)
        .is_success());

    let scene0 = RoomScene {
        revision: 1,
        ..Default::default()
    };
    let live_poses = HashMap::new();
    let patches1 = save_patches_from_ledger(&led, &scene0, &live_poses);

    // Only persistent node 200 is emitted; volatile UI root 201 & child 202 are excluded.
    assert_eq!(patches1.created_nodes.len(), 1);
    assert_eq!(patches1.created_nodes[0].entry.entity_id, 200);
    assert_eq!(patches1.created_nodes[0].name, "PersistentBox");
    assert!(patches1.components.is_none());

    // Apply Save result and clear pending.
    let scene1 = apply_patches_to_scene(&scene0, &patches1);
    led.clear_save_pending_matching(&patches1, &[]);

    // Promoted node 200 is cleared; volatile UI IDs 201 & 202 remain in session_created_nodes.
    assert!(!led.is_session_created(200));
    assert!(led.is_session_created(201));
    assert!(led.is_session_created(202));

    // Immediate second Save must be idempotent (empty diff).
    let patches2 = save_patches_from_ledger(&led, &scene1, &live_poses);
    assert!(patches2.created_nodes.is_empty());
    assert!(patches2.fields.is_empty());
    assert!(patches2.parents.is_empty());
    assert!(patches2.components.is_none());
}

#[test]
fn cold_start_roundtrip_restores_procedural_box_rigidbody_shader_formula_and_s22_acl() {
    let mut led = LiveEditLedger::default();

    // 1) Procedural Box root (300) with ObjectRoot + RigidBody + S22 EDIT_SCOPE_OWNER_SUB
    assert!(led.note_spawn_with_parent(300, 0, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(300);
    assert!(led
        .apply_set_field(
            300,
            edit_field_id::NODE_NAME,
            PropValue::Bytes(b"DynamicBox".to_vec())
        )
        .is_success());
    assert!(led
        .apply_set_field(
            300,
            edit_field_id::EDIT_SCOPE_OWNER_SUB,
            PropValue::Bytes(b"owner-zone-sub".to_vec()),
        )
        .is_success());
    assert!(led
        .apply_attach_component(300, 10, ComponentKind::ObjectRoot)
        .is_success());
    assert!(led
        .apply_attach_component(300, 11, ComponentKind::RigidBody)
        .is_success());
    assert!(led
        .apply_set_component_field(11, edit_field_id::RIGID_BODY_MOTION_TYPE, PropValue::U32(2))
        .is_success());
    assert!(led
        .apply_set_component_field(11, edit_field_id::RIGID_BODY_MASS, PropValue::F32(3.5))
        .is_success());

    // 2) Child Collider + BoxMesh slot (301)
    assert!(led.note_spawn_with_parent(301, 300, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(301);
    assert!(led
        .apply_attach_component(301, 12, ComponentKind::BoxCollider)
        .is_success());
    assert!(led
        .apply_set_component_field(
            12,
            edit_field_id::BOX_COLLIDER_SIZE,
            PropValue::F32x3([1.0, 1.0, 1.0]),
        )
        .is_success());
    assert!(led
        .apply_attach_component(301, 13, ComponentKind::BoxMesh)
        .is_success());
    assert!(led
        .apply_attach_component(300, 22, ComponentKind::MeshRenderer)
        .is_success());
    assert!(led
        .apply_set_component_field(
            22,
            edit_field_id::MESH_RENDERER_MESH,
            PropValue::ComponentRef(13),
        )
        .is_success());
    assert!(led
        .apply_set_component_field(
            22,
            edit_field_id::MESH_RENDERER_MATERIAL,
            PropValue::ComponentRef(16),
        )
        .is_success());

    // 3) Hidden Sphere/Cone node (302) with NODE_ACTIVE = false + LilToonMaterial + Texture2D
    assert!(led.note_spawn_with_parent(302, 0, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(302);
    assert!(led
        .apply_set_field(302, edit_field_id::NODE_ACTIVE, PropValue::Bool(false))
        .is_success());
    assert!(led
        .apply_attach_component(302, 14, ComponentKind::SphereMesh)
        .is_success());
    assert!(led
        .apply_attach_component(302, 15, ComponentKind::ConeMesh)
        .is_success());
    assert!(led
        .apply_attach_component(302, 16, ComponentKind::LilToonMaterial)
        .is_success());
    assert!(led
        .apply_attach_component(302, 17, ComponentKind::Texture2D)
        .is_success());

    // 4) ShaderRoot (303) + ShaderNode child (304) with NODE_NAME + Material with MATERIAL_DYNAMIC_PARAMS
    assert!(led.note_spawn_with_parent(303, 0, 0, [1.0; 4], String::new()));
    assert!(led.note_spawn_with_parent(304, 303, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(303);
    led.session_created_nodes.insert(304);
    assert!(led
        .apply_attach_component(303, 18, ComponentKind::ShaderRoot)
        .is_success());
    assert!(led
        .apply_attach_component(304, 19, ComponentKind::ShaderNode)
        .is_success());
    assert!(led
        .apply_set_field(
            304,
            edit_field_id::NODE_NAME,
            PropValue::Bytes(b"tint_strength".to_vec())
        )
        .is_success());
    assert!(led
        .apply_attach_component(303, 23, ComponentKind::Material)
        .is_success());
    let mut dyn_params = alchemy_shared_sim::MaterialDynamicParams::new();
    assert!(dyn_params
        .set(
            "tint_strength",
            alchemy_shared_sim::DynamicParamValue::Float(0.75),
        )
        .is_ok());
    let encoded_dyn = match dyn_params.encode() {
        Ok(b) => b,
        Err(e) => panic!("encode MaterialDynamicParams failed: {e:?}"),
    };
    assert!(led
        .apply_set_component_field(
            23,
            edit_field_id::MATERIAL_DYNAMIC_PARAMS,
            PropValue::Bytes(encoded_dyn.clone()),
        )
        .is_success());

    // 5) FormulaRoot (305) + FormulaNode child (306)
    assert!(led.note_spawn_with_parent(305, 0, 0, [1.0; 4], String::new()));
    assert!(led.note_spawn_with_parent(306, 305, 0, [1.0; 4], String::new()));
    led.session_created_nodes.insert(305);
    led.session_created_nodes.insert(306);
    assert!(led
        .apply_attach_component(305, 20, ComponentKind::FormulaRoot)
        .is_success());
    assert!(led
        .apply_attach_component(306, 21, ComponentKind::FormulaNode)
        .is_success());

    // Save patches -> persisted RoomScene
    let scene0 = RoomScene {
        revision: 1,
        ..Default::default()
    };
    let patches = save_patches_from_ledger(&led, &scene0, &HashMap::new());
    assert_eq!(patches.created_nodes.len(), 7);
    let persisted_scene = apply_patches_to_scene(&scene0, &patches);

    // ColdStart: fresh LiveEditLedger + seed_live_edit_ledger
    let shared_scene = Arc::new(RwLock::new(persisted_scene));
    let cold_live = crate::live_edit::new_shared_live_edit();
    let key = generate_signing_key();
    if let Err(e) = seed_live_edit_ledger(&cold_live, &shared_scene, 2, &key) {
        panic!("ColdStart seed_live_edit_ledger failed: {e:#}");
    }

    let cold_led = match cold_live.lock() {
        Ok(g) => g,
        Err(_) => panic!("cold_live poisoned"),
    };
    assert_eq!(
        cold_led.property_of(300, edit_field_id::NODE_NAME),
        Some(&PropValue::Bytes(b"DynamicBox".to_vec()))
    );
    assert_eq!(
        cold_led.property_of(300, edit_field_id::EDIT_SCOPE_OWNER_SUB),
        Some(&PropValue::Bytes(b"owner-zone-sub".to_vec()))
    );
    assert_eq!(
        cold_led.property_of(302, edit_field_id::NODE_ACTIVE),
        Some(&PropValue::Bool(false))
    );
    assert_eq!(
        cold_led.property_of(304, edit_field_id::NODE_NAME),
        Some(&PropValue::Bytes(b"tint_strength".to_vec()))
    );
    assert_eq!(cold_led.parent_of(301), 300);
    assert_eq!(cold_led.parent_of(304), 303);
    assert_eq!(cold_led.parent_of(306), 305);

    // Verify RigidBody + BoxCollider + MeshRenderer + LilToonMaterial + Texture2D + ShaderRoot/Node + Material + FormulaRoot/Node restored.
    let restored_comps = cold_led.export_component_records();
    assert_eq!(restored_comps.len(), 14);
    assert_eq!(
        cold_led.component_property_of(11, edit_field_id::RIGID_BODY_MASS),
        Some(&PropValue::F32(3.5))
    );

    // 1) Physics projection & +B cross-entity MeshRenderer ComponentRef resolution restored
    let store = cold_led.store();
    assert_eq!(
        alchemy_shared_sim::entity_collider_promote_target(store, 301),
        300
    );
    let rb_view = match alchemy_shared_sim::entity_rigid_body_view(store, 300) {
        Some(v) => v,
        None => panic!("RigidBodyView missing after ColdStart"),
    };
    assert!((rb_view.mass - 3.5).abs() < 1.0e-5);
    assert_eq!(
        cold_led.component_property_of(22, edit_field_id::MESH_RENDERER_MESH),
        Some(&PropValue::ComponentRef(13))
    );
    assert_eq!(
        cold_led.component_property_of(22, edit_field_id::MESH_RENDERER_MATERIAL),
        Some(&PropValue::ComponentRef(16))
    );

    // 2) ShaderGraph + child NODE_NAME + MATERIAL_DYNAMIC_PARAMS roundtrip restored
    let shader_graph = match alchemy_shared_sim::ShaderGraph::from_scene_store(store, 18) {
        Some(g) => g,
        None => panic!("ShaderGraph missing after ColdStart"),
    };
    assert_eq!(shader_graph.nodes.len(), 1);
    assert_eq!(shader_graph.nodes[0].name, "tint_strength");
    assert_eq!(
        cold_led.component_property_of(23, edit_field_id::MATERIAL_DYNAMIC_PARAMS),
        Some(&PropValue::Bytes(encoded_dyn))
    );

    // 3) FormulaGraph restored and DualAstKernel evaluates cleanly after ColdStart
    let formula_graph = alchemy_shared_sim::FormulaGraph::from_scene_store(store);
    assert_eq!(formula_graph.nodes.len(), 1);
    let mut kernel = alchemy_shared_sim::DualAstKernel::default();
    let _effects = kernel.step(store, 1.0 / 60.0);

    // 4) S22 subtree partial ACL restored for descendant 301 under 300
    assert_eq!(
        store.effective_edit_scope_owner(301),
        Ok(Some("owner-zone-sub"))
    );
}
