//! Unit and integration tests for s-1112 Formula contact & gaze trigger extraction in `PhysicsWorld`.

use alchemy_protocol::{edit_field_id, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::{
    ColliderShape, ComponentKind, CrdtOp, DualAstKernel, FormulaOp, FormulaTriggerInputs,
    FormulaValueType, OpTimestamp, PropValue, ReadinessMask, Ring1DiscreteEffect,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};

use super::{test_world, PhysicsWorld, MAX_GAZE_DISTANCE_M, MAX_GAZE_EVAL_TARGETS};

fn place_demo_box(world: &mut PhysicsWorld, entity_id: u32, pos: [f64; 3], half_extent: f32) {
    let Some(handle) = world.entity_rows.get(&entity_id).copied() else {
        panic!("demo entity {entity_id} must exist");
    };
    let idx = handle.row_id as usize;
    world.world.curr.world_transforms[idx].position = pos;
    world.world.curr.world_transforms[idx].rotation = [0.0, 0.0, 0.0, 1.0];
    world.world.curr.world_transforms[idx].scale = [1.0, 1.0, 1.0];
    world.world.curr.colliders[idx] = ColliderShape::box_shape([half_extent; 3], [0.0; 3]);
    world.world.curr.readiness[idx].0 |= ReadinessMask::COLLIDER;
}

#[test]
fn gaze_ray_hits_box_within_20m_and_rejects_beyond_20m_and_turned_away() {
    let mut world = test_world();
    place_demo_box(&mut world, 10, [0.0, 0.0, -5.0], 0.5);
    world.set_user_root_pose_for_test(0, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);

    let occupied = [Some("u0".to_owned()), None];
    let mut out = Vec::new();

    // 1) Box at z = -5.0 (within 20m) along -Z -> hit.
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert_eq!(out, vec![10]);

    // 2) Turn participant 90 degrees around Y (facing -X) -> miss.
    let half_angle = std::f32::consts::FRAC_PI_4;
    world.set_user_root_pose_for_test(
        0,
        [0.0, 0.0, 0.0],
        [0.0, half_angle.sin(), 0.0, half_angle.cos()],
    );
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert!(out.is_empty(), "turned away participant must not hit box");

    // 3) Face -Z again, move box beyond MAX_GAZE_DISTANCE_M (20.0m) -> miss.
    world.set_user_root_pose_for_test(0, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
    place_demo_box(
        &mut world,
        10,
        [0.0, 0.0, -(MAX_GAZE_DISTANCE_M as f64 + 1.5)],
        0.5,
    );
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert!(
        out.is_empty(),
        "target beyond MAX_GAZE_DISTANCE_M ({MAX_GAZE_DISTANCE_M}m) must not hit"
    );
}

#[test]
fn gaze_ray_fails_closed_on_non_finite_or_zero_quaternion_and_skips_self() {
    let mut world = test_world();
    place_demo_box(&mut world, 10, [0.0, 0.0, -3.0], 0.5);
    let occupied = [Some("u0".to_owned())];
    let mut out = Vec::new();

    // Zero quaternion -> fail-closed (no hit).
    world.set_user_root_pose_for_test(0, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]);
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert!(out.is_empty());

    // NaN quaternion -> fail-closed (no hit).
    world.set_user_root_pose_for_test(0, [0.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0, 1.0]);
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert!(out.is_empty());

    // Valid quaternion, targeting own user_root entity -> self-hit excluded.
    world.set_user_root_pose_for_test(0, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
    let self_eid = PhysicsWorld::user_root_entity_id(0);
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[self_eid], &mut out);
    assert!(
        out.is_empty(),
        "participant must not self-hit own user_root"
    );

    // Target with degenerate zero quaternion -> fail-closed (no hit).
    let Some(handle) = world.entity_rows.get(&10).copied() else {
        panic!("demo entity 10 must exist");
    };
    world.world.curr.world_transforms[handle.row_id as usize].rotation = [0.0, 0.0, 0.0, 0.0];
    world.collect_gazed_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert!(
        out.is_empty(),
        "target with zero quaternion must fail closed"
    );
}

#[test]
fn gaze_ray_enforces_max_eval_targets_cap() {
    let mut world = test_world();
    place_demo_box(&mut world, 10, [0.0, 0.0, -4.0], 0.5);
    world.set_user_root_pose_for_test(0, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
    let occupied = [Some("u0".to_owned())];
    let mut out = Vec::new();

    // Put MAX_GAZE_EVAL_TARGETS dummy IDs before real entity 10 -> 10 is past the cap.
    let mut targets: Vec<u32> = (50_000..(50_000 + MAX_GAZE_EVAL_TARGETS as u32)).collect();
    targets.push(10);
    world.collect_gazed_entities_into(&occupied, occupied.len(), &targets, &mut out);
    assert!(
        out.is_empty(),
        "target past MAX_GAZE_EVAL_TARGETS ({MAX_GAZE_EVAL_TARGETS}) must not be evaluated"
    );
}

#[test]
fn contact_extraction_detects_overlap_clears_on_separation_and_ignores_unoccupied_slots() {
    let mut world = test_world();
    // Place target box 10 at (0, 20, -2) away from other demo boxes to isolate contact test.
    place_demo_box(&mut world, 10, [0.0, 20.0, -2.0], 0.5);
    world.set_user_root_pose_for_test(0, [0.0, 20.0, -2.0], [0.0, 0.0, 0.0, 1.0]);

    let mut out = Vec::new();

    // Unoccupied slot 0 overlapping box 10 MUST NOT report contact.
    let unoccupied: [Option<String>; 2] = [None, None];
    world.collect_contacted_entities_into(&unoccupied, unoccupied.len(), &[10], &mut out);
    assert!(
        out.is_empty(),
        "unoccupied user_root collider must not trigger contact"
    );

    // Occupied slot 0 overlapping box 10 -> reports contact.
    let occupied = [Some("u0".to_owned()), None];
    world.collect_contacted_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert_eq!(
        out,
        vec![10],
        "occupied overlapping user_root and box must report contact"
    );

    // Separate participant 0 far away from box 10 -> contact clears.
    world.set_user_root_pose_for_test(0, [10.0, 20.0, 10.0], [0.0, 0.0, 0.0, 1.0]);
    world.collect_contacted_entities_into(&occupied, occupied.len(), &[10], &mut out);
    assert!(
        out.is_empty(),
        "separated user_root and box must not report contact"
    );
}

#[test]
fn contact_extraction_detects_avbd_body_body_contact_after_step() {
    let mut world = test_world();
    // Stack demo box 11 directly on top of demo box 10 and step physics so AVBD generates contacts.
    place_demo_box(&mut world, 10, [0.0, 0.5, -5.0], 0.5);
    place_demo_box(&mut world, 11, [0.0, 1.48, -5.0], 0.5);
    for _ in 0..5 {
        let _ = world.step_dt(1.0 / 60.0);
    }

    let unoccupied: [Option<String>; 1] = [None];
    let mut out = Vec::new();
    world.collect_contacted_entities_into(&unoccupied, unoccupied.len(), &[10, 11], &mut out);
    assert!(
        out.contains(&10) && out.contains(&11),
        "stacked rigid bodies must report body-body contact after step_dt, got {out:?}"
    );
}

#[test]
fn host_contact_and_gaze_pipeline_respects_ring1_rate_limit_locked_and_deleted_entity_guards() {
    let mut world = test_world();
    place_demo_box(&mut world, 10, [0.0, 20.0, -4.0], 0.5);
    world.set_user_root_pose_for_test(0, [0.0, 20.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
    let occupied = [Some("u0".to_owned())];

    let mut led = crate::live_edit::LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Sensor".into()));
    assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "Door".into()));
    assert!(led.note_spawn_with_parent(21, 0, SCENE_FLAG_LOCKED, [1.0; 4], "LockedDoor".into()));

    let mut lamport = 10u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };

    let store = led.store_mut();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 100,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 100,
            component_id: 1000,
            kind: ComponentKind::FormulaRoot,
            ts: next_ts(),
        })
        .is_success());
    for (slot, cid, op) in [
        (101, 1001, FormulaOp::Const),
        (102, 1002, FormulaOp::Const),
        (103, 1003, FormulaOp::OnGazeEnter),
        (104, 1004, FormulaOp::SetNodeActive),
        (105, 1005, FormulaOp::OnGazeExit),
        (106, 1006, FormulaOp::SetNodeActive),
        (107, 1007, FormulaOp::OnContactEnter),
        (108, 1008, FormulaOp::SetNodeActive),
    ] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node: slot,
                parent: Some(100),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: slot,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
                value: PropValue::U32(FormulaValueType::Bool as u32),
                ts: next_ts(),
            })
            .is_success());
    }
    for (cid, key, val) in [
        (
            1001,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(1),
        ),
        (
            1002,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(0),
        ),
        (
            1003,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(10),
        ),
        (
            1004,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(1003),
        ),
        (
            1004,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1001),
        ),
        (
            1004,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            PropValue::EntityRef(20),
        ),
        (
            1005,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(10),
        ),
        (
            1006,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(1005),
        ),
        (
            1006,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1002),
        ),
        (
            1006,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            PropValue::EntityRef(20),
        ),
        (
            1007,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(10),
        ),
        (
            1008,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(1007),
        ),
        (
            1008,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1002),
        ),
        (
            1008,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            PropValue::EntityRef(21),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: key,
                value: val,
                ts: next_ts(),
            })
            .is_success());
    }

    let mut kernel = DualAstKernel::new();
    let mut c_targets = Vec::new();
    let mut g_targets = Vec::new();
    let mut contacted = Vec::new();
    let mut gazed = Vec::new();

    // Baseline tick: looking away & not touching -> 0 effects.
    let q = std::f32::consts::FRAC_1_SQRT_2;
    world.set_user_root_pose_for_test(0, [0.0, 20.0, 0.0], [0.0, q, 0.0, q]);
    kernel.collect_active_trigger_targets(led.store(), &mut c_targets, &mut g_targets);
    world.collect_contacted_entities_into(&occupied, occupied.len(), &c_targets, &mut contacted);
    world.collect_gazed_entities_into(&occupied, occupied.len(), &g_targets, &mut gazed);
    let out0 = kernel.step_split_with_triggers(
        led.store(),
        1.0 / 60.0,
        FormulaTriggerInputs {
            grabbed_entities: &[],
            contacted_entities: &contacted,
            gazed_entities: &gazed,
        },
    );
    assert!(out0.ring1.is_empty());

    // Look at entity 10 AND overlap entity 10 -> OnGazeEnter(20) accepted, OnContactEnter(21 LOCKED) blocked by ACL.
    world.set_user_root_pose_for_test(0, [0.0, 20.0, -4.0], [0.0, 0.0, 0.0, 1.0]);
    world.collect_contacted_entities_into(&occupied, occupied.len(), &c_targets, &mut contacted);
    world.collect_gazed_entities_into(&occupied, occupied.len(), &g_targets, &mut gazed);
    let out1 = kernel.step_split_with_triggers(
        led.store(),
        1.0 / 60.0,
        FormulaTriggerInputs {
            grabbed_entities: &[],
            contacted_entities: &contacted,
            gazed_entities: &gazed,
        },
    );
    assert!(out1.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 20,
        active: true,
    }));
    assert!(out1.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 21,
        active: false,
    }));
    let effects: Vec<(Ring1DiscreteEffect, u32)> = out1
        .ring1
        .iter()
        .cloned()
        .zip(out1.ring1_sources.iter().copied())
        .collect();
    for (eff, src) in effects {
        let logic_eff = match eff {
            Ring1DiscreteEffect::SetNodeActive { entity_id, active } => {
                alchemy_shared_sim::LogicEffect::SetNodeActive { entity_id, active }
            }
            other => panic!("unexpected Ring1 effect: {other:?}"),
        };
        let applied = led.apply_logic_ring1_effect(&logic_eff, src);
        match eff {
            Ring1DiscreteEffect::SetNodeActive { entity_id: 21, .. } => {
                assert!(
                    applied.is_none(),
                    "SCENE_FLAG_LOCKED entity must reject Ring 1 write"
                );
            }
            Ring1DiscreteEffect::SetNodeActive { entity_id: 20, .. } => {
                assert!(
                    applied.is_some(),
                    "unlocked entity 20 must accept Ring 1 write"
                );
            }
            _ => {}
        }
    }

    // Ring 1 rate-limit check: rapidly toggle gaze 30 times within < 1.0s -> total emitted <= MAX_RING1_WRITES_PER_SEC_PER_COMPONENT.
    let mut emitted_total = 1usize;
    for i in 0..30 {
        let gazing = i % 2 == 1;
        let out = kernel.step_split_with_triggers(
            led.store(),
            1.0 / 60.0,
            FormulaTriggerInputs {
                grabbed_entities: &[],
                contacted_entities: &[],
                gazed_entities: if gazing { &[10] } else { &[] },
            },
        );
        emitted_total += out.ring1.len();
    }
    assert_eq!(
        emitted_total, MAX_RING1_WRITES_PER_SEC_PER_COMPONENT as usize,
        "Ring 1 rate limit must fire up to and cap at writes/sec ceiling (got {emitted_total})"
    );

    // Deleted entity guard: despawn source entity 10 -> OnGazeExit must NOT fire.
    let _ = led.note_despawn(10);
    let out_deleted =
        kernel.step_split_with_triggers(led.store(), 1.0 / 60.0, FormulaTriggerInputs::default());
    assert!(
        out_deleted.ring1.is_empty(),
        "despawned source_entity must not fire OnGazeExit/OnContactExit"
    );
}
