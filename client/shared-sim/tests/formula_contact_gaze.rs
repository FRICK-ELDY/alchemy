//! Integration tests for s-1112: Formula contact & gaze impulse triggers
//! (`OnContactEnter`, `OnContactExit`, `OnGazeEnter`, `OnGazeExit`),
//! covering NodeCatalog, FormulaConnect, Formula DSL roundtrip, and DualAstKernel edge semantics.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    can_bind_external_ref, can_connect_port, complete_dsl_symbols, format_formula_dsl,
    format_node_insert_text, format_node_signature, formula_catalog_entry, parse_formula_dsl,
    ComponentId, ComponentKind, CrdtOp, DualAstKernel, EntityId, FormulaExternalRef,
    FormulaFieldChannel, FormulaGraph, FormulaGraphNode, FormulaGraphRoot, FormulaInputPort,
    FormulaOp, FormulaOutputPort, FormulaTriggerInputs, FormulaValue, FormulaValueType, NodeDomain,
    OpTimestamp, PropValue, Ring1DiscreteEffect, SceneStore, FORMULA_ROOT_SCHEMA_VERSION_V1,
    MAX_TRIGGER_ENTITIES_PER_TICK,
};

struct KernelTestBuilder {
    store: SceneStore,
    lamport: u64,
}

impl KernelTestBuilder {
    fn new() -> Self {
        Self {
            store: SceneStore::new(),
            lamport: 0,
        }
    }

    fn ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp {
            lamport: self.lamport,
            actor_id: 1,
        }
    }

    fn spawn(&mut self, eid: EntityId, parent: Option<EntityId>) {
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent,
                ts,
            })
            .is_success());
    }

    fn attach(&mut self, owner: EntityId, cid: ComponentId, kind: ComponentKind) {
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::AttachComponent {
                owner,
                component_id: cid,
                kind,
                ts,
            })
            .is_success());
    }

    fn set_prop(&mut self, cid: ComponentId, prop_key: u32, value: PropValue) {
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key,
                value,
                ts,
            })
            .is_success());
    }

    fn add_formula_root(&mut self, root_eid: EntityId, root_cid: ComponentId) {
        self.spawn(root_eid, None);
        self.attach(root_eid, root_cid, ComponentKind::FormulaRoot);
    }

    fn add_formula_node(
        &mut self,
        root_eid: EntityId,
        slot_eid: EntityId,
        cid: ComponentId,
        op: FormulaOp,
        vt: FormulaValueType,
    ) {
        self.spawn(slot_eid, Some(root_eid));
        self.attach(slot_eid, cid, ComponentKind::FormulaNode);
        self.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_OP,
            PropValue::U32(op as u32),
        );
        self.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(vt as u32),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn wire_trigger_set_active(
        &mut self,
        root_eid: EntityId,
        trig_slot: EntityId,
        trig_cid: ComponentId,
        op: FormulaOp,
        source_entity: EntityId,
        act_slot: EntityId,
        act_cid: ComponentId,
        bool_const_cid: ComponentId,
        target_entity: EntityId,
    ) {
        self.add_formula_node(root_eid, trig_slot, trig_cid, op, FormulaValueType::Bool);
        self.set_prop(
            trig_cid,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(source_entity),
        );
        self.add_formula_node(
            root_eid,
            act_slot,
            act_cid,
            FormulaOp::SetNodeActive,
            FormulaValueType::Bool,
        );
        self.set_prop(
            act_cid,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(trig_cid),
        );
        self.set_prop(
            act_cid,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(bool_const_cid),
        );
        self.set_prop(
            act_cid,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            PropValue::EntityRef(target_entity),
        );
    }
}

fn make_graph_node(
    cid: ComponentId,
    eid: EntityId,
    root: EntityId,
    op: FormulaOp,
    vt: FormulaValueType,
) -> FormulaGraphNode {
    FormulaGraphNode {
        component_id: cid,
        owner_entity_id: eid,
        root_entity_id: root,
        enabled: true,
        name: format!("n_{cid}"),
        op,
        value_type: vt,
        in_a: 0,
        in_b: 0,
        in_c: 0,
        impulse_in: 0,
        impulse_in_slot: 0,
        source_entity: 0,
        source_field_id: 0,
        target_entity: 0,
        target_component: 0,
        target_field_id: 0,
        field_channel: FormulaFieldChannel::Whole,
        const_value: FormulaValue::default(),
    }
}

#[test]
fn catalog_and_connect_support_contact_and_gaze_triggers() {
    let ops = [
        (FormulaOp::OnContactEnter, "contact_enter"),
        (FormulaOp::OnContactExit, "contact_exit"),
        (FormulaOp::OnGazeEnter, "gaze_enter"),
        (FormulaOp::OnGazeExit, "gaze_exit"),
    ];

    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 42,
            parent: None,
            ts: OpTimestamp::new(1, 1),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 42,
            component_id: 99,
            kind: ComponentKind::BoxMesh,
            ts: OpTimestamp::new(2, 1),
        })
        .is_success());

    for (op, keyword) in ops {
        assert!(op.is_impulse_trigger());
        let entry = formula_catalog_entry(op);
        assert!(entry.inputs.is_empty());
        assert_eq!(entry.outputs.len(), 1);
        assert!(format_node_signature(entry).contains(keyword));
        assert!(format_node_insert_text(entry).contains(keyword));
        let completions = complete_dsl_symbols(NodeDomain::Formula, keyword, 16);
        assert!(completions.iter().any(|c| c.label.contains(keyword)));

        let root = FormulaGraphRoot {
            root_component_id: 100,
            root_entity_id: 10,
            unpacked: true,
            enabled: true,
            schema_version: FORMULA_ROOT_SCHEMA_VERSION_V1,
        };
        let n_trigger = make_graph_node(101, 11, 10, op, FormulaValueType::Bool);
        let n_action = make_graph_node(
            102,
            12,
            10,
            FormulaOp::SetNodeActive,
            FormulaValueType::Bool,
        );
        let graph = FormulaGraph::from_parts(
            vec![root],
            vec![n_trigger, n_action],
            Vec::new(),
            Vec::new(),
            false,
        );

        assert!(can_connect_port(
            &graph,
            101,
            FormulaOutputPort::ImpulseOut,
            102,
            FormulaInputPort::ImpulseIn,
        )
        .is_ok());
        assert!(can_bind_external_ref(&store, &graph, 101, FormulaExternalRef::Entity(42)).is_ok());
        assert!(can_bind_external_ref(
            &store,
            &graph,
            101,
            FormulaExternalRef::Component {
                owner_entity_id: 42,
                component_id: 99,
                kind: ComponentKind::BoxMesh,
            },
        )
        .is_err());
    }
}

#[test]
fn dsl_parse_format_roundtrip_all_four_triggers() -> Result<(), String> {
    let source = r#"
bind target_a = entity(100);
bind target_b = entity(200);
bind sensor_gaze = entity(77);

on contact_enter(entity(42)) {
    set target_a.NODE_ACTIVE = true;
}
on contact_exit(entity(42)) {
    set target_a.NODE_ACTIVE = false;
}
on gaze_enter(sensor_gaze) {
    set target_b.NODE_ACTIVE = true;
}
on gaze_exit(sensor_gaze) {
    set target_b.NODE_ACTIVE = false;
}
"#;
    let ast = parse_formula_dsl(source).map_err(|e| format!("initial parse failed: {e:?}"))?;
    assert!(ast.nodes.iter().any(|n| n.op == FormulaOp::OnContactEnter));
    assert!(ast.nodes.iter().any(|n| n.op == FormulaOp::OnContactExit));
    assert!(ast.nodes.iter().any(|n| n.op == FormulaOp::OnGazeEnter));
    assert!(ast.nodes.iter().any(|n| n.op == FormulaOp::OnGazeExit));

    let formatted = format_formula_dsl(&ast);
    let reparsed =
        parse_formula_dsl(&formatted).map_err(|e| format!("reparse failed: {e:?}\n{formatted}"))?;
    assert_eq!(ast, reparsed, "parse(format(ast)) must equal Ok(ast)");
    Ok(())
}

#[test]
fn kernel_contact_and_gaze_edges_and_baseline_suppression() {
    let mut b = KernelTestBuilder::new();
    for eid in [42u32, 77, 500, 501] {
        b.spawn(eid, None);
    }
    b.add_formula_root(100, 1000);

    // Const true (1001) / false (1002)
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.add_formula_node(100, 102, 1002, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );

    b.wire_trigger_set_active(
        100,
        110,
        1010,
        FormulaOp::OnContactEnter,
        42,
        111,
        1011,
        1001,
        500,
    );
    b.wire_trigger_set_active(
        100,
        112,
        1012,
        FormulaOp::OnContactExit,
        42,
        113,
        1013,
        1002,
        500,
    );
    b.wire_trigger_set_active(
        100,
        114,
        1014,
        FormulaOp::OnGazeEnter,
        77,
        115,
        1015,
        1001,
        501,
    );
    b.wire_trigger_set_active(
        100,
        116,
        1016,
        FormulaOp::OnGazeExit,
        77,
        117,
        1017,
        1002,
        501,
    );

    let mut kernel = DualAstKernel::new();
    let mut contact_targets = Vec::new();
    let mut gaze_targets = Vec::new();
    kernel.collect_active_trigger_targets(&b.store, &mut contact_targets, &mut gaze_targets);
    assert_eq!(contact_targets, vec![42]);
    assert_eq!(gaze_targets, vec![77]);

    let active_inputs = FormulaTriggerInputs {
        grabbed_entities: &[],
        contacted_entities: &[42],
        gazed_entities: &[77],
    };

    // Tick 1 (initial baseline): already contacted (42) and gazed (77) -> MUST NOT fire.
    let out1 = kernel.step_split_with_triggers(&b.store, 1.0 / 60.0, active_inputs);
    assert!(out1.ring1.is_empty(), "baseline must suppress edges");

    // Tick 2: still contacted & gazed -> no edge.
    let out2 = kernel.step_split_with_triggers(&b.store, 1.0 / 60.0, active_inputs);
    assert!(out2.ring1.is_empty());

    // Tick 3: release both -> OnContactExit & OnGazeExit fire.
    let out3 =
        kernel.step_split_with_triggers(&b.store, 1.0 / 60.0, FormulaTriggerInputs::default());
    assert_eq!(out3.ring1.len(), 2);
    assert!(out3.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 500,
        active: false,
    }));
    assert!(out3.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 501,
        active: false,
    }));

    // Tick 4: re-enter both -> OnContactEnter & OnGazeEnter fire.
    let out4 = kernel.step_split_with_triggers(&b.store, 1.0 / 60.0, active_inputs);
    assert_eq!(out4.ring1.len(), 2);
    assert!(out4.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 500,
        active: true,
    }));
    assert!(out4.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 501,
        active: true,
    }));

    // Handover simulation: export & import into fresh kernel while contact+gaze remain true.
    let exported = kernel.export_runtime_state();
    let mut restored = DualAstKernel::new();
    restored.import_runtime_state(exported);
    let out_after = restored.step_split_with_triggers(&b.store, 1.0 / 60.0, active_inputs);
    assert!(
        out_after.ring1.is_empty(),
        "handover with unchanged contact/gaze must not re-fire edges"
    );
}

#[test]
fn kernel_clamps_trigger_inputs_to_max_entities_per_tick() {
    let mut b = KernelTestBuilder::new();
    let target_beyond_cap = (MAX_TRIGGER_ENTITIES_PER_TICK as u32) + 10;
    b.spawn(target_beyond_cap, None);
    b.spawn(600, None);
    b.add_formula_root(100, 1000);
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.wire_trigger_set_active(
        100,
        110,
        1010,
        FormulaOp::OnContactEnter,
        target_beyond_cap,
        111,
        1011,
        1001,
        600,
    );

    let mut kernel = DualAstKernel::new();
    let out1 =
        kernel.step_split_with_triggers(&b.store, 1.0 / 60.0, FormulaTriggerInputs::default());
    assert!(out1.ring1.is_empty());

    let mut huge: Vec<u32> = (1..=(MAX_TRIGGER_ENTITIES_PER_TICK as u32)).collect();
    huge.push(target_beyond_cap);
    let out2 = kernel.step_split_with_triggers(
        &b.store,
        1.0 / 60.0,
        FormulaTriggerInputs {
            grabbed_entities: &[],
            contacted_entities: &huge,
            gazed_entities: &[],
        },
    );
    assert!(
        out2.ring1.is_empty(),
        "entity past MAX_TRIGGER_ENTITIES_PER_TICK cap must be ignored"
    );
}
