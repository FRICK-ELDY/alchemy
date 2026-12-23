//! Integration tests for s-1057: `If` / `Sequence` / `Delay` Impulse flow control,
//! `MAX_IMPULSE_STEPS_PER_TICK` budget protection, and read-only `Display` value observation.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    eval_formula_display_values, ComponentKind, CrdtOp, DualAstKernel, FormulaGraph, FormulaOp,
    FormulaValue, FormulaValueType, OpTimestamp, PropValue, SceneStore, MAX_DELAY_DURATION_SEC,
    MAX_IMPULSE_STEPS_PER_TICK, MAX_PENDING_DELAYS_PER_NODE,
};

struct Builder {
    store: SceneStore,
    lamport: u64,
}

impl Builder {
    fn new() -> Self {
        Self {
            store: SceneStore::new(),
            lamport: 0,
        }
    }

    fn next_ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp {
            lamport: self.lamport,
            actor_id: 1,
        }
    }

    fn spawn_root(&mut self, eid: u32, cid: u64) {
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: None,
                ts,
            })
            .is_success());
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::FormulaRoot,
                ts,
            })
            .is_success());
    }

    fn spawn_node(
        &mut self,
        root_eid: u32,
        eid: u32,
        cid: u64,
        op: FormulaOp,
        vt: FormulaValueType,
    ) {
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: Some(root_eid),
                ts,
            })
            .is_success());
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts,
            })
            .is_success());
        self.set_comp(
            cid,
            edit_field_id::FORMULA_NODE_OP,
            PropValue::U32(op as u32),
        );
        self.set_comp(
            cid,
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(vt as u32),
        );
    }

    fn set_comp(&mut self, cid: u64, field: u32, val: PropValue) {
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: field,
                value: val,
                ts,
            })
            .is_success());
    }

    fn wire_impulse(&mut self, src_cid: u64, slot: u32, dst_cid: u64) {
        self.set_comp(
            dst_cid,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(src_cid),
        );
        self.set_comp(
            dst_cid,
            edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
            PropValue::U32(slot),
        );
    }
}

#[test]
fn if_branches_true_to_slot_0_and_false_to_slot_1() {
    let mut b = Builder::new();
    b.spawn_root(100, 1000);

    // Trigger: OnPulse (1001), Condition: Const Bool (1002), If (1003)
    // True branch: SetVar (1004) writes Const 10 (1006) -> StateVar (1008)
    // False branch: SetVar (1005) writes Const 20 (1007) -> StateVar (1008)
    b.spawn_node(100, 101, 1001, FormulaOp::OnPulse, FormulaValueType::Bool);
    b.spawn_node(100, 102, 1002, FormulaOp::Const, FormulaValueType::Bool);
    b.spawn_node(100, 103, 1003, FormulaOp::If, FormulaValueType::Bool);
    b.spawn_node(100, 104, 1004, FormulaOp::SetVar, FormulaValueType::I32);
    b.spawn_node(100, 105, 1005, FormulaOp::SetVar, FormulaValueType::I32);
    b.spawn_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::I32);
    b.spawn_node(100, 107, 1007, FormulaOp::Const, FormulaValueType::I32);
    b.spawn_node(100, 108, 1008, FormulaOp::StateVar, FormulaValueType::I32);

    b.set_comp(
        1002,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1002),
    );
    b.wire_impulse(1001, 0, 1003);

    b.set_comp(
        1006,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(10),
    );
    b.set_comp(
        1007,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(20),
    );

    b.set_comp(
        1004,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1006),
    );
    b.set_comp(
        1004,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1008),
    );
    b.wire_impulse(1003, 0, 1004);

    b.set_comp(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_comp(
        1005,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1008),
    );
    b.wire_impulse(1003, 1, 1005);

    let mut kernel = DualAstKernel::new();
    // Baseline tick (no pulse).
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(
        kernel.formula_node_state(1008).and_then(|s| s.value),
        Some(FormulaValue::I32(0))
    );

    // Pulse with cond=true -> slot 0 sets StateVar to 10.
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(
        kernel.formula_node_state(1008).and_then(|s| s.value),
        Some(FormulaValue::I32(10))
    );

    // Flip cond=false and pulse -> slot 1 sets StateVar to 20.
    b.set_comp(
        1002,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(0),
    );
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(2),
    );
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(
        kernel.formula_node_state(1008).and_then(|s| s.value),
        Some(FormulaValue::I32(20))
    );

    // Unconnected condition fails closed (StateVar stays 20).
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(0),
    );
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(3),
    );
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);
    assert_eq!(
        kernel.formula_node_state(1008).and_then(|s| s.value),
        Some(FormulaValue::I32(20))
    );
}

#[test]
fn sequence_completes_slot_0_subchain_before_slot_1_deterministically() {
    let mut b = Builder::new();
    b.spawn_root(100, 1000);

    // OnPulse(1001) -> Sequence(1002)
    //   slot 0: SetVar(1003, writes 1) -> SetVar(1004, writes 2)
    //   slot 1: SetVar(1005, reads StateVar(1009) and writes into StateVar(1010))
    // Because slot 0's entire sub-chain (1003 -> 1004) finishes before slot 1 (1005),
    // StateVar(1010) must observe 2 (not 0 or 1), even when 1005 has a lower/higher CID.
    b.spawn_node(100, 101, 1001, FormulaOp::OnPulse, FormulaValueType::Bool);
    b.spawn_node(100, 102, 1002, FormulaOp::Sequence, FormulaValueType::Bool);
    b.spawn_node(100, 103, 1003, FormulaOp::SetVar, FormulaValueType::I32);
    b.spawn_node(100, 104, 1004, FormulaOp::SetVar, FormulaValueType::I32);
    b.spawn_node(100, 105, 1005, FormulaOp::SetVar, FormulaValueType::I32);
    b.spawn_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::I32);
    b.spawn_node(100, 107, 1007, FormulaOp::Const, FormulaValueType::I32);
    b.spawn_node(100, 109, 1009, FormulaOp::StateVar, FormulaValueType::I32);
    b.spawn_node(100, 110, 1010, FormulaOp::StateVar, FormulaValueType::I32);

    b.set_comp(
        1006,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.set_comp(
        1007,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(2),
    );

    b.wire_impulse(1001, 0, 1002);

    // slot 0: 1003 writes 1 -> 1009, then chains to 1004 which writes 2 -> 1009.
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1006),
    );
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1009),
    );
    b.wire_impulse(1002, 0, 1003);

    b.set_comp(
        1004,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_comp(
        1004,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1009),
    );
    b.wire_impulse(1003, 0, 1004);

    // slot 1: 1005 copies 1009 -> 1010.
    b.set_comp(
        1005,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1009),
    );
    b.set_comp(
        1005,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1010),
    );
    b.wire_impulse(1002, 1, 1005);

    let mut kernel = DualAstKernel::new();
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);

    assert_eq!(
        kernel.formula_node_state(1009).and_then(|s| s.value),
        Some(FormulaValue::I32(2))
    );
    assert_eq!(
        kernel.formula_node_state(1010).and_then(|s| s.value),
        Some(FormulaValue::I32(2)),
        "slot 1 must run only after slot 0's entire sub-chain (1003 -> 1004) completes"
    );
}

#[test]
fn delay_fires_after_duration_enforces_queue_cap_rejects_bad_durations_and_survives_handover() {
    let mut b = Builder::new();
    b.spawn_root(100, 1000);

    // OnPulse(1001) -> Delay(1002, in_a = Const F32 1003) -> SetVar(1004, increments StateVar 1005 via Add 1007)
    b.spawn_node(100, 101, 1001, FormulaOp::OnPulse, FormulaValueType::Bool);
    b.spawn_node(100, 102, 1002, FormulaOp::Delay, FormulaValueType::F32);
    b.spawn_node(100, 103, 1003, FormulaOp::Const, FormulaValueType::F32);
    b.spawn_node(100, 104, 1004, FormulaOp::SetVar, FormulaValueType::I32);
    b.spawn_node(100, 105, 1005, FormulaOp::StateVar, FormulaValueType::I32);
    b.spawn_node(100, 106, 1006, FormulaOp::Const, FormulaValueType::I32);
    b.spawn_node(100, 107, 1007, FormulaOp::Add, FormulaValueType::I32);

    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.5, 0.0, 0.0, 0.0]),
    );
    b.set_comp(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1003),
    );
    b.wire_impulse(1001, 0, 1002);

    b.set_comp(
        1006,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    b.set_comp(
        1007,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1005),
    );
    b.set_comp(
        1007,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(1006),
    );
    b.set_comp(
        1004,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1007),
    );
    b.set_comp(
        1004,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1005),
    );
    b.wire_impulse(1002, 0, 1004);

    let mut kernel = DualAstKernel::new();
    let _ = kernel.step_split(&b.store, 0.1);

    // 1. Reject negative duration fail-closed.
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([-0.5, 0.0, 0.0, 0.0]),
    );
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let _ = kernel.step_split(&b.store, 0.1);
    assert_eq!(
        kernel.formula_node_state(1002).map(|s| s.pending_delay_len),
        Some(0),
        "negative Delay duration must be rejected fail-closed"
    );

    // 2. Reject over-max duration (> MAX_DELAY_DURATION_SEC) fail-closed.
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([MAX_DELAY_DURATION_SEC + 10.0, 0.0, 0.0, 0.0]),
    );
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(2),
    );
    let _ = kernel.step_split(&b.store, 0.1);
    assert_eq!(
        kernel.formula_node_state(1002).map(|s| s.pending_delay_len),
        Some(0)
    );

    // 3. Reject NaN produced by Sqrt(-1.0) fail-closed.
    b.spawn_node(100, 108, 1008, FormulaOp::Sqrt, FormulaValueType::F32);
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([-1.0, 0.0, 0.0, 0.0]),
    );
    b.set_comp(
        1008,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1003),
    );
    b.set_comp(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1008),
    );
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(3),
    );
    let _ = kernel.step_split(&b.store, 0.1);
    assert_eq!(
        kernel.formula_node_state(1002).map(|s| s.pending_delay_len),
        Some(0)
    );

    // Restore valid 0.5s delay.
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([0.5, 0.0, 0.0, 0.0]),
    );
    b.set_comp(
        1002,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1003),
    );

    // 4. Enqueue one 0.5s delay, advance 0.2s (not yet fired), then export/import handover!
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(4),
    );
    let _ = kernel.step_split(&b.store, 0.1);
    assert_eq!(
        kernel.formula_node_state(1002).map(|s| s.pending_delay_len),
        Some(1)
    );
    let _ = kernel.step_split(&b.store, 0.2);
    assert_eq!(
        kernel.formula_node_state(1005).and_then(|s| s.value),
        Some(FormulaValue::I32(0)),
        "must not fire before 0.5s elapses"
    );

    let snapshot = kernel.export_runtime_state();
    let mut incoming = DualAstKernel::new();
    incoming.import_runtime_state(snapshot);
    let _ = incoming.step_split(&b.store, 0.2);
    assert_eq!(
        incoming.formula_node_state(1005).and_then(|s| s.value),
        Some(FormulaValue::I32(0)),
        "0.4s total elapsed, still pending"
    );
    let _ = incoming.step_split(&b.store, 0.15);
    assert_eq!(
        incoming.formula_node_state(1005).and_then(|s| s.value),
        Some(FormulaValue::I32(1)),
        "must fire after remaining delay elapses post-handover"
    );

    // 5. Fixed queue capacity overflow: enqueue MAX_PENDING_DELAYS_PER_NODE + 4 impulses.
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([5.0, 0.0, 0.0, 0.0]),
    );
    for pulse in 5..(5 + MAX_PENDING_DELAYS_PER_NODE as u32 + 4) {
        b.set_comp(
            1001,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(pulse),
        );
        let _ = incoming.step_split(&b.store, 0.01);
    }
    assert_eq!(
        incoming
            .formula_node_state(1002)
            .map(|s| s.pending_delay_len),
        Some(MAX_PENDING_DELAYS_PER_NODE as u8),
        "excess Delay impulses beyond MAX_PENDING_DELAYS_PER_NODE must be dropped fail-closed"
    );
}

#[test]
fn chained_delay_a_to_delay_b_timing_is_independent_of_component_id_order() {
    // Test both cid_a < cid_b and cid_a > cid_b: Delay A (0.1s) -> Delay B (0.1s) -> SetVar.
    // With dt = 0.1s, tick 1 enqueues A, tick 2 matures A and enqueues B (must NOT fire B on tick 2),
    // tick 3 matures B and executes SetVar.
    for &(cid_a, cid_b) in &[(1002u64, 1003u64), (1003u64, 1002u64)] {
        let mut b = Builder::new();
        b.spawn_root(100, 1000);
        b.spawn_node(100, 101, 1001, FormulaOp::OnPulse, FormulaValueType::Bool);
        b.spawn_node(100, 102, cid_a, FormulaOp::Delay, FormulaValueType::F32);
        b.spawn_node(100, 103, cid_b, FormulaOp::Delay, FormulaValueType::F32);
        b.spawn_node(100, 104, 1004, FormulaOp::Const, FormulaValueType::F32);
        b.spawn_node(100, 105, 1005, FormulaOp::SetVar, FormulaValueType::Bool);
        b.spawn_node(100, 106, 1006, FormulaOp::StateVar, FormulaValueType::Bool);
        b.spawn_node(100, 107, 1007, FormulaOp::Const, FormulaValueType::Bool);

        b.set_comp(
            1004,
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([0.1, 0.0, 0.0, 0.0]),
        );
        b.set_comp(
            1007,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(1),
        );
        b.set_comp(
            cid_a,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1004),
        );
        b.set_comp(
            cid_b,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1004),
        );
        b.wire_impulse(1001, 0, cid_a);
        b.wire_impulse(cid_a, 0, cid_b);
        b.set_comp(
            1005,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1007),
        );
        b.set_comp(
            1005,
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            PropValue::ComponentRef(1006),
        );
        b.wire_impulse(cid_b, 0, 1005);

        let mut kernel = DualAstKernel::new();
        let _ = kernel.step_split(&b.store, 0.1);
        // Tick 1: pulse enqueues Delay A.
        b.set_comp(
            1001,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(1),
        );
        let _ = kernel.step_split(&b.store, 0.1);
        assert_eq!(
            kernel.formula_node_state(1006).and_then(|s| s.value),
            Some(FormulaValue::Bool(false))
        );
        // Tick 2: Delay A matures and enqueues Delay B; Delay B must NOT mature in the same tick.
        let _ = kernel.step_split(&b.store, 0.1);
        assert_eq!(
            kernel.formula_node_state(1006).and_then(|s| s.value),
            Some(FormulaValue::Bool(false)),
            "Delay B must not be decremented in the same tick it was enqueued (cid_a={cid_a}, cid_b={cid_b})"
        );
        // Tick 3: Delay B matures and sets StateVar to true.
        let _ = kernel.step_split(&b.store, 0.1);
        assert_eq!(
            kernel.formula_node_state(1006).and_then(|s| s.value),
            Some(FormulaValue::Bool(true))
        );
    }
}

#[test]
fn impulse_step_budget_caps_deep_sequence_chain_at_max_impulse_steps_per_tick() {
    let mut b = Builder::new();
    b.spawn_root(100, 1000);

    // Build a chain of MAX_IMPULSE_STEPS_PER_TICK + 20 Sequence nodes followed by a SetVar.
    b.spawn_node(100, 101, 1001, FormulaOp::OnPulse, FormulaValueType::Bool);
    b.spawn_node(100, 102, 1002, FormulaOp::StateVar, FormulaValueType::Bool);
    b.spawn_node(100, 103, 1003, FormulaOp::Const, FormulaValueType::Bool);
    b.set_comp(
        1003,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );

    let chain_len = (MAX_IMPULSE_STEPS_PER_TICK + 20) as u32;
    let mut prev_cid = 1001u64;
    for i in 0..chain_len {
        let eid = 200 + i;
        let cid = u64::from(2000 + i);
        b.spawn_node(100, eid, cid, FormulaOp::Sequence, FormulaValueType::Bool);
        b.wire_impulse(prev_cid, 0, cid);
        prev_cid = cid;
    }

    // Tail SetVar sits beyond MAX_IMPULSE_STEPS_PER_TICK, so it must NOT execute.
    let tail_eid = 200 + chain_len;
    let tail_cid = u64::from(2000 + chain_len);
    b.spawn_node(
        100,
        tail_eid,
        tail_cid,
        FormulaOp::SetVar,
        FormulaValueType::Bool,
    );
    b.set_comp(
        tail_cid,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(1003),
    );
    b.set_comp(
        tail_cid,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(1002),
    );
    b.wire_impulse(prev_cid, 0, tail_cid);

    let mut kernel = DualAstKernel::new();
    let _ = kernel.step_split(&b.store, 1.0 / 60.0);
    b.set_comp(
        1001,
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(1),
    );
    let out = kernel.step_split(&b.store, 1.0 / 60.0);
    assert!(out.ring1.is_empty());
    assert_eq!(
        kernel.formula_node_state(1002).and_then(|s| s.value),
        Some(FormulaValue::Bool(false)),
        "Impulse chain exceeding MAX_IMPULSE_STEPS_PER_TICK must halt before tail SetVar"
    );
}

#[test]
fn display_node_observes_all_value_types_with_zero_ring1_writes() {
    let mut b = Builder::new();
    b.spawn_root(100, 1000);

    let cases: &[(FormulaValueType, FormulaValue)] = &[
        (FormulaValueType::Bool, FormulaValue::Bool(true)),
        (FormulaValueType::I32, FormulaValue::I32(-42)),
        (FormulaValueType::F32, FormulaValue::F32(3.5)),
        (FormulaValueType::Vec3, FormulaValue::Vec3([1.0, -2.0, 3.0])),
        (
            FormulaValueType::Quat,
            FormulaValue::Quat([0.0, 0.0, 0.0, 1.0]),
        ),
        (FormulaValueType::EntityRef, FormulaValue::EntityRef(77)),
        (
            FormulaValueType::ComponentRef,
            FormulaValue::ComponentRef(888),
        ),
    ];

    for (i, &(vt, expected)) in cases.iter().enumerate() {
        let src_eid = 200 + (i as u32) * 2;
        let src_cid = u64::from(2000 + (i as u32) * 2);
        let disp_eid = src_eid + 1;
        let disp_cid = src_cid + 1;
        b.spawn_node(100, src_eid, src_cid, FormulaOp::Const, vt);
        match expected {
            FormulaValue::Bool(v) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_CONST_U32,
                    PropValue::U32(u32::from(v)),
                );
            }
            FormulaValue::I32(v) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_CONST_U32,
                    PropValue::U32(v as u32),
                );
            }
            FormulaValue::F32(v) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_CONST_F32X4,
                    PropValue::F32x4([v, 0.0, 0.0, 0.0]),
                );
            }
            FormulaValue::Vec3(v) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_CONST_F32X4,
                    PropValue::F32x4([v[0], v[1], v[2], 0.0]),
                );
            }
            FormulaValue::Quat(q) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_CONST_F32X4,
                    PropValue::F32x4(q),
                );
            }
            FormulaValue::EntityRef(e) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
                    PropValue::EntityRef(e),
                );
            }
            FormulaValue::ComponentRef(c) => {
                b.set_comp(
                    src_cid,
                    edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                    PropValue::ComponentRef(c),
                );
            }
        }
        // Display node keeps default F32 value_type while observing any typed upstream value.
        b.spawn_node(
            100,
            disp_eid,
            disp_cid,
            FormulaOp::Display,
            FormulaValueType::F32,
        );
        b.set_comp(
            disp_cid,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(src_cid),
        );
    }

    let rev_before = b.store.logic_mutation_rev();
    let mut kernel = DualAstKernel::new();
    let out = kernel.step_split(&b.store, 1.0 / 60.0);
    assert!(
        out.ring1.is_empty(),
        "Display must never emit Ring 1 writes"
    );
    assert!(
        out.ring2.is_empty(),
        "Display must never emit Ring 2 writes"
    );
    assert_eq!(b.store.logic_mutation_rev(), rev_before);

    let graph = FormulaGraph::from_scene_store(&b.store);
    let observed = eval_formula_display_values(&b.store, &graph, 1.0, 1.0 / 60.0);
    assert_eq!(observed.len(), cases.len());
    for (i, &(_, expected)) in cases.iter().enumerate() {
        let disp_cid = u64::from(2000 + (i as u32) * 2 + 1);
        assert_eq!(observed.get(&disp_cid).copied(), Some(expected));
        assert_eq!(
            kernel.formula_node_state(disp_cid).and_then(|s| s.value),
            Some(expected)
        );
    }
}
