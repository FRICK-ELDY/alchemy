//! Integration tests for Dual-AST s-910 Formula Dataflow / Impulse 2-lane SoA kernel.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, DualAstKernel, DualAstRuntimeState, EntityId,
    FormulaFieldChannel, FormulaNodeRuntimeState, FormulaOp, FormulaValue, FormulaValueType,
    OpTimestamp, PropValue, Ring1DiscreteEffect, SceneStore, VolatileRing2Effect, LOGIC_SCALAR_MAX,
    MAX_IMPULSE_STEPS_PER_TICK, MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};

struct TestBuilder {
    store: SceneStore,
    lamport: u64,
}

impl TestBuilder {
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

    fn set_enabled(&mut self, cid: ComponentId, enabled: bool) {
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentEnabled {
                component_id: cid,
                enabled,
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
}

#[test]
fn dataflow_arithmetic_lerp_clamp_select_vec3_quat_and_determinism() {
    let mut b = TestBuilder::new();
    b.add_formula_root(100, 1000);

    // Const a = 2.0, b = 10.0, t = 0.5 -> Lerp = 6.0 -> Clamp(6.0, 0.0, 5.0) = 5.0
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([2.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 102, 1002, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([10.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 103, 1003, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.5, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 104, 1004, FormulaOp::Lerp, FormulaValueType::F32);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_IN_C,
        PropValue::ComponentRef(1003),
    );

    b.add_formula_node(100, 105, 1005, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([5.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 107, 1007, FormulaOp::Clamp, FormulaValueType::F32);
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1005),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_C,
        PropValue::ComponentRef(1006),
    );

    // MakeVec3(2.0, 5.0, 10.0) -> ExtractChannel(Y) = 5.0
    b.add_formula_node(100, 108, 1008, FormulaOp::MakeVec3, FormulaValueType::Vec3);
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1007),
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_IN_C,
        PropValue::ComponentRef(1002),
    );

    b.add_formula_node(
        100,
        109,
        1009,
        FormulaOp::ExtractChannel,
        FormulaValueType::F32,
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1008),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(FormulaFieldChannel::Y as u32),
    );

    // Gt(5.0, 2.0) = true -> Select(true, 10.0, 2.0) = 10.0
    b.add_formula_node(100, 110, 1010, FormulaOp::Gt, FormulaValueType::Bool);
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1009),
    );
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1001),
    );

    b.add_formula_node(100, 111, 1011, FormulaOp::Select, FormulaValueType::F32);
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1010),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IN_C,
        PropValue::ComponentRef(1001),
    );

    // MakeQuat(axis = Vec3(0, 1, 0), angle = 0.0) -> [0, 0, 0, 1]
    b.add_formula_node(100, 112, 1012, FormulaOp::Const, FormulaValueType::Vec3);
    b.set_prop(
        1012,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.0, 1.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 113, 1013, FormulaOp::MakeQuat, FormulaValueType::Quat);
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1012),
    );
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1005),
    );

    let mut k1 = DualAstKernel::new();
    let mut k2 = DualAstKernel::new();
    let _ = k1.step_split(&b.store, 1.0 / 60.0);
    let _ = k2.step_split(&b.store, 1.0 / 60.0);

    assert_eq!(k1.export_runtime_state(), k2.export_runtime_state());
    assert_eq!(
        k1.formula_node_state(1004).and_then(|s| s.value),
        Some(FormulaValue::F32(6.0))
    );
    assert_eq!(
        k1.formula_node_state(1007).and_then(|s| s.value),
        Some(FormulaValue::F32(5.0))
    );
    assert_eq!(
        k1.formula_node_state(1009).and_then(|s| s.value),
        Some(FormulaValue::F32(5.0))
    );
    assert_eq!(
        k1.formula_node_state(1011).and_then(|s| s.value),
        Some(FormulaValue::F32(10.0))
    );
    assert_eq!(
        k1.formula_node_state(1013).and_then(|s| s.value),
        Some(FormulaValue::Quat([0.0, 0.0, 0.0, 1.0]))
    );
}

#[test]
fn impulse_button_toggle_grab_start_end_timer_pulse_and_set_field() {
    let mut b = TestBuilder::new();
    b.spawn(10, None);
    b.attach(10, 500, ComponentKind::Button);
    b.set_prop(500, edit_field_id::UI_BUTTON_PULSE, PropValue::U32(0));
    b.spawn(20, None); // Door
    b.spawn(30, None); // Grabbable object + BoxMesh
    b.attach(30, 501, ComponentKind::BoxMesh);
    b.set_prop(
        501,
        edit_field_id::BOX_MESH_SIZE,
        PropValue::F32x3([1.0, 1.0, 1.0]),
    );
    b.spawn(40, None); // Timer target
    b.spawn(50, None); // Pulse target

    b.add_formula_root(100, 1000);
    // Toggle circuit: StateVar(door_open=false) -> Not -> SetVar <- OnButtonPress -> SetNodeActive(20)
    b.add_formula_node(100, 101, 1001, FormulaOp::StateVar, FormulaValueType::Bool);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(100, 102, 1002, FormulaOp::Not, FormulaValueType::Bool);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.add_formula_node(
        100,
        103,
        1003,
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(500),
    );
    b.add_formula_node(100, 104, 1004, FormulaOp::SetVar, FormulaValueType::Bool);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1003),
    );
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1001),
    );
    b.add_formula_node(
        100,
        105,
        1005,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(20),
    );

    // OnGrabStart(30) -> SetField(BoxMesh(501).BOX_MESH_SIZE = [2, 2, 2])
    // OnGrabEnd(30)   -> SetNodeActive(30, false)
    b.add_formula_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::Vec3);
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([2.0, 2.0, 2.0, 0.0]),
    );
    b.add_formula_node(100, 107, 1007, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(
        100,
        108,
        1008,
        FormulaOp::OnGrabStart,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
        PropValue::EntityRef(30),
    );
    b.add_formula_node(100, 109, 1009, FormulaOp::SetField, FormulaValueType::Vec3);
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1006),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1008),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(501),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::BOX_MESH_SIZE),
    );
    b.add_formula_node(100, 110, 1010, FormulaOp::OnGrabEnd, FormulaValueType::Bool);
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
        PropValue::EntityRef(30),
    );
    b.add_formula_node(
        100,
        111,
        1011,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1010),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(30),
    );

    // OnTimer(period=0.25s) -> SetNodeActive(40, false)
    b.add_formula_node(100, 112, 1012, FormulaOp::OnTimer, FormulaValueType::F32);
    b.set_prop(
        1012,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.25, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(
        100,
        113,
        1013,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1012),
    );
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(40),
    );

    // OnPulse -> SetNodeActive(50, false)
    b.add_formula_node(100, 114, 1014, FormulaOp::OnPulse, FormulaValueType::I32);
    b.set_prop(
        1014,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(
        100,
        115,
        1015,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1015,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_prop(
        1015,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1014),
    );
    b.set_prop(
        1015,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(50),
    );

    let mut k = DualAstKernel::new();
    // Tick 1: baseline initialization (dt = 0.1 < 0.25) -> no spurious fires.
    let out1 = k.step_split_with_grabbed(&b.store, 0.1, &[]);
    assert!(out1.ring1.is_empty());
    assert!(k.formula_graph().cycle_nodes.is_empty());

    // Tick 2: Button pressed + Entity 30 grabbed + Pulse incremented (dt = 0.1, accum = 0.2).
    b.set_prop(500, edit_field_id::UI_BUTTON_PULSE, PropValue::U32(1));
    b.set_prop(
        1014,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let out2 = k.step_split_with_grabbed(&b.store, 0.1, &[30]);
    assert!(out2.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 20,
        active: true,
    }));
    assert!(out2.ring1.contains(&Ring1DiscreteEffect::SetComponentProp {
        component_id: 501,
        field_id: edit_field_id::BOX_MESH_SIZE,
        value: PropValue::F32x3([2.0, 2.0, 2.0]),
    }));
    assert!(out2.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 50,
        active: false,
    }));

    // Tick 3: Button pressed again (toggles false) + Entity 30 released (OnGrabEnd) + Timer fires (accum = 0.3 >= 0.25).
    b.set_prop(500, edit_field_id::UI_BUTTON_PULSE, PropValue::U32(2));
    let out3 = k.step_split_with_grabbed(&b.store, 0.1, &[]);
    assert!(out3.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 20,
        active: false,
    }));
    assert!(out3.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 30,
        active: false,
    }));
    assert!(out3.ring1.contains(&Ring1DiscreteEffect::SetNodeActive {
        entity_id: 40,
        active: false,
    }));
}

#[test]
fn fail_closed_on_type_mismatch_div_zero_non_finite_self_rewrite_disabled_and_oob() {
    let mut b = TestBuilder::new();
    b.spawn(10, None);
    b.attach(10, 500, ComponentKind::RigidBody);
    b.attach(10, 501, ComponentKind::Logic);
    b.attach(10, 503, ComponentKind::RectTransform); // non-color F32x4
    b.attach(10, 504, ComponentKind::Slider); // disabled source component
    b.set_prop(504, edit_field_id::SLIDER_VALUE, PropValue::F32(0.8));
    b.set_enabled(504, false);
    b.spawn(11, None);
    b.attach(11, 502, ComponentKind::Light);

    b.add_formula_root(100, 1000);
    // 1. Type mismatch: Bool into Add(F32)
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.add_formula_node(100, 102, 1002, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 103, 1003, FormulaOp::Add, FormulaValueType::F32);
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1002),
    );

    // 2. Division by zero: 10.0 / 0.0
    b.add_formula_node(100, 104, 1004, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([10.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 105, 1005, FormulaOp::Div, FormulaValueType::F32);
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1002),
    );

    // 3. Overflow -> inf
    b.add_formula_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([1_000_000.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 107, 1007, FormulaOp::Mul, FormulaValueType::F32);
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1006),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1006),
    );
    b.add_formula_node(100, 108, 1008, FormulaOp::Mul, FormulaValueType::F32);
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1007),
    );
    b.add_formula_node(100, 109, 1009, FormulaOp::Mul, FormulaValueType::F32);
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1008),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1008),
    );

    // 4. Self-rewrite attempts into Logic(501), FormulaRoot(1000), FormulaNode(1004)
    for (slot_eid, cid, target_cid, field_id) in [
        (110, 1010, 501, edit_field_id::LOGIC_VALUE_A),
        (111, 1011, 1000, edit_field_id::FORMULA_ROOT_ENABLED),
        (112, 1012, 1004, edit_field_id::FORMULA_NODE_CONST_U32),
    ] {
        b.add_formula_node(
            100,
            slot_eid,
            cid,
            FormulaOp::DriveField,
            FormulaValueType::F32,
        );
        b.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1004),
        );
        b.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            PropValue::ComponentRef(target_cid),
        );
        b.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
            PropValue::U32(field_id),
        );
    }

    // 5. Out-of-range mass (-5.0), unknown field_id, Vec3 into non-color F32x4 (RectTransform), disabled read
    b.add_formula_node(100, 113, 1013, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([-5.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 114, 1014, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1014,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1013),
    );
    b.set_prop(
        1014,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(500),
    );
    b.set_prop(
        1014,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::RIGID_BODY_MASS),
    );
    b.add_formula_node(100, 115, 1015, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1015,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1015,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(500),
    );
    b.set_prop(
        1015,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(99_999),
    );
    b.add_formula_node(100, 116, 1016, FormulaOp::Const, FormulaValueType::Vec3);
    b.set_prop(
        1016,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.1, 0.2, 0.3, 0.0]),
    );
    b.add_formula_node(
        100,
        117,
        1017,
        FormulaOp::DriveField,
        FormulaValueType::Vec3,
    );
    b.set_prop(
        1017,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1016),
    );
    b.set_prop(
        1017,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(503),
    );
    b.set_prop(
        1017,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::UI_RECT_ANCHORS),
    );
    b.add_formula_node(
        100,
        118,
        1018,
        FormulaOp::ReadComponentField,
        FormulaValueType::F32,
    );
    b.set_prop(
        1018,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(504),
    );
    b.set_prop(
        1018,
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        PropValue::U32(edit_field_id::SLIDER_VALUE),
    );

    // 6. Healthy sibling graph continues unaffected + Ring 2 clamps to LOGIC_SCALAR_MAX
    b.add_formula_root(200, 2000);
    b.add_formula_node(200, 201, 2001, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        2001,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([5_000.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(200, 202, 2002, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        2002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(2001),
    );
    b.set_prop(
        2002,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(502),
    );
    b.set_prop(
        2002,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_COLOR_RGBA),
    );
    b.set_prop(
        2002,
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(FormulaFieldChannel::W as u32),
    );

    let mut k = DualAstKernel::new();
    let out = k.step_split(&b.store, 1.0 / 60.0);
    assert!(out.ring1.is_empty());
    assert_eq!(
        out.ring2,
        &[VolatileRing2Effect::SetLightIntensityOverride {
            component_id: 502,
            intensity: LOGIC_SCALAR_MAX,
        }]
    );
    assert_eq!(k.formula_node_state(1003).and_then(|s| s.value), None);
    assert_eq!(k.formula_node_state(1005).and_then(|s| s.value), None);
    assert_eq!(k.formula_node_state(1009).and_then(|s| s.value), None);
    assert_eq!(k.formula_node_state(1018).and_then(|s| s.value), None);
}

#[test]
fn generic_registry_read_write_channel_partial_drive_and_ring1_vs_ring2_separation() {
    let mut b = TestBuilder::new();
    b.spawn(10, None);
    b.attach(10, 501, ComponentKind::Checkbox); // Bool
    b.set_prop(501, edit_field_id::CHECKBOX_CHECKED, PropValue::Bool(true));
    b.attach(10, 502, ComponentKind::Slider); // F32Range
    b.set_prop(502, edit_field_id::SLIDER_VALUE, PropValue::F32(0.75));
    b.attach(10, 503, ComponentKind::RigidBody); // U32Enum + F32Positive + F32Range
    b.attach(10, 504, ComponentKind::BoxMesh); // F32x3
    b.set_prop(
        504,
        edit_field_id::BOX_MESH_SIZE,
        PropValue::F32x3([1.0, 2.0, 3.0]),
    );
    b.attach(10, 505, ComponentKind::Light); // ColorRgba
    b.set_prop(
        505,
        edit_field_id::LIGHT_COLOR_RGBA,
        PropValue::F32x4([0.2, 0.4, 0.6, 1.0]),
    );
    b.attach(10, 506, ComponentKind::Material); // MaterialEmissive

    b.add_formula_root(100, 1000);
    // Read Checkbox.CHECKBOX_CHECKED (Bool)
    b.add_formula_node(
        100,
        101,
        1001,
        FormulaOp::ReadComponentField,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(501),
    );
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        PropValue::U32(edit_field_id::CHECKBOX_CHECKED),
    );
    // Read U32Range field (FormulaRoot.FORMULA_ROOT_SCHEMA_VERSION == 1)
    b.add_formula_node(
        100,
        113,
        1013,
        FormulaOp::ReadComponentField,
        FormulaValueType::I32,
    );
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1000),
    );
    b.set_prop(
        1013,
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        PropValue::U32(edit_field_id::FORMULA_ROOT_SCHEMA_VERSION),
    );

    // Read Slider.SLIDER_VALUE (F32) -> Drive Light.LIGHT_COLOR_RGBA.w (Ring 2, no scene_rev)
    b.add_formula_node(
        100,
        102,
        1002,
        FormulaOp::ReadComponentField,
        FormulaValueType::F32,
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(502),
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        PropValue::U32(edit_field_id::SLIDER_VALUE),
    );
    b.add_formula_node(100, 103, 1003, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(505),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_COLOR_RGBA),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(FormulaFieldChannel::W as u32),
    );

    // Partial-channel Ring 1 drive on BoxMesh.BOX_MESH_SIZE.y = 4.5 (preserves X=1.0, Z=3.0)
    b.add_formula_node(100, 104, 1004, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([4.5, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 105, 1005, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(504),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::BOX_MESH_SIZE),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(FormulaFieldChannel::Y as u32),
    );

    // Partial-channel Ring 1 drive on Light.LIGHT_COLOR_RGBA.x = 0.9 (preserves G=0.4, B=0.6, A=1.0)
    b.add_formula_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.9, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 107, 1007, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1006),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(505),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_COLOR_RGBA),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(FormulaFieldChannel::X as u32),
    );

    // U32Enum write: RigidBody.MOTION_TYPE = 1 (Kinematic)
    b.add_formula_node(100, 108, 1008, FormulaOp::Const, FormulaValueType::I32);
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.add_formula_node(100, 109, 1009, FormulaOp::DriveField, FormulaValueType::I32);
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1008),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(503),
    );
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::RIGID_BODY_MOTION_TYPE),
    );

    // Ring 2 MaterialEmissive + DriveTransformDelta
    b.add_formula_node(100, 110, 1010, FormulaOp::Const, FormulaValueType::Vec3);
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([1.0, 0.5, 0.25, 0.0]),
    );
    b.add_formula_node(
        100,
        111,
        1011,
        FormulaOp::DriveField,
        FormulaValueType::Vec3,
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1010),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(506),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::MATERIAL_EMISSIVE_RGBA),
    );
    b.add_formula_node(
        100,
        112,
        1012,
        FormulaOp::DriveTransformDelta,
        FormulaValueType::F32,
    );
    b.set_prop(
        1012,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1012,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(10),
    );

    let mut k = DualAstKernel::new();
    let rev_before = b.store.mutation_rev();
    let out1 = k.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(b.store.mutation_rev(), rev_before);
    assert!(out1.ring1.contains(&Ring1DiscreteEffect::SetComponentProp {
        component_id: 504,
        field_id: edit_field_id::BOX_MESH_SIZE,
        value: PropValue::F32x3([1.0, 4.5, 3.0]),
    }));
    assert!(out1.ring1.contains(&Ring1DiscreteEffect::SetComponentProp {
        component_id: 505,
        field_id: edit_field_id::LIGHT_COLOR_RGBA,
        value: PropValue::F32x4([0.9, 0.4, 0.6, 1.0]),
    }));
    assert!(out1.ring1.contains(&Ring1DiscreteEffect::SetComponentProp {
        component_id: 503,
        field_id: edit_field_id::RIGID_BODY_MOTION_TYPE,
        value: PropValue::U32(1),
    }));
    assert!(out1
        .ring2
        .contains(&VolatileRing2Effect::SetLightIntensityOverride {
            component_id: 505,
            intensity: 0.75,
        }));
    assert!(out1
        .ring2
        .contains(&VolatileRing2Effect::SetMaterialEmissiveOverride {
            component_id: 506,
            emissive_rgb: [1.0, 0.5, 0.25],
        }));
    assert!(out1
        .ring2
        .contains(&VolatileRing2Effect::SetEntityTransformDelta {
            entity_id: 10,
            delta_pos_y: Some(0.75),
            delta_yaw_rad: None,
        }));
    assert_eq!(
        k.formula_node_state(1001).and_then(|s| s.value),
        Some(FormulaValue::Bool(true))
    );
    assert_eq!(
        k.formula_node_state(1013).and_then(|s| s.value),
        Some(FormulaValue::I32(1))
    );

    // Second steady tick: Ring 1 is deduplicated (empty), Ring 2 continues at 60Hz.
    let out2 = k.step_split(&b.store, 1.0 / 60.0);
    assert!(out2.ring1.is_empty());
    assert_eq!(out2.ring2.len(), 3);
}

#[test]
fn ring1_rate_limit_and_impulse_budget_cap_enforced() {
    let mut b = TestBuilder::new();
    b.spawn(10, None);
    b.attach(10, 500, ComponentKind::Button);
    b.set_prop(500, edit_field_id::UI_BUTTON_PULSE, PropValue::U32(0));
    b.spawn(20, None);

    b.add_formula_root(100, 1000);
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.add_formula_node(
        100,
        102,
        1002,
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(500),
    );
    b.add_formula_node(
        100,
        103,
        1003,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(20),
    );

    let mut k = DualAstKernel::new();
    let _ = k.step_split(&b.store, 1.0 / 60.0);

    let mut total_emitted = 0usize;
    for pulse in 1..=10u32 {
        b.set_prop(500, edit_field_id::UI_BUTTON_PULSE, PropValue::U32(pulse));
        let out = k.step_split(&b.store, 1.0 / 60.0);
        total_emitted += out.ring1.len();
    }
    assert_eq!(
        total_emitted,
        MAX_RING1_WRITES_PER_SEC_PER_COMPONENT as usize
    );

    // Fan-out exceeding MAX_IMPULSE_STEPS_PER_TICK (260 SetVar sinks from 1 OnPulse trigger):
    // exactly MAX_IMPULSE_STEPS_PER_TICK StateVars update, and the remaining 4 stay false.
    let mut b2 = TestBuilder::new();
    b2.add_formula_root(100, 1000);
    b2.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::Bool);
    b2.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b2.add_formula_node(100, 102, 1002, FormulaOp::OnPulse, FormulaValueType::I32);
    b2.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    let total_sinks = MAX_IMPULSE_STEPS_PER_TICK + 4;
    for i in 0..total_sinks {
        let sv_eid = 200 + (i as u32) * 2;
        let sv_cid = 2000 + (i as u64) * 2;
        let wr_eid = sv_eid + 1;
        let wr_cid = sv_cid + 1;
        b2.add_formula_node(
            100,
            sv_eid,
            sv_cid,
            FormulaOp::StateVar,
            FormulaValueType::Bool,
        );
        b2.set_prop(
            sv_cid,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(0),
        );
        b2.add_formula_node(
            100,
            wr_eid,
            wr_cid,
            FormulaOp::SetVar,
            FormulaValueType::Bool,
        );
        b2.set_prop(
            wr_cid,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1001),
        );
        b2.set_prop(
            wr_cid,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(1002),
        );
        b2.set_prop(
            wr_cid,
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            PropValue::ComponentRef(sv_cid),
        );
    }
    let mut k2 = DualAstKernel::new();
    let _ = k2.step_split(&b2.store, 1.0 / 60.0);
    b2.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let _ = k2.step_split(&b2.store, 1.0 / 60.0);
    let updated = (0..total_sinks)
        .filter(|&i| {
            let sv_cid = 2000 + (i as u64) * 2;
            k2.formula_node_state(sv_cid).and_then(|s| s.value) == Some(FormulaValue::Bool(true))
        })
        .count();
    assert_eq!(updated, MAX_IMPULSE_STEPS_PER_TICK);
}

#[test]
fn handover_runtime_state_roundtrip_and_non_finite_sanitization() {
    let mut k = DualAstKernel::new();
    let mut formula_states = std::collections::BTreeMap::new();
    formula_states.insert(
        1001,
        FormulaNodeRuntimeState {
            value: Some(FormulaValue::F32(f32::NAN)),
            prev_pulse: 3,
            prev_button_pulse: Some(7),
            prev_grabbed: true,
            timer_accum_sec: -2.0,
            initialized: true,
            last_applied_value: Some(FormulaValue::Vec3([1.0, f32::INFINITY, 0.0])),
            ..Default::default()
        },
    );
    k.import_runtime_state(DualAstRuntimeState {
        states: std::collections::BTreeMap::new(),
        formula_states,
    });
    let exported = k.export_runtime_state();
    let Some(st) = exported.formula_states.get(&1001) else {
        panic!("expected sanitized formula state 1001");
    };
    assert_eq!(st.value, None);
    assert_eq!(st.last_applied_value, None);
    assert_eq!(st.timer_accum_sec, 0.0);
    assert!(st.prev_grabbed);
    assert_eq!(st.prev_button_pulse, Some(7));
}

#[test]
fn fail_closed_on_wired_upstream_error_in_timer_transform_and_disabled_state_var() {
    let mut b = TestBuilder::new();
    b.spawn(10, None);
    b.add_formula_root(100, 1000);

    // Upstream div-by-zero node (1003 = 10.0 / 0.0 -> None)
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([10.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 102, 1002, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 103, 1003, FormulaOp::Div, FormulaValueType::F32);
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1002),
    );

    // 1. OnTimer with wired `in_a = 1003` (failed) must NOT fall back to const 0.0 -> 0.1s!
    b.add_formula_node(100, 104, 1004, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.add_formula_node(100, 105, 1005, FormulaOp::OnTimer, FormulaValueType::F32);
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1003),
    );
    b.add_formula_node(
        100,
        106,
        1006,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1005),
    );
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(10),
    );

    // 2. DriveTransformDelta with valid in_a=1001 and failed in_b=1003 must suppress whole effect.
    b.add_formula_node(
        100,
        107,
        1007,
        FormulaOp::DriveTransformDelta,
        FormulaValueType::F32,
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1003),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(10),
    );

    // 3. SetVar targeting a disabled StateVar must fail closed without mutating or chaining.
    b.add_formula_node(100, 108, 1008, FormulaOp::StateVar, FormulaValueType::Bool);
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.set_enabled(1008, false);
    b.add_formula_node(100, 109, 1009, FormulaOp::OnPulse, FormulaValueType::I32);
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(100, 110, 1010, FormulaOp::SetVar, FormulaValueType::Bool);
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1009),
    );
    b.set_prop(
        1010,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1008),
    );
    b.add_formula_node(
        100,
        111,
        1011,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1008),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1010),
    );
    b.set_prop(
        1011,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(10),
    );

    let mut k = DualAstKernel::new();
    let _ = k.step_split(&b.store, 0.2);
    b.set_prop(
        1009,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    for _ in 0..5 {
        let out = k.step_split(&b.store, 0.2);
        assert!(out.ring1.is_empty());
        assert!(out.ring2.is_empty());
    }
    assert_eq!(
        k.formula_node_state(1008).and_then(|s| s.value),
        Some(FormulaValue::Bool(false))
    );
}

#[test]
fn fail_closed_on_unresolved_upstream_ports_and_disabled_write_target() {
    let mut b = TestBuilder::new();
    b.spawn(10, None);
    b.attach(10, 501, ComponentKind::Light);
    let light_cid = 501;
    b.set_prop(
        light_cid,
        edit_field_id::LIGHT_COLOR_RGBA,
        PropValue::F32x4([1.0, 1.0, 1.0, 1.0]),
    );
    b.set_enabled(light_cid, false);
    b.add_formula_root(100, 1000);

    // 1. OnTimer with wired non-existent upstream `in_a = 99999` (UNRESOLVED_NODE) must NOT fire!
    b.add_formula_node(100, 101, 1001, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.add_formula_node(100, 102, 1002, FormulaOp::OnTimer, FormulaValueType::F32);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(99999),
    );
    b.add_formula_node(
        100,
        103,
        1003,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1002),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(10),
    );

    // 2. DriveTransformDelta with valid in_a and unresolved in_b=99999 must suppress whole effect.
    b.add_formula_node(100, 104, 1004, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([1.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(
        100,
        105,
        1005,
        FormulaOp::DriveTransformDelta,
        FormulaValueType::F32,
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(99999),
    );
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(10),
    );

    // 3. MakeQuat with Vec3 + F32 + unresolved in_c=99999 must NOT match axis-angle branch.
    b.add_formula_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::Vec3);
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.0, 1.0, 0.0, 0.0]),
    );
    b.add_formula_node(100, 107, 1007, FormulaOp::MakeQuat, FormulaValueType::Quat);
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1006),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1007,
        edit_field_id::FORMULA_NODE_IN_C,
        PropValue::ComponentRef(99999),
    );

    // 4. DriveField targeting a disabled Light component must fail closed (no Ring 2 override).
    b.add_formula_node(100, 108, 1008, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(light_cid),
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_COLOR_RGBA),
    );
    b.set_prop(
        1008,
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(FormulaFieldChannel::W as u32),
    );

    let mut k = DualAstKernel::new();
    for _ in 0..5 {
        let out = k.step_split(&b.store, 0.2);
        assert!(out.ring1.is_empty());
        assert!(out.ring2.is_empty());
    }
    assert_eq!(k.formula_node_state(1007).and_then(|s| s.value), None);
}

#[test]
fn ring1_sources_track_formula_root_and_reject_corrupt_context_radial_s940() {
    let mut b = TestBuilder::new();
    // FormulaRoot on entity 10, target Light on entity 20 (inside corrupt ContextRadialRoot 20 missing EDIT_SCOPE_OWNER_SUB),
    // and valid target Light on entity 30.
    b.add_formula_root(10, 100);
    b.spawn(20, None);
    b.attach(20, 200, ComponentKind::ContextRadialRoot);
    b.attach(20, 201, ComponentKind::Light);
    b.spawn(30, None);
    b.attach(30, 301, ComponentKind::Light);

    b.add_formula_node(10, 11, 1001, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([18.0, 0.0, 0.0, 0.0]),
    );

    // Sink 1: targets Light 201 under corrupt ContextRadialRoot -> must be rejected fail-closed.
    b.add_formula_node(10, 12, 1002, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(201),
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_RANGE),
    );

    // Sink 2: targets valid Light 301 -> emits Ring 1 effect with ring1_sources == [10].
    b.add_formula_node(10, 13, 1003, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(301),
    );
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_RANGE),
    );

    let mut k = DualAstKernel::new();
    let out = k.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(out.ring1.len(), 1);
    assert_eq!(out.ring1_sources, &[10]);
    assert_eq!(
        out.ring1[0],
        Ring1DiscreteEffect::SetComponentProp {
            component_id: 301,
            field_id: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(18.0),
        }
    );
}

#[test]
fn cross_formula_root_wiring_blocked_and_rate_budget_isolated_s940() {
    let mut b = TestBuilder::new();
    // Target Light on entity 50.
    b.spawn(50, None);
    b.attach(50, 501, ComponentKind::Light);

    // Privileged FormulaRoot 10: StateVar (1001, initial=1.0) -> DriveField (1002 -> Light 501).
    b.add_formula_root(10, 100);
    b.add_formula_node(10, 11, 1001, FormulaOp::StateVar, FormulaValueType::F32);
    b.set_prop(
        1001,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([1.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(10, 12, 1002, FormulaOp::DriveField, FormulaValueType::F32);
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1001),
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(501),
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_RANGE),
    );

    // Attacker FormulaRoot 20: OnPulse (2001) + Const(99.0, 2002) -> SetVar (2003 -> 1001 in root 10!).
    b.add_formula_root(20, 200);
    b.add_formula_node(20, 21, 2001, FormulaOp::OnPulse, FormulaValueType::I32);
    b.set_prop(
        2001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(20, 22, 2002, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        2002,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([99.0, 0.0, 0.0, 0.0]),
    );
    b.add_formula_node(20, 23, 2003, FormulaOp::SetVar, FormulaValueType::F32);
    b.set_prop(
        2003,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(2001),
    );
    b.set_prop(
        2003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(2002),
    );
    b.set_prop(
        2003,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1001),
    );

    let mut k = DualAstKernel::new();
    // Tick 1: baseline init; Root 10 emits 1.0 to Light 501.
    let out1 = k.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(out1.ring1.len(), 1);
    assert_eq!(out1.ring1_sources, &[10]);
    assert_eq!(
        out1.ring1[0],
        Ring1DiscreteEffect::SetComponentProp {
            component_id: 501,
            field_id: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(1.0),
        }
    );
    // Cross-root feedback edge must NOT exist in FormulaGraph.
    assert!(k.formula_graph().feedback_edges.is_empty());

    // Tick 2: Attacker pulses SetVar targeting root 10's StateVar -> must NOT inject 99.0.
    b.set_prop(
        2001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let out2 = k.step_split(&b.store, 1.0 / 60.0);
    assert!(out2.ring1.is_empty());
    let out3 = k.step_split(&b.store, 1.0 / 60.0);
    assert!(out3.ring1.is_empty());
    assert_eq!(
        k.formula_node_state(1001).and_then(|s| s.value),
        Some(alchemy_shared_sim::FormulaValue::F32(1.0))
    );

    // Rate budget isolation: Root 20 exhausting its per-second budget on Light 501 must not
    // starve Root 10's budget on Light 501.
    b.add_formula_node(20, 24, 2004, FormulaOp::SetField, FormulaValueType::F32);
    b.set_prop(
        2004,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(2001),
    );
    b.set_prop(
        2004,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(2002),
    );
    b.set_prop(
        2004,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(501),
    );
    b.set_prop(
        2004,
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(edit_field_id::LIGHT_RANGE),
    );
    for pulse in 2u32..=20 {
        b.set_prop(
            2001,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(pulse),
        );
        let _ = k.step_split(&b.store, 1.0 / 60.0);
    }
    // Now Root 10 updates its own Const -> DriveField on Light 501 within the same 1s window:
    // Root 10 must still have its own Ring 1 rate budget.
    b.add_formula_node(10, 13, 1003, FormulaOp::Const, FormulaValueType::F32);
    b.set_prop(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([7.5, 0.0, 0.0, 0.0]),
    );
    b.set_prop(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1003),
    );
    let out4 = k.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(out4.ring1.len(), 1);
    assert_eq!(out4.ring1_sources, &[10]);
    assert_eq!(
        out4.ring1[0],
        Ring1DiscreteEffect::SetComponentProp {
            component_id: 501,
            field_id: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(7.5),
        }
    );

    // Corrupt ContextRadialRoot target for Impulse SetNodeActive must be rejected pre-budget.
    b.spawn(60, None);
    b.attach(60, 600, ComponentKind::ContextRadialRoot);
    b.add_formula_node(10, 14, 1004, FormulaOp::OnPulse, FormulaValueType::I32);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(10, 15, 1005, FormulaOp::Const, FormulaValueType::Bool);
    b.set_prop(
        1005,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.add_formula_node(
        10,
        16,
        1006,
        FormulaOp::SetNodeActive,
        FormulaValueType::Bool,
    );
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(1004),
    );
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1005),
    );
    b.set_prop(
        1006,
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(60),
    );
    let _ = k.step_split(&b.store, 1.0 / 60.0);
    b.set_prop(
        1004,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let out5 = k.step_split(&b.store, 1.0 / 60.0);
    assert!(out5.ring1.is_empty());

    // Legacy Logic cross-entity ToggleVariable must be blocked fail-closed.
    b.spawn(70, None);
    b.spawn(71, None);
    b.attach(70, 701, ComponentKind::Logic);
    b.attach(71, 711, ComponentKind::Logic);
    b.set_prop(
        701,
        edit_field_id::LOGIC_KIND,
        PropValue::U32(alchemy_shared_sim::LogicNodeKind::Variable as u32),
    );
    b.set_prop(701, edit_field_id::LOGIC_VALUE_A, PropValue::F32(0.0));
    b.set_prop(
        711,
        edit_field_id::LOGIC_KIND,
        PropValue::U32(alchemy_shared_sim::LogicNodeKind::Switch as u32),
    );
    b.set_prop(
        711,
        edit_field_id::LOGIC_TARGET_COMPONENT,
        PropValue::ComponentRef(701),
    );
    b.set_prop(
        711,
        edit_field_id::LOGIC_TARGET_OP,
        PropValue::U32(alchemy_shared_sim::LogicTargetOp::ToggleVariable as u32),
    );
    let _ = k.step_split(&b.store, 1.0 / 60.0);
    b.set_prop(711, edit_field_id::LOGIC_PULSE, PropValue::U32(1));
    let _ = k.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(k.node_state(701).map(|s| s.output), Some(0.0));
}
