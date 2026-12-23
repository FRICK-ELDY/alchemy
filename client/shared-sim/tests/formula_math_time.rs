//! Integration tests for s-1056 extended math, vector, and time FormulaOps:
//! normal evaluation, adversarial fail-closed inputs, tick ops budget, and DSL round-trips.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    can_connect_port, format_formula_dsl, parse_formula_dsl, ComponentKind, CrdtOp, DualAstKernel,
    FormulaConnectReject, FormulaDslErrorKind, FormulaGraph, FormulaInputPort, FormulaOp,
    FormulaOutputPort, FormulaValue, FormulaValueType, OpTimestamp, PropValue, SceneStore,
    MAX_LOGIC_NODES_PER_TICK, MAX_LOGIC_OPS_PER_TICK,
};

struct TestBuilder {
    store: SceneStore,
    lamport: u64,
}

impl TestBuilder {
    fn new() -> Self {
        let store = SceneStore::new();
        let mut b = Self { store, lamport: 0 };
        b.spawn_node(1, None);
        b.attach_component(1, 10, ComponentKind::FormulaRoot);
        b
    }

    fn next_ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp {
            lamport: self.lamport,
            actor_id: 1,
        }
    }

    fn spawn_node(&mut self, eid: u32, parent: Option<u32>) {
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent,
                ts,
            })
            .is_success());
    }

    fn attach_component(&mut self, owner: u32, cid: u64, kind: ComponentKind) {
        let ts = self.next_ts();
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

    fn set_prop(&mut self, cid: u64, key: u32, value: PropValue) {
        let ts = self.next_ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: key,
                value,
                ts,
            })
            .is_success());
    }

    fn add_formula_node(&mut self, eid: u32, cid: u64, op: FormulaOp, vt: FormulaValueType) {
        self.spawn_node(eid, Some(1));
        self.attach_component(eid, cid, ComponentKind::FormulaNode);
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

    fn add_const_f32(&mut self, eid: u32, cid: u64, v: f32) {
        self.add_formula_node(eid, cid, FormulaOp::Const, FormulaValueType::F32);
        self.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([v, 0.0, 0.0, 0.0]),
        );
    }

    fn add_const_i32(&mut self, eid: u32, cid: u64, v: i32) {
        self.add_formula_node(eid, cid, FormulaOp::Const, FormulaValueType::I32);
        self.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(v as u32),
        );
    }

    fn add_const_vec3(&mut self, eid: u32, cid: u64, v: [f32; 3]) {
        self.add_formula_node(eid, cid, FormulaOp::Const, FormulaValueType::Vec3);
        self.set_prop(
            cid,
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([v[0], v[1], v[2], 0.0]),
        );
    }

    fn wire_inputs(&mut self, cid: u64, in_a: u64, in_b: u64, in_c: u64) {
        if in_a != 0 {
            self.set_prop(
                cid,
                edit_field_id::FORMULA_NODE_IN_A,
                PropValue::ComponentRef(in_a),
            );
        }
        if in_b != 0 {
            self.set_prop(
                cid,
                edit_field_id::FORMULA_NODE_IN_B,
                PropValue::ComponentRef(in_b),
            );
        }
        if in_c != 0 {
            self.set_prop(
                cid,
                edit_field_id::FORMULA_NODE_IN_C,
                PropValue::ComponentRef(in_c),
            );
        }
    }
}

fn assert_f32_near(actual: Option<FormulaValue>, expected: f32, eps: f32, label: &str) {
    match actual {
        Some(FormulaValue::F32(v)) => {
            assert!(
                (v - expected).abs() <= eps,
                "{label}: expected {expected} +/- {eps}, got {v}"
            );
        }
        other => panic!("{label}: expected Some(F32({expected})), got {other:?}"),
    }
}

fn assert_vec3_near(actual: Option<FormulaValue>, expected: [f32; 3], eps: f32, label: &str) {
    match actual {
        Some(FormulaValue::Vec3(v)) => {
            for i in 0..3 {
                assert!(
                    (v[i] - expected[i]).abs() <= eps,
                    "{label}[{i}]: expected {} +/- {eps}, got {}",
                    expected[i],
                    v[i]
                );
            }
        }
        other => panic!("{label}: expected Some(Vec3({expected:?})), got {other:?}"),
    }
}

#[test]
fn all_18_extended_math_vector_and_time_ops_evaluate_normal_values() {
    let mut b = TestBuilder::new();
    // Constants
    b.add_const_f32(10, 100, std::f32::consts::FRAC_PI_2); // pi/2
    b.add_const_f32(11, 101, -3.5);
    b.add_const_f32(12, 102, 2.0);
    b.add_const_f32(13, 103, 9.0);
    b.add_const_f32(14, 104, 7.5);
    b.add_const_f32(15, 105, 0.0);
    b.add_const_f32(16, 106, 10.0);
    b.add_const_f32(17, 107, 5.0);
    b.add_const_vec3(18, 108, [3.0, 4.0, 0.0]);
    b.add_const_vec3(19, 109, [0.0, 1.0, 0.0]);
    b.add_const_vec3(20, 110, [1.0, 0.0, 0.0]);
    b.add_const_i32(21, 111, -7);
    b.add_const_i32(22, 112, 3);

    // Math ops
    b.add_formula_node(30, 200, FormulaOp::Sin, FormulaValueType::F32);
    b.wire_inputs(200, 100, 0, 0);

    b.add_formula_node(31, 201, FormulaOp::Cos, FormulaValueType::F32);
    b.wire_inputs(201, 105, 0, 0);

    b.add_formula_node(32, 202, FormulaOp::Abs, FormulaValueType::F32);
    b.wire_inputs(202, 101, 0, 0);

    b.add_formula_node(33, 203, FormulaOp::Min, FormulaValueType::F32);
    b.wire_inputs(203, 101, 102, 0);

    b.add_formula_node(34, 204, FormulaOp::Max, FormulaValueType::F32);
    b.wire_inputs(204, 101, 102, 0);

    b.add_formula_node(35, 205, FormulaOp::Pow, FormulaValueType::F32);
    b.wire_inputs(205, 102, 103, 0); // 2^9 = 512

    b.add_formula_node(36, 206, FormulaOp::Sqrt, FormulaValueType::F32);
    b.wire_inputs(206, 103, 0, 0); // sqrt(9) = 3

    b.add_formula_node(37, 207, FormulaOp::Mod, FormulaValueType::F32);
    b.wire_inputs(207, 104, 102, 0); // 7.5 % 2.0 = 1.5

    b.add_formula_node(38, 208, FormulaOp::Floor, FormulaValueType::F32);
    b.wire_inputs(208, 101, 0, 0); // floor(-3.5) = -4.0

    b.add_formula_node(39, 209, FormulaOp::Ceil, FormulaValueType::F32);
    b.wire_inputs(209, 101, 0, 0); // ceil(-3.5) = -3.0

    b.add_formula_node(40, 210, FormulaOp::Smoothstep, FormulaValueType::F32);
    b.wire_inputs(210, 105, 106, 107); // smoothstep(0, 10, 5) = 0.5

    // Vector ops
    b.add_formula_node(41, 211, FormulaOp::Dot, FormulaValueType::F32);
    b.wire_inputs(211, 108, 109, 0); // (3,4,0)·(0,1,0) = 4.0

    b.add_formula_node(42, 212, FormulaOp::Cross, FormulaValueType::Vec3);
    b.wire_inputs(212, 110, 109, 0); // (1,0,0)x(0,1,0) = (0,0,1)

    b.add_formula_node(43, 213, FormulaOp::Length, FormulaValueType::F32);
    b.wire_inputs(213, 108, 0, 0); // |(3,4,0)| = 5.0

    b.add_formula_node(44, 214, FormulaOp::Normalize, FormulaValueType::Vec3);
    b.wire_inputs(214, 108, 0, 0); // (0.6, 0.8, 0.0)

    b.add_formula_node(45, 215, FormulaOp::Distance, FormulaValueType::F32);
    b.wire_inputs(215, 108, 109, 0); // |(3,3,0)| = sqrt(18)

    // Time ops
    b.add_formula_node(46, 216, FormulaOp::ElapsedTime, FormulaValueType::F32);
    b.add_formula_node(47, 217, FormulaOp::DeltaTime, FormulaValueType::F32);

    // Integer polymorphic variants (Abs, Mod)
    b.add_formula_node(48, 218, FormulaOp::Abs, FormulaValueType::I32);
    b.wire_inputs(218, 111, 0, 0);
    b.add_formula_node(49, 219, FormulaOp::Mod, FormulaValueType::I32);
    b.wire_inputs(219, 111, 112, 0);

    let mut kernel = DualAstKernel::new();
    let _ = kernel.step_split_with_grabbed(&b.store, 0.1, &[]);
    let _ = kernel.step_split_with_grabbed(&b.store, 0.2, &[]);

    let val = |cid| kernel.formula_node_state(cid).and_then(|s| s.value);
    assert_f32_near(val(200), 1.0, 1e-5, "Sin(pi/2)");
    assert_f32_near(val(201), 1.0, 1e-5, "Cos(0)");
    assert_f32_near(val(202), 3.5, 1e-5, "Abs(-3.5)");
    assert_f32_near(val(203), -3.5, 1e-5, "Min(-3.5, 2.0)");
    assert_f32_near(val(204), 2.0, 1e-5, "Max(-3.5, 2.0)");
    assert_f32_near(val(205), 512.0, 1e-4, "Pow(2, 9)");
    assert_f32_near(val(206), 3.0, 1e-5, "Sqrt(9)");
    assert_f32_near(val(207), 1.5, 1e-5, "Mod(7.5, 2.0)");
    assert_f32_near(val(208), -4.0, 1e-5, "Floor(-3.5)");
    assert_f32_near(val(209), -3.0, 1e-5, "Ceil(-3.5)");
    assert_f32_near(val(210), 0.5, 1e-5, "Smoothstep(0, 10, 5)");
    assert_f32_near(val(211), 4.0, 1e-5, "Dot");
    assert_vec3_near(val(212), [0.0, 0.0, 1.0], 1e-5, "Cross");
    assert_f32_near(val(213), 5.0, 1e-5, "Length");
    assert_vec3_near(val(214), [0.6, 0.8, 0.0], 1e-5, "Normalize");
    assert_f32_near(val(215), 18.0f32.sqrt(), 1e-5, "Distance");
    assert_f32_near(val(216), 0.3, 1e-5, "ElapsedTime (0.1 + 0.2)");
    assert_f32_near(val(217), 0.2, 1e-5, "DeltaTime");
    assert_eq!(val(218), Some(FormulaValue::I32(7)));
    assert_eq!(val(219), Some(FormulaValue::I32(-1)));
}

#[test]
fn adversarial_inputs_fail_closed_without_panicking_or_halting_siblings() {
    let mut b = TestBuilder::new();
    b.add_const_f32(10, 100, -4.0);
    b.add_const_f32(11, 101, 0.0);
    b.add_const_f32(12, 102, 0.5);
    b.add_const_f32(13, 103, 1e5);
    b.add_const_f32(14, 104, 10.0);
    b.add_const_vec3(15, 105, [0.0, 0.0, 0.0]);
    b.add_const_i32(16, 106, i32::MIN);
    b.add_const_i32(17, 107, -1);
    b.add_const_i32(18, 108, 0);

    // Negative sqrt -> None
    b.add_formula_node(30, 200, FormulaOp::Sqrt, FormulaValueType::F32);
    b.wire_inputs(200, 100, 0, 0);

    // Mod by zero (F32 & I32) -> None
    b.add_formula_node(31, 201, FormulaOp::Mod, FormulaValueType::F32);
    b.wire_inputs(201, 104, 101, 0);
    b.add_formula_node(32, 202, FormulaOp::Mod, FormulaValueType::I32);
    b.wire_inputs(202, 106, 108, 0);

    // Pow producing NaN ((-4.0)^0.5) & Inf ((1e5)^10) -> None
    b.add_formula_node(33, 203, FormulaOp::Pow, FormulaValueType::F32);
    b.wire_inputs(203, 100, 102, 0);
    b.add_formula_node(34, 204, FormulaOp::Pow, FormulaValueType::F32);
    b.wire_inputs(204, 103, 104, 0);

    // Zero-vector Normalize -> None
    b.add_formula_node(35, 205, FormulaOp::Normalize, FormulaValueType::Vec3);
    b.wire_inputs(205, 105, 0, 0);

    // Smoothstep with edge0 >= edge1 -> None
    b.add_formula_node(36, 206, FormulaOp::Smoothstep, FormulaValueType::F32);
    b.wire_inputs(206, 104, 104, 102);

    // i32::MIN abs and i32::MIN % -1 overflow -> None
    b.add_formula_node(37, 207, FormulaOp::Abs, FormulaValueType::I32);
    b.wire_inputs(207, 106, 0, 0);
    b.add_formula_node(38, 208, FormulaOp::Mod, FormulaValueType::I32);
    b.wire_inputs(208, 106, 107, 0);

    // Healthy sibling node must still evaluate despite adversarial peers
    b.add_formula_node(39, 209, FormulaOp::Sin, FormulaValueType::F32);
    b.wire_inputs(209, 101, 0, 0);

    // Time ops with non-finite / negative dt must also fail closed safely
    b.add_formula_node(40, 210, FormulaOp::DeltaTime, FormulaValueType::F32);
    b.add_formula_node(41, 211, FormulaOp::ElapsedTime, FormulaValueType::F32);

    let mut kernel = DualAstKernel::new();
    let _ = kernel.step_split_with_grabbed(&b.store, 1.0 / 60.0, &[]);

    let val = |cid| kernel.formula_node_state(cid).and_then(|s| s.value);
    for bad_cid in [200, 201, 202, 203, 204, 205, 206, 207, 208] {
        assert_eq!(
            val(bad_cid),
            None,
            "adversarial node {bad_cid} must fail closed to None"
        );
    }
    assert_f32_near(val(209), 0.0, 1e-6, "healthy sibling Sin(0)");

    // Step with NaN and +Inf dt (kernel sanitizes dt to 0.0 -> DeltaTime = 0.0, finite)
    let _ = kernel.step_split_with_grabbed(&b.store, f32::NAN, &[]);
    assert!(
        kernel
            .formula_node_state(210)
            .and_then(|s| s.value)
            .is_none_or(|v| v.is_finite()),
        "DeltaTime must never emit non-finite value on NaN dt"
    );
    let _ = kernel.step_split_with_grabbed(&b.store, f32::INFINITY, &[]);
    assert!(
        kernel
            .formula_node_state(211)
            .and_then(|s| s.value)
            .is_none_or(|v| v.is_finite()),
        "ElapsedTime must never emit non-finite value on +Inf dt"
    );
}

#[test]
fn time_ops_respect_max_logic_ops_per_tick_budget() {
    let mut b = TestBuilder::new();
    // Spawn more ElapsedTime / DeltaTime nodes than MAX_LOGIC_NODES_PER_TICK so graph
    // truncation and MAX_LOGIC_OPS_PER_TICK capping are both exercised deterministically.
    let count = MAX_LOGIC_NODES_PER_TICK + 16;
    for i in 0..count {
        let eid = 100 + i as u32;
        let cid = 1000 + i as u64;
        let op = if i % 2 == 0 {
            FormulaOp::ElapsedTime
        } else {
            FormulaOp::DeltaTime
        };
        b.add_formula_node(eid, cid, op, FormulaValueType::F32);
    }

    let mut kernel = DualAstKernel::new();
    let _ = kernel.step_split_with_grabbed(&b.store, 0.016, &[]);
    assert!(
        kernel.formula_graph().truncated,
        "graph exceeding MAX_LOGIC_NODES_PER_TICK must report truncated"
    );
    let evaluated = (0..count)
        .filter(|&i| {
            kernel
                .formula_node_state(1000 + i as u64)
                .and_then(|s| s.value)
                .is_some()
        })
        .count();
    let expected_cap = MAX_LOGIC_NODES_PER_TICK.min(MAX_LOGIC_OPS_PER_TICK);
    assert_eq!(evaluated, expected_cap);
    // Overflow nodes beyond the deterministic ComponentId cap must not be evaluated.
    for i in expected_cap..count {
        assert_eq!(
            kernel
                .formula_node_state(1000 + i as u64)
                .and_then(|s| s.value),
            None,
            "overflow node index {i} must not be evaluated past tick budget"
        );
    }
}

#[test]
fn dsl_roundtrip_covers_all_18_new_ops_deterministically() {
    let src = r#"
let t: f32 = elapsed_time();
let dt_val: f32 = delta_time();
let s: f32 = sin(t);
let c: f32 = cos(t);
let a: f32 = abs(s);
let mn: f32 = min(a, c);
let mx: f32 = max(a, c);
let p: f32 = pow(mx, 2.0);
let sq: f32 = sqrt(p);
let md: f32 = mod(t, 2.0);
let fl: f32 = floor(md);
let cl: f32 = ceil(md);
let sm: f32 = smoothstep(0.0, 1.0, dt_val);
let v1: vec3 = vec3(1.0, 2.0, 3.0);
let v2: vec3 = vec3(0.0, 1.0, 0.0);
let dp: f32 = dot(v1, v2);
let cr: vec3 = cross(v1, v2);
let ln: f32 = length(cr);
let nm: vec3 = normalize(cr);
let ds: f32 = distance(v1, nm);
"#;

    let ast1 = match parse_formula_dsl(src) {
        Ok(g) => g,
        Err(e) => panic!("parse_formula_dsl failed: {e:?}"),
    };
    let formatted1 = format_formula_dsl(&ast1);
    let ast2 = match parse_formula_dsl(&formatted1) {
        Ok(g) => g,
        Err(e) => panic!("re-parse failed: {e:?}\n{formatted1}"),
    };
    assert_eq!(ast1, ast2, "parse(format(ast)) must equal Ok(ast)");
    assert_eq!(formatted1, format_formula_dsl(&ast2));

    let expected_ops = [
        FormulaOp::ElapsedTime,
        FormulaOp::DeltaTime,
        FormulaOp::Sin,
        FormulaOp::Cos,
        FormulaOp::Abs,
        FormulaOp::Min,
        FormulaOp::Max,
        FormulaOp::Pow,
        FormulaOp::Sqrt,
        FormulaOp::Mod,
        FormulaOp::Floor,
        FormulaOp::Ceil,
        FormulaOp::Smoothstep,
        FormulaOp::Dot,
        FormulaOp::Cross,
        FormulaOp::Length,
        FormulaOp::Normalize,
        FormulaOp::Distance,
    ];
    for op in expected_ops {
        assert!(
            ast1.nodes.iter().any(|n| n.op == op),
            "parsed AST must contain {op:?}"
        );
    }
}

#[test]
fn dsl_rejects_type_and_arity_mismatches_for_new_ops() {
    let type_error_cases = [
        "let x: f32 = sin(true);",
        "let x: f32 = cos(1);",
        "let x: bool = abs(true);",
        "let x: f32 = min(1.0, 2);",
        "let x: f32 = max(true, false);",
        "let x: f32 = pow(1, 2.0);",
        "let x: f32 = sqrt(vec3(1.0, 2.0, 3.0));",
        "let x: vec3 = mod(vec3(1.0, 2.0, 3.0), vec3(1.0, 1.0, 1.0));",
        "let x: f32 = floor(1);",
        "let x: f32 = ceil(true);",
        "let x: f32 = smoothstep(0, 1.0, 0.5);",
        "let x: f32 = dot(1.0, 2.0);",
        "let x: vec3 = cross(vec3(1.0, 0.0, 0.0), 1.0);",
        "let x: f32 = length(1.0);",
        "let x: vec3 = normalize(1.0);",
        "let x: f32 = distance(1.0, vec3(0.0, 0.0, 0.0));",
    ];
    for case in type_error_cases {
        match parse_formula_dsl(case) {
            Err(err) => assert!(
                matches!(err.kind, FormulaDslErrorKind::TypeMismatch { .. }),
                "expected TypeMismatch for `{case}`, got {:?}",
                err.kind
            ),
            Ok(_) => panic!("expected TypeMismatch for `{case}`, but parse succeeded"),
        }
    }

    let arity_error_cases = [
        "let x: f32 = elapsed_time(1.0);",
        "let x: f32 = delta_time(0.0);",
        "let x: f32 = sin(1.0, 2.0);",
        "let x: f32 = smoothstep(0.0, 1.0);",
        "let x: f32 = dot(vec3(1.0, 0.0, 0.0));",
    ];
    for case in arity_error_cases {
        match parse_formula_dsl(case) {
            Err(err) => assert!(
                matches!(err.kind, FormulaDslErrorKind::InvalidArity { .. }),
                "expected InvalidArity for `{case}`, got {:?}",
                err.kind
            ),
            Ok(_) => panic!("expected InvalidArity for `{case}`, but parse succeeded"),
        }
    }
}

#[test]
fn formula_connect_validates_ports_for_extended_math_vector_and_time_ops() {
    let mut b = TestBuilder::new();
    b.add_const_f32(10, 100, 1.0);
    b.add_const_vec3(11, 101, [1.0, 0.0, 0.0]);
    b.add_formula_node(12, 102, FormulaOp::Sin, FormulaValueType::F32);
    b.add_formula_node(13, 103, FormulaOp::Dot, FormulaValueType::F32);
    b.add_formula_node(14, 104, FormulaOp::ElapsedTime, FormulaValueType::F32);

    let graph = FormulaGraph::from_scene_store(&b.store);
    assert!(can_connect_port(
        &graph,
        100,
        FormulaOutputPort::DataOut,
        102,
        FormulaInputPort::DataIn(0)
    )
    .is_ok());
    assert_eq!(
        can_connect_port(
            &graph,
            101,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::DataIn(0)
        ),
        Err(FormulaConnectReject::TypeMismatch {
            expected: FormulaValueType::F32,
            actual: FormulaValueType::Vec3,
        })
    );
    assert!(can_connect_port(
        &graph,
        101,
        FormulaOutputPort::DataOut,
        103,
        FormulaInputPort::DataIn(0)
    )
    .is_ok());
    assert_eq!(
        can_connect_port(
            &graph,
            100,
            FormulaOutputPort::DataOut,
            104,
            FormulaInputPort::DataIn(0)
        ),
        Err(FormulaConnectReject::UnsupportedTargetPort)
    );
}
