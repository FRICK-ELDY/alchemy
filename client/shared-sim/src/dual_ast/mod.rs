//! Sandboxed deterministic Dual-AST reactive logic kernel (S15).

#![forbid(unsafe_code)]

pub mod ast;
pub mod kernel;

pub use ast::{
    parse_dsl_text, DslParseError, LogicCompareOp, LogicGraph, LogicGraphNode, LogicNodeKind,
    LogicTargetOp, MAX_DSL_TEXT_BYTES, MAX_LOGIC_NODES_PER_TICK,
};
pub use kernel::{
    DualAstKernel, DualAstRuntimeState, DualAstStepOutput, LogicEffect, NodeRuntimeState,
    Ring1DiscreteEffect, VolatileRing2Effect, MAX_LOGIC_EFFECTS_PER_TICK, MAX_LOGIC_OPS_PER_TICK,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::{
        apply_duplicate_plan_sparse, export_subtree_prefab, remap_subtree_prefab, ComponentKind,
        CrdtOp, ExternalRefPolicy, OpTimestamp, PropValue, SceneStore,
    };
    use alchemy_protocol::edit_field_id;

    fn ts(l: u64) -> OpTimestamp {
        OpTimestamp::new(l, 1)
    }

    fn set_prop(store: &mut SceneStore, cid: u64, field_id: u32, val: PropValue, l: u64) {
        let out = store.apply_sparse(CrdtOp::SetComponentProperty {
            component_id: cid,
            prop_key: field_id,
            value: val,
            ts: ts(l),
        });
        assert!(out.is_success(), "set_prop failed: {out:?}");
    }

    #[test]
    fn dual_ast_dsl_text_roundtrip_and_cycle_quarantine() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(10, None));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 10,
                component_id: 101,
                kind: ComponentKind::Logic,
                ts: ts(1),
            })
            .is_success());
        set_prop(
            &mut store,
            101,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(0),
            2,
        );
        set_prop(
            &mut store,
            101,
            edit_field_id::LOGIC_TARGET_ENTITY,
            PropValue::EntityRef(20),
            3,
        );
        set_prop(
            &mut store,
            101,
            edit_field_id::LOGIC_TARGET_COMPONENT,
            PropValue::ComponentRef(201),
            4,
        );
        set_prop(
            &mut store,
            101,
            edit_field_id::LOGIC_VALUE_B,
            PropValue::F32(2.5),
            5,
        );

        let graph = LogicGraph::from_scene_store(&store);
        assert_eq!(graph.nodes.len(), 1);
        assert!(graph.cycle_nodes.is_empty());

        let dsl = graph.to_dsl_text();
        let parsed = parse_dsl_text(&dsl).expect("valid DSL roundtrip");
        assert_eq!(parsed, graph.nodes);

        // Cyclic dependency (301 <-> 302) must be quarantined without infinite loop.
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 10,
                component_id: 301,
                kind: ComponentKind::Logic,
                ts: ts(10),
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 10,
                component_id: 302,
                kind: ComponentKind::Logic,
                ts: ts(11),
            })
            .is_success());
        set_prop(
            &mut store,
            301,
            edit_field_id::LOGIC_SOURCE_COMPONENT,
            PropValue::ComponentRef(302),
            12,
        );
        set_prop(
            &mut store,
            302,
            edit_field_id::LOGIC_SOURCE_COMPONENT,
            PropValue::ComponentRef(301),
            13,
        );
        let cyclic = LogicGraph::from_scene_store(&store);
        assert_eq!(cyclic.cycle_nodes, vec![301, 302]);
        // Non-cyclic node 101 still evaluates cleanly.
        assert_eq!(cyclic.topo_order.len(), 1);
    }

    #[test]
    fn s15_dod_switch_to_light_subtree_duplicate_drives_independently() {
        // Build parent root (10) -> Switch child (11, Logic Switch comp 100)
        //                        -> Lamp child (12, Light comp 200)
        let mut store = SceneStore::new();
        assert!(store.seed_node(10, None));
        assert!(store.seed_node(11, Some(10)));
        assert!(store.seed_node(12, Some(10)));

        // Attach Light (200) to Lamp (12), initially disabled.
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 12,
                component_id: 200,
                kind: ComponentKind::Light,
                ts: ts(1),
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentEnabled {
                component_id: 200,
                enabled: false,
                ts: ts(2),
            })
            .is_success());

        // Attach Switch Logic (100) to Switch (11) wired via EntityRef(12) + ComponentRef(200).
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 11,
                component_id: 100,
                kind: ComponentKind::Logic,
                ts: ts(3),
            })
            .is_success());
        set_prop(
            &mut store,
            100,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Switch as u32),
            4,
        );
        set_prop(
            &mut store,
            100,
            edit_field_id::LOGIC_TARGET_ENTITY,
            PropValue::EntityRef(12),
            5,
        );
        set_prop(
            &mut store,
            100,
            edit_field_id::LOGIC_TARGET_COMPONENT,
            PropValue::ComponentRef(200),
            6,
        );
        set_prop(
            &mut store,
            100,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::ToggleLight as u32),
            7,
        );

        // S11 Duplicate the entire subtree (10 -> 11, 12) with fresh IDs!
        let prefab = export_subtree_prefab(&store, 10).expect("export subtree");
        let mut next_e = 50u32;
        let mut next_c = 500u64;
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
            ts(20),
        )
        .expect("remap duplicate");
        let dup_switch_comp = plan
            .remap
            .component_map
            .iter()
            .find(|&&(old, _)| old == 100)
            .map(|&(_, new)| new)
            .expect("remapped switch comp");
        let dup_light_comp = plan
            .remap
            .component_map
            .iter()
            .find(|&&(old, _)| old == 200)
            .map(|&(_, new)| new)
            .expect("remapped light comp");
        assert_ne!(dup_switch_comp, 100);
        assert_ne!(dup_light_comp, 200);

        assert!(apply_duplicate_plan_sparse(&mut store, &plan));

        let mut kernel = DualAstKernel::new();
        // Initial boot tick initializes Switch states without firing spuriously.
        assert!(kernel.step(&store, 1.0 / 60.0).is_empty());

        // Press ORIGINAL switch (pulse 0 -> 1): must enable ONLY original Light (200).
        set_prop(
            &mut store,
            100,
            edit_field_id::LOGIC_PULSE,
            PropValue::U32(1),
            50,
        );
        let eff_orig = kernel.step(&store, 1.0 / 60.0).to_vec();
        assert_eq!(
            eff_orig,
            vec![LogicEffect::SetComponentEnabled {
                component_id: 200,
                enabled: true,
            }]
        );

        // Idle tick emits nothing (deduplicated).
        assert!(kernel.step(&store, 1.0 / 60.0).is_empty());

        // Press DUPLICATED switch (pulse 0 -> 1): must enable ONLY duplicated Light (dup_light_comp).
        set_prop(
            &mut store,
            dup_switch_comp,
            edit_field_id::LOGIC_PULSE,
            PropValue::U32(1),
            60,
        );
        let eff_dup = kernel.step(&store, 1.0 / 60.0).to_vec();
        assert_eq!(
            eff_dup,
            vec![LogicEffect::SetComponentEnabled {
                component_id: dup_light_comp,
                enabled: true,
            }]
        );

        // Press ORIGINAL switch again (pulse 1 -> 2): turns ONLY original Light (200) back OFF.
        set_prop(
            &mut store,
            100,
            edit_field_id::LOGIC_PULSE,
            PropValue::U32(2),
            70,
        );
        let eff_orig_off = kernel.step(&store, 1.0 / 60.0).to_vec();
        assert_eq!(
            eff_orig_off,
            vec![LogicEffect::SetComponentEnabled {
                component_id: 200,
                enabled: false,
            }]
        );
    }

    #[test]
    fn timer_branch_and_door_driver_pipeline_and_handover_snapshot() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None)); // Timer + Branch
        assert!(store.seed_node(2, None)); // Door

        // Timer (10): period 0.2s
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 1,
                component_id: 10,
                kind: ComponentKind::Logic,
                ts: ts(1),
            })
            .is_success());
        set_prop(
            &mut store,
            10,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Timer as u32),
            2,
        );
        set_prop(
            &mut store,
            10,
            edit_field_id::LOGIC_VALUE_A,
            PropValue::F32(0.2),
            3,
        );

        // Branch (11): Truthy(Timer 10) -> Driver (12): MoveDoorY on Door (2) by +2.0m
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 1,
                component_id: 11,
                kind: ComponentKind::Logic,
                ts: ts(4),
            })
            .is_success());
        set_prop(
            &mut store,
            11,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Branch as u32),
            5,
        );
        set_prop(
            &mut store,
            11,
            edit_field_id::LOGIC_SOURCE_COMPONENT,
            PropValue::ComponentRef(10),
            6,
        );
        set_prop(
            &mut store,
            11,
            edit_field_id::LOGIC_COMPARE_OP,
            PropValue::U32(LogicCompareOp::Truthy as u32),
            7,
        );

        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 2,
                component_id: 12,
                kind: ComponentKind::Logic,
                ts: ts(8),
            })
            .is_success());
        set_prop(
            &mut store,
            12,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Driver as u32),
            9,
        );
        set_prop(
            &mut store,
            12,
            edit_field_id::LOGIC_SOURCE_COMPONENT,
            PropValue::ComponentRef(11),
            10,
        );
        set_prop(
            &mut store,
            12,
            edit_field_id::LOGIC_TARGET_ENTITY,
            PropValue::EntityRef(2),
            11,
        );
        set_prop(
            &mut store,
            12,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::MoveDoorY as u32),
            12,
        );
        set_prop(
            &mut store,
            12,
            edit_field_id::LOGIC_VALUE_B,
            PropValue::F32(2.0),
            13,
        );

        let mut kernel = DualAstKernel::new();
        // Tick 0.1s: initial Door closed (dy = 0.0).
        let e0 = kernel.step(&store, 0.1).to_vec();
        assert_eq!(
            e0,
            vec![LogicEffect::SetEntityTransformDelta {
                entity_id: 2,
                delta_pos_y: Some(0.0),
                delta_yaw_rad: None,
            }]
        );

        // Handover state roundtrip mid-timer!
        let snap = kernel.export_runtime_state();
        let mut kernel2 = DualAstKernel::new();
        kernel2.import_runtime_state(snap);

        // Next 0.11s crosses 0.2s -> Timer flips to 1.0 -> Branch = 1.0 -> Door opens +2.0m!
        let e1 = kernel2.step(&store, 0.11).to_vec();
        assert_eq!(
            e1,
            vec![LogicEffect::SetEntityTransformDelta {
                entity_id: 2,
                delta_pos_y: Some(2.0),
                delta_yaw_rad: None,
            }]
        );
    }

    #[test]
    fn toggle_variable_flips_once_per_tick_and_dsl_rejects_duplicate_ids_and_nan_import() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        assert!(store.seed_node(2, None));
        // Switch (10) --ToggleVariable--> Variable (20) --source--> Driver (30) --ToggleLight--> Light (40)
        for (cid, owner, kind) in [
            (10, 1, ComponentKind::Logic),
            (20, 1, ComponentKind::Logic),
            (30, 1, ComponentKind::Logic),
            (40, 2, ComponentKind::Light),
        ] {
            assert!(store
                .apply_sparse(CrdtOp::AttachComponent {
                    owner,
                    component_id: cid,
                    kind,
                    ts: ts(cid),
                })
                .is_success());
        }
        set_prop(
            &mut store,
            10,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Switch as u32),
            100,
        );
        set_prop(
            &mut store,
            10,
            edit_field_id::LOGIC_TARGET_COMPONENT,
            PropValue::ComponentRef(20),
            101,
        );
        set_prop(
            &mut store,
            10,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::ToggleVariable as u32),
            102,
        );

        set_prop(
            &mut store,
            20,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Variable as u32),
            103,
        );
        set_prop(
            &mut store,
            20,
            edit_field_id::LOGIC_VALUE_A,
            PropValue::F32(0.0),
            104,
        );

        set_prop(
            &mut store,
            30,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Driver as u32),
            105,
        );
        set_prop(
            &mut store,
            30,
            edit_field_id::LOGIC_SOURCE_COMPONENT,
            PropValue::ComponentRef(20),
            106,
        );
        set_prop(
            &mut store,
            30,
            edit_field_id::LOGIC_TARGET_COMPONENT,
            PropValue::ComponentRef(40),
            107,
        );
        set_prop(
            &mut store,
            30,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::ToggleLight as u32),
            108,
        );

        let mut kernel = DualAstKernel::new();
        let _ = kernel.step(&store, 1.0 / 60.0);
        assert_eq!(kernel.node_state(20).unwrap().output, 0.0);

        // Single pulse must toggle Variable 0.0 -> 1.0 (NOT double-toggle back to 0.0) and drive Light ON in the same tick.
        set_prop(
            &mut store,
            10,
            edit_field_id::LOGIC_PULSE,
            PropValue::U32(1),
            200,
        );
        let eff = kernel.step(&store, 1.0 / 60.0).to_vec();
        assert_eq!(kernel.node_state(20).unwrap().output, 1.0);
        assert_eq!(
            eff,
            vec![LogicEffect::SetComponentEnabled {
                component_id: 40,
                enabled: true,
            }]
        );

        // Duplicate component_id in DSL must be rejected.
        let dup_dsl = "(node 10 owner=1 enabled=1 kind=Switch src_e=0 src_c=0 dst_e=0 dst_c=0 op=ToggleLight cmp=Truthy a=0.0 b=1.0 pulse=0)\n(node 10 owner=1 enabled=1 kind=Timer src_e=0 src_c=0 dst_e=0 dst_c=0 op=ToggleLight cmp=Truthy a=1.0 b=1.0 pulse=0)\n";
        assert_eq!(
            parse_dsl_text(dup_dsl),
            Err(DslParseError::DuplicateComponentId(2, 10))
        );

        // Non-finite handover snapshot must be sanitized fail-closed.
        let mut corrupt = kernel.export_runtime_state();
        corrupt.states.insert(
            99,
            NodeRuntimeState {
                output: f32::NAN,
                prev_pulse: 0,
                timer_accum_sec: f32::NAN,
                initialized: true,
                last_applied_output: Some(f32::INFINITY),
            },
        );
        kernel.import_runtime_state(corrupt);
        let sanitized = kernel.node_state(99).unwrap();
        assert_eq!(sanitized.output, 0.0);
        assert_eq!(sanitized.timer_accum_sec, 0.0);
        assert_eq!(sanitized.last_applied_output, None);
    }

    #[test]
    fn continuous_60hz_gimmick_600_ticks_keeps_ring1_clean_and_emits_ring2_s20() {
        let mut store = SceneStore::new();
        assert!(store
            .apply_sparse(CrdtOp::SpawnNode {
                ts: ts(1),
                node: 10,
                parent: None,
            })
            .is_success());
        // Target Light component on entity 10.
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: ts(2),
                component_id: 100,
                owner: 10,
                kind: ComponentKind::Light,
            })
            .is_success());
        // Timer Logic component #200: drives pulsing Light intensity every 0.5s.
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: ts(3),
                component_id: 200,
                owner: 10,
                kind: ComponentKind::Logic,
            })
            .is_success());
        set_prop(
            &mut store,
            200,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Timer as u32),
            4,
        );
        set_prop(
            &mut store,
            200,
            edit_field_id::LOGIC_VALUE_A,
            PropValue::F32(0.5),
            5,
        );
        set_prop(
            &mut store,
            200,
            edit_field_id::LOGIC_VALUE_B,
            PropValue::F32(2.5),
            6,
        );
        set_prop(
            &mut store,
            200,
            edit_field_id::LOGIC_TARGET_COMPONENT,
            PropValue::ComponentRef(100),
            7,
        );
        set_prop(
            &mut store,
            200,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::SetLightIntensity as u32),
            8,
        );

        // Timer Logic component #201: drives door yaw rotation every 0.5s.
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: ts(9),
                component_id: 201,
                owner: 10,
                kind: ComponentKind::Logic,
            })
            .is_success());
        set_prop(
            &mut store,
            201,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Timer as u32),
            10,
        );
        set_prop(
            &mut store,
            201,
            edit_field_id::LOGIC_VALUE_A,
            PropValue::F32(0.5),
            11,
        );
        set_prop(
            &mut store,
            201,
            edit_field_id::LOGIC_VALUE_B,
            PropValue::F32(90.0),
            12,
        );
        set_prop(
            &mut store,
            201,
            edit_field_id::LOGIC_TARGET_ENTITY,
            PropValue::EntityRef(10),
            13,
        );
        set_prop(
            &mut store,
            201,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::RotateDoorYaw as u32),
            14,
        );

        let rev_before = store.mutation_rev();
        let mut kernel = DualAstKernel::new();
        let mut ring1_count = 0usize;
        let mut door_updates = 0usize;
        let mut light_overrides = 0usize;

        for _ in 0..600 {
            let out = kernel.step_split(&store, 1.0 / 60.0);
            ring1_count += out.ring1.len();
            for r2 in out.ring2 {
                match r2 {
                    VolatileRing2Effect::SetEntityTransformDelta {
                        entity_id: 10,
                        delta_yaw_rad: Some(_),
                        ..
                    } => door_updates += 1,
                    VolatileRing2Effect::SetLightIntensityOverride {
                        component_id: 100, ..
                    } => light_overrides += 1,
                    _ => {}
                }
            }
        }

        assert_eq!(
            ring1_count, 0,
            "60Hz continuous gimmick must emit 0 Ring 1 effects"
        );
        assert_eq!(
            store.mutation_rev(),
            rev_before,
            "SceneStore::mutation_rev must not advance"
        );
        assert!(
            door_updates >= 10,
            "expected smooth door updates, got {door_updates}"
        );
        assert!(
            light_overrides >= 10,
            "expected volatile light intensity overrides, got {light_overrides}"
        );
    }
}
