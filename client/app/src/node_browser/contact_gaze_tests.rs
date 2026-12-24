//! Unit tests for s-1112: spawning, wiring, and DSL-applying contact & gaze triggers
//! through `node_browser` and `dual_editor`.

use alchemy_protocol::{edit_field_id, sim_capability::EDIT_SCENE};
use alchemy_shared_sim::{
    extract_formula_root_graph, lookup_node_entry, parse_formula_dsl, plan_formula_text_diff,
    subtree_prefab_from_edit_spawn_prefab, CrdtOp, FormulaOp, NodeDomain, NodePayloadSpec,
    OpTimestamp, SceneStore,
};
use glam::Vec3;

use crate::dual_editor::{DualEditorCommand, DualEditorInteraction, PoseSource};
use crate::world_hit::Ray;

use super::tests::materialize_prefab_into_scene as materialize_prefab;
use super::{
    build_formula_node_spawn_prefab, NodeBrowserListing, NodeBrowserState, NodeSpawnAuthContext,
};

#[test]
fn node_browser_lists_spawns_and_dual_editor_wires_contact_and_gaze_triggers() {
    // 1. NodeBrowser Flow / Impulse category lists all 4 new triggers.
    let mut browser = NodeBrowserState::new();
    assert_eq!(browser.domain(), NodeDomain::Formula);
    assert!(browser.enter_category("Flow"));
    assert!(browser.enter_category("Impulse"));
    let expected_keys = [
        ("formula.flow.on_contact_enter", FormulaOp::OnContactEnter),
        ("formula.flow.on_contact_exit", FormulaOp::OnContactExit),
        ("formula.flow.on_gaze_enter", FormulaOp::OnGazeEnter),
        ("formula.flow.on_gaze_exit", FormulaOp::OnGazeExit),
    ];
    match browser.visible_listing() {
        NodeBrowserListing::Browse { entries, .. } => {
            for (key, _) in expected_keys {
                assert!(
                    entries.iter().any(|e| e.key == key),
                    "Flow/Impulse listing must contain '{key}'"
                );
            }
        }
        NodeBrowserListing::Search { .. } => panic!("expected Browse listing"),
    }

    // 2. Spawn all 4 triggers + SetNodeActive under one FormulaRoot.
    let mut scene = SceneStore::new();
    let ok_auth = NodeSpawnAuthContext {
        read_only: false,
        edit_caps: EDIT_SCENE,
        scene_flags: 0,
    };

    let Some(contact_enter_entry) = lookup_node_entry("formula.flow.on_contact_enter") else {
        panic!("formula.flow.on_contact_enter must exist");
    };
    let Some(auto_prefab) = build_formula_node_spawn_prefab(
        &scene,
        contact_enter_entry,
        Vec3::new(0.0, 1.0, 0.0),
        None,
        ok_auth,
    ) else {
        panic!("auto FormulaRoot + OnContactEnter spawn must succeed");
    };
    materialize_prefab(&mut scene, &auto_prefab, None, 100, 1000, 10);
    let root_eid = 101;
    let trigger_eid = 102;

    for (idx, (key, expected_op)) in expected_keys.iter().enumerate().skip(1) {
        let Some(entry) = lookup_node_entry(key) else {
            panic!("catalog entry '{key}' must exist");
        };
        assert!(matches!(
            entry.payload,
            NodePayloadSpec::Formula { op, .. } if op == *expected_op
        ));
        let Some(prefab) = build_formula_node_spawn_prefab(
            &scene,
            entry,
            Vec3::new(0.0, 1.0 + 0.4 * idx as f32, 0.0),
            Some(root_eid),
            ok_auth,
        ) else {
            panic!("child spawn for '{key}' must succeed");
        };
        materialize_prefab(
            &mut scene,
            &prefab,
            Some(root_eid),
            200 + (idx as u32) * 10,
            2000 + (idx as u64) * 10,
            20 + idx as u64,
        );
    }

    let Some(set_active_entry) = lookup_node_entry("formula.actions.set_node_active") else {
        panic!("formula.actions.set_node_active must exist");
    };
    let Some(action_prefab) = build_formula_node_spawn_prefab(
        &scene,
        set_active_entry,
        Vec3::new(0.8, 1.0, 0.0),
        Some(root_eid),
        ok_auth,
    ) else {
        panic!("child SetNodeActive spawn must succeed");
    };
    materialize_prefab(&mut scene, &action_prefab, Some(root_eid), 300, 3000, 40);
    let action_eid = 301;

    let Some(graph) = extract_formula_root_graph(&scene, root_eid) else {
        panic!("FormulaRoot graph must extract");
    };
    for (_, expected_op) in expected_keys {
        assert!(
            graph.nodes.iter().any(|n| n.op == expected_op),
            "extracted graph must contain {expected_op:?}"
        );
    }

    // 3. Wire OnContactEnter impulse output port -> SetNodeActive impulse input port in DualEditor.
    let mut inter = DualEditorInteraction::new();
    let trigger_out_pos = Vec3::new(0.0, 1.0, 0.0) + Vec3::new(0.14, 0.0384, 0.002);
    let action_imp_in_pos = Vec3::new(0.8, 1.0, 0.0) + Vec3::new(-0.14, 0.0384, 0.002);
    let ray_to = |target: Vec3| Ray {
        origin: target + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::NEG_Z,
    };

    let hit_trigger = inter.pick(&scene, PoseSource::StoreOnly, ray_to(trigger_out_pos));
    assert_eq!(hit_trigger.map(|h| h.owner_entity_id), Some(trigger_eid));
    assert!(inter.begin_wire_drag(
        &scene,
        PoseSource::StoreOnly,
        ray_to(trigger_out_pos),
        None,
        false,
    ));
    let cmd = inter.end_wire_drag(
        &scene,
        PoseSource::StoreOnly,
        ray_to(action_imp_in_pos),
        false,
    );
    assert!(matches!(
        cmd,
        Some(DualEditorCommand::SetComponentField {
            entity_id,
            field_id,
            ..
        }) if entity_id == action_eid && field_id == edit_field_id::FORMULA_NODE_IMPULSE_IN
    ));
}

#[test]
fn formula_dsl_apply_plans_all_four_contact_and_gaze_triggers() -> Result<(), String> {
    let mut scene = SceneStore::new();
    // Seed target entities and an empty FormulaRoot.
    for (i, eid) in [42u32, 77, 100, 200].into_iter().enumerate() {
        assert!(scene
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: None,
                ts: OpTimestamp::new(1 + i as u64, 1),
            })
            .is_success());
    }
    let Some(const_entry) = lookup_node_entry("formula.input.const") else {
        return Err("formula.input.const must exist".to_owned());
    };
    let Some(root_prefab) = build_formula_node_spawn_prefab(
        &scene,
        const_entry,
        Vec3::ZERO,
        None,
        NodeSpawnAuthContext {
            read_only: false,
            edit_caps: EDIT_SCENE,
            scene_flags: 0,
        },
    ) else {
        return Err("FormulaRoot spawn failed".to_owned());
    };
    materialize_prefab(&mut scene, &root_prefab, None, 500, 5000, 10);
    let root_eid = 501;

    let dsl = r#"
bind target_a = entity(100);
bind target_b = entity(200);
on contact_enter(entity(42)) {
    set target_a.NODE_ACTIVE = true;
}
on contact_exit(entity(42)) {
    set target_a.NODE_ACTIVE = false;
}
on gaze_enter(entity(77)) {
    set target_b.NODE_ACTIVE = true;
}
on gaze_exit(entity(77)) {
    set target_b.NODE_ACTIVE = false;
}
"#;
    let _ast = parse_formula_dsl(dsl).map_err(|e| format!("parse failed: {e:?}"))?;
    let plan = plan_formula_text_diff(&scene, root_eid, dsl)
        .map_err(|e| format!("plan_formula_text_diff failed: {e:?}"))?;
    let Some(ref spawn) = plan.phase_a_spawn else {
        return Err("diff plan must include phase_a_spawn for the 4 trigger nodes".to_owned());
    };
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(spawn) else {
        return Err("phase_a_spawn must decode to SubtreePrefabDocument".to_owned());
    };
    assert!(
        doc.prefab.nodes.len() >= 4,
        "diff plan must spawn at least the 4 trigger nodes, got {}",
        doc.prefab.nodes.len()
    );
    Ok(())
}
