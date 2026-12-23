//! Integration tests for s-911 Formula text DSL lexer, parser, typechecker, and canonical formatter.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    format_formula_dsl, parse_formula_dsl, FormulaDslErrorKind, FormulaFieldChannel, FormulaGraph,
    FormulaGraphNode, FormulaGraphRoot, FormulaOp, FormulaValue, FormulaValueType,
    FORMULA_ROOT_SCHEMA_VERSION_V1, MAX_DSL_TEXT_BYTES, MAX_FORMULA_DSL_EXPR_DEPTH,
    MAX_LOGIC_NODES_PER_TICK,
};

fn parse_ok(src: &str) -> FormulaGraph {
    match parse_formula_dsl(src) {
        Ok(g) => g,
        Err(e) => panic!("expected Ok, got error: {e}\nsource:\n{src}"),
    }
}

fn parse_err(src: &str) -> alchemy_shared_sim::FormulaDslError {
    match parse_formula_dsl(src) {
        Ok(g) => panic!(
            "expected Err, got Ok with {} nodes\nsource:\n{src}",
            g.nodes.len()
        ),
        Err(e) => e,
    }
}

#[test]
fn s911_declarative_example_toggle_circuit_and_roundtrip() {
    let src = r#"
// Formula DSL canonical toggle + continuous light intensity drive
bind slider_val = comp(1042).SLIDER_VALUE;
bind lamp_light = comp(2010);
bind btn_pulse  = comp(1050).UI_BUTTON_PULSE;
bind door_slot  = entity(3001);

var door_open: bool = false;

drive lamp_light.LIGHT_COLOR_RGBA.w = lerp(0.2, 4.0, slider_val);

on pulse(btn_pulse) {
    door_open = !door_open;
    set door_slot.NODE_ACTIVE = door_open;
}
"#;
    let ast1 = parse_ok(src);
    assert!(ast1.cycle_nodes.is_empty(), "toggle circuit must not cycle");
    assert_eq!(
        ast1.feedback_edges.len(),
        1,
        "SetVar -> StateVar must be separated as feedback edge"
    );
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::DriveField
        && n.target_component == 2010
        && n.target_field_id == edit_field_id::LIGHT_COLOR_RGBA
        && n.field_channel == FormulaFieldChannel::W));
    assert!(ast1
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::OnButtonPress && n.in_a == 1050));
    assert!(ast1
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::SetNodeActive && n.target_entity == 3001));

    let text1 = format_formula_dsl(&ast1);
    let ast2 = parse_ok(&text1);
    assert_eq!(ast2, ast1, "parse(format(ast)) must equal ast");
    let text2 = format_formula_dsl(&ast2);
    assert_eq!(text2, text1, "formatted DSL must be byte-identical");
}

#[test]
fn s911_all_expressions_channels_vectors_quats_and_triggers_roundtrip() {
    let src = r#"
bind s = comp(10).SLIDER_VALUE;
bind pos = comp(11).BOX_MESH_SIZE;
bind color = comp(12).LIGHT_COLOR_RGBA;
bind box_e = entity(50);
bind light_c = comp(60);

var count: i32 = -10;
var offset: vec3 = vec3(1.0, -2.5, 0.0);
var rot: quat = quat(0.0, 0.0, 0.0, 1.0);

let sum_f: f32 = (s + 1.5) * 2.0 - 0.5 / 2.0;
let clamped: f32 = clamp(sum_f, 0.0, 10.0);
let neg_f: f32 = -clamped;
let cmp_ok: bool = (clamped >= 1.0 && clamped <= 9.0) || (count < 0 && count != -1);
let chosen: f32 = select(cmp_ok, clamped, neg_f);
let dyn_vec: vec3 = vec3(chosen, pos.y, color.w);
let vec_sum: vec3 = dyn_vec + offset;
let q_axis: quat = quat(vec_sum, chosen);
let q_euler: quat = quat(chosen, 0.5, -0.25);
let q_w: f32 = q_axis.w + q_euler.x + rot.z;

drive light_c.LIGHT_RANGE = q_w;
drive box_e.transform_delta(y: chosen, yaw: q_w);

on timer(0.5) {
    count = count + 1;
    set light_c.LIGHT_COLOR_RGBA.x = chosen;
}

on timer(clamped) {
    set box_e.NODE_ACTIVE = cmp_ok;
}

on grab_start(box_e) {
    set light_c.LIGHT_RANGE = 5.0;
}

on grab_end(box_e) {
    set light_c.LIGHT_RANGE = 1.0;
}

on pulse() {
    count = 0;
}
"#;
    let ast1 = parse_ok(src);
    assert!(ast1.cycle_nodes.is_empty());
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::Clamp));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::Select));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::MakeVec3));
    assert!(ast1
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::MakeQuat && n.in_c == 0));
    assert!(ast1
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::MakeQuat && n.in_c != 0));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::ExtractChannel));
    assert!(ast1
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::DriveTransformDelta));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::OnGrabStart));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::OnGrabEnd));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::OnPulse));

    let text1 = format_formula_dsl(&ast1);
    let ast2 = parse_ok(&text1);
    assert_eq!(ast2, ast1, "full-feature parse(format(ast)) must equal ast");
    assert_eq!(format_formula_dsl(&ast2), text1);
}

#[test]
fn s911_formatter_normalizes_empty_duplicate_invalid_and_reserved_node_names() {
    let make_node = |cid: u64, name: &str, op: FormulaOp, ty: FormulaValueType| FormulaGraphNode {
        component_id: cid,
        owner_entity_id: cid as u32,
        root_entity_id: 1,
        enabled: true,
        name: name.to_owned(),
        op,
        value_type: ty,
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
        const_value: FormulaValue::F32(1.0),
    };

    let mut n10 = make_node(10, "", FormulaOp::Const, FormulaValueType::F32);
    n10.const_value = FormulaValue::F32(1.5);
    let mut n20 = make_node(20, "bad name!", FormulaOp::Const, FormulaValueType::F32);
    n20.const_value = FormulaValue::F32(2.5);
    // Explicit node literally named "n_20" collides with normalized cid=20, forcing "n_20_1".
    let mut n25 = make_node(25, "n_20", FormulaOp::Const, FormulaValueType::F32);
    n25.const_value = FormulaValue::F32(3.5);
    let mut n30 = make_node(30, "dup", FormulaOp::Const, FormulaValueType::F32);
    n30.const_value = FormulaValue::F32(4.0);
    let mut n40 = make_node(40, "dup", FormulaOp::Const, FormulaValueType::F32);
    n40.const_value = FormulaValue::F32(5.0);
    let mut n50 = make_node(50, "drive", FormulaOp::Add, FormulaValueType::F32);
    n50.in_a = 10;
    n50.in_b = 20;
    let mut n60 = make_node(60, "sum_all", FormulaOp::Add, FormulaValueType::F32);
    n60.in_a = 50;
    n60.in_b = 30;
    let mut n70 = make_node(
        70,
        "123numeric",
        FormulaOp::DriveField,
        FormulaValueType::F32,
    );
    n70.in_a = 60;
    n70.target_component = 900;
    n70.target_field_id = edit_field_id::LIGHT_RANGE;

    let roots = vec![FormulaGraphRoot {
        root_component_id: 1,
        root_entity_id: 1,
        unpacked: false,
        enabled: true,
        schema_version: FORMULA_ROOT_SCHEMA_VERSION_V1,
    }];
    let g_a = FormulaGraph::from_parts(
        roots.clone(),
        vec![
            n70.clone(),
            n30.clone(),
            n10.clone(),
            n60.clone(),
            n25.clone(),
            n40.clone(),
            n50.clone(),
            n20.clone(),
        ],
        Vec::new(),
        Vec::new(),
        false,
    );
    let g_b = FormulaGraph::from_parts(
        roots,
        vec![n10, n20, n25, n30, n40, n50, n60, n70],
        Vec::new(),
        Vec::new(),
        false,
    );

    let text_a = format_formula_dsl(&g_a);
    let text_b = format_formula_dsl(&g_b);
    assert_eq!(
        text_a, text_b,
        "formatter must be byte-identical regardless of input order"
    );
    assert!(
        text_a.contains("let n_10: f32 = 1.5;"),
        "empty name -> n_10:\n{text_a}"
    );
    assert!(
        text_a.contains("let n_20_1: f32 = 2.5;"),
        "collision avoided -> n_20_1:\n{text_a}"
    );
    assert!(
        text_a.contains("let n_20: f32 = 3.5;"),
        "unique valid name preserved:\n{text_a}"
    );
    assert!(
        text_a.contains("let n_30: f32 = 4.0;"),
        "duplicate name -> n_30:\n{text_a}"
    );
    assert!(
        text_a.contains("let n_40: f32 = 5.0;"),
        "duplicate name -> n_40:\n{text_a}"
    );
    assert!(
        text_a.contains("let n_50: f32 = n_10 + n_20_1;"),
        "reserved name -> n_50:\n{text_a}"
    );
    assert!(
        text_a.contains("let sum_all: f32 = n_50 + n_30;"),
        "valid name kept:\n{text_a}"
    );

    // Re-parse formatted output and verify fixed-point roundtrip.
    let parsed1 = parse_ok(&text_a);
    let text_re = format_formula_dsl(&parsed1);
    let parsed2 = parse_ok(&text_re);
    assert_eq!(parsed2, parsed1);
    assert_eq!(format_formula_dsl(&parsed2), text_re);
}

#[test]
fn s911_dos_and_fail_closed_guards() {
    // 1. Input byte limit exceeded
    let huge = " ".repeat(MAX_DSL_TEXT_BYTES + 1);
    let err = parse_err(&huge);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InputTooLarge { .. }
    ));

    // 2. Node count budget exceeded
    let mut many = String::new();
    for i in 0..=MAX_LOGIC_NODES_PER_TICK {
        many.push_str(&format!("var v_{i}: f32 = 1.0;\n"));
    }
    let err = parse_err(&many);
    assert!(matches!(err.kind, FormulaDslErrorKind::TooManyNodes { .. }));

    // 3. Deep parenthesis nesting exceeded (must not stack overflow)
    let depth = MAX_FORMULA_DSL_EXPR_DEPTH + 4;
    let deep_parens = format!(
        "let x: f32 = {}1.0{};",
        "(".repeat(depth),
        ")".repeat(depth)
    );
    let err = parse_err(&deep_parens);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ExprDepthExceeded { .. }
    ));

    // 4. Deep unary nesting exceeded
    let deep_unary = format!("let x: bool = {}true;", "!".repeat(depth));
    let err = parse_err(&deep_unary);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ExprDepthExceeded { .. }
    ));

    // 5. Forbidden control characters (code & inside comment) with line/col span
    let err = parse_err("var a: bool = true;\nvar b: bool = \x07false;");
    assert_eq!(err.span.line, 2);
    assert_eq!(err.span.col, 15);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ControlCharacter { byte: 0x07 }
    ));

    let err_comment = parse_err("// ok\n// bad \x00 comment\n");
    assert_eq!(err_comment.span.line, 2);
    assert!(matches!(
        err_comment.kind,
        FormulaDslErrorKind::ControlCharacter { byte: 0x00 }
    ));

    // 6. Non-finite f32 literal (overflow to inf) & out-of-range constant
    let err = parse_err("var x: f32 = 1e40;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidLiteral { .. }
    ));
    let err = parse_err("var x: f32 = 10000000.0;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidLiteral { .. }
    ));

    // 7. Zero component/entity reference rejected
    let err = parse_err("bind c = comp(0);");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidLiteral { .. }
    ));
    let err = parse_err("bind e = entity(0);");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidLiteral { .. }
    ));
}

#[test]
fn s911_type_symbol_cycle_and_security_errors() {
    // Type mismatch
    let err = parse_err("let x: f32 = 1.0 + 2;");
    assert_eq!(err.span.line, 1);
    assert!(matches!(err.kind, FormulaDslErrorKind::TypeMismatch { .. }));

    let err = parse_err("var b: bool = 1.0;");
    assert!(matches!(err.kind, FormulaDslErrorKind::TypeMismatch { .. }));

    // Undefined symbol
    let err = parse_err("let x: f32 = missing_var + 1.0;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::UndefinedSymbol { ref name } if name == "missing_var"
    ));

    // Duplicate symbol
    let err = parse_err("var a: f32 = 1.0;\nlet a: f32 = 2.0;");
    assert_eq!(err.span.line, 2);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::DuplicateSymbol { ref name } if name == "a"
    ));

    // Direct & mutual Dataflow cycles rejected fail-closed
    let err = parse_err("let a: f32 = a + 1.0;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::DataflowCycle { .. }
    ));
    let err = parse_err("let a: f32 = b + 1.0;\nlet b: f32 = a + 1.0;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::DataflowCycle { .. }
    ));

    // Self-rewrite into Logic / FormulaNode fields rejected fail-closed
    let err = parse_err("drive comp(10).field(3200) = 1;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ForbiddenTargetField { field_id: 3200 }
    ));
    let err = parse_err("on pulse() { set comp(10).field(40) = 1; }");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ForbiddenTargetField { field_id: 40 }
    ));

    // Unknown field & invalid channel
    let err = parse_err("bind x = comp(10).NO_SUCH_FIELD;");
    assert!(matches!(err.kind, FormulaDslErrorKind::UnknownField { .. }));
    let err = parse_err("bind x = comp(10).CHECKBOX_CHECKED.x;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidChannel { .. }
    ));
    let err = parse_err("let v: vec3 = vec3(1.0, 2.0, 3.0);\nlet bad: f32 = v.w;");
    assert!(matches!(err.kind, FormulaDslErrorKind::TypeMismatch { .. }));

    // Reserved keyword as variable name & assignment to non-var
    let err = parse_err("var drive: f32 = 1.0;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::UnexpectedToken { .. }
    ));
    let err = parse_err("bind s = comp(1).SLIDER_VALUE;\non pulse() { s = 1.0; }");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidAssignmentTarget { ref name } if name == "s"
    ));

    // Node-only fields (`NODE_ACTIVE`, `POS_X`) cannot be read/written on `comp(...)` targets.
    let err = parse_err("bind bad = comp(10).NODE_ACTIVE;");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidChannel { .. }
    ));
    let err = parse_err("on pulse() { set comp(10).NODE_ACTIVE = true; }");
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidChannel { .. }
    ));
}

#[test]
fn s911_binary_postfix_and_let_alias_depth_and_ref_var_payloads() {
    // Long binary chain must fail closed with ExprDepthExceeded (no stack overflow).
    let mut long_add = String::from("let x: f32 = 1.0");
    for _ in 0..=MAX_FORMULA_DSL_EXPR_DEPTH {
        long_add.push_str(" + 1.0");
    }
    long_add.push(';');
    let err = parse_err(&long_add);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ExprDepthExceeded { .. }
    ));

    // Long postfix channel chain must fail closed with ExprDepthExceeded.
    let mut long_ch = String::from("let v: vec3 = vec3(1.0, 2.0, 3.0);\nlet c: f32 = v");
    for _ in 0..=MAX_FORMULA_DSL_EXPR_DEPTH {
        long_ch.push_str(".x");
    }
    long_ch.push(';');
    let err = parse_err(&long_ch);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ExprDepthExceeded { .. }
    ));

    // Deep `let` alias chain must fail closed with ExprDepthExceeded (no stack overflow).
    let mut alias_chain = String::new();
    for i in 0..=MAX_FORMULA_DSL_EXPR_DEPTH {
        alias_chain.push_str(&format!("let a{i}: f32 = a{};\n", i + 1));
    }
    alias_chain.push_str(&format!(
        "let a{}: f32 = 1.0;\n",
        MAX_FORMULA_DSL_EXPR_DEPTH + 1
    ));
    let err = parse_err(&alias_chain);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ExprDepthExceeded { .. }
    ));

    // Combined `let` + expression nesting (`8 lets * 10 unary !` > MAX_FORMULA_DSL_EXPR_DEPTH)
    // must fail closed with ExprDepthExceeded rather than multiplying recursion depth.
    let mut combined_chain = String::new();
    let bangs = "!".repeat(10);
    for i in 0..8 {
        combined_chain.push_str(&format!("let b{i}: bool = {bangs}b{};\n", i + 1));
    }
    combined_chain.push_str("let b8: bool = true;\n");
    let err = parse_err(&combined_chain);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ExprDepthExceeded { .. }
    ));

    // `var` with EntityRef / ComponentRef populates source_entity / target_component for s-909/s-912.
    let ref_ast = parse_ok("var e: entity = entity(42);\nvar c: comp = comp(99);\n");
    assert!(ref_ast
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::StateVar && n.name == "e" && n.source_entity == 42));
    assert!(ref_ast
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::StateVar && n.name == "c" && n.target_component == 99));

    // Multibyte UTF-8 comment column tracking: `// 日本語\x07` -> col is 7 (char-based), not 13 (byte).
    let err = parse_err("// 日本語\x07\n");
    assert_eq!(err.span.line, 1);
    assert_eq!(err.span.col, 7);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::ControlCharacter { byte: 0x07 }
    ));
}
