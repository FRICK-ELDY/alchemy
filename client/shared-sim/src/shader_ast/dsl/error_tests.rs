//! Fail-closed error, DoS ceiling, typecheck, and budget violation tests for Shader DSL (s-1048).

use std::fmt::Write as _;

use super::*;
use crate::shader_ast::{
    MAX_SHADER_NODES, MAX_SHADER_PARAMS, MAX_SHADER_SAMPLES, MAX_SHADER_TEX_SLOTS,
};

fn expect_err(src: &str) -> ShaderDslError {
    match parse_shader_dsl(src) {
        Ok(g) => panic!(
            "expected ShaderDslError, but parsed valid graph with {} nodes",
            g.nodes.len()
        ),
        Err(err) => err,
    }
}

#[test]
fn error_type_is_std_error_send_sync_and_displays_span() {
    fn assert_traits<T: std::error::Error + Send + Sync + 'static>() {}
    assert_traits::<ShaderDslError>();

    let err = expect_err("let x = unknown_var;\n");
    assert_eq!(err.span, ShaderDslSpan::new(1, 9));
    let msg = err.to_string();
    assert!(msg.contains("1:9"), "display must include span: {msg}");
    assert!(
        msg.contains("unknown_var"),
        "display must include symbol: {msg}"
    );
}

#[test]
fn input_size_and_control_char_guards_fail_closed() {
    let huge = " ".repeat(MAX_SHADER_DSL_BYTES + 1);
    let err = expect_err(&huge);
    assert_eq!(err.span, ShaderDslSpan::START);
    assert_eq!(
        err.kind,
        ShaderDslErrorKind::InputTooLarge {
            bytes: MAX_SHADER_DSL_BYTES + 1,
            max: MAX_SHADER_DSL_BYTES,
        }
    );

    let err_ctrl = expect_err("param a: float = 1.0;\nlet b = \x071.0;\n");
    assert_eq!(err_ctrl.span, ShaderDslSpan::new(2, 9));
    assert_eq!(
        err_ctrl.kind,
        ShaderDslErrorKind::ControlCharacter { byte: 0x07 }
    );

    let err_comment_ctrl = expect_err("// ok\n// bad \x00 comment\n");
    assert_eq!(err_comment_ctrl.span, ShaderDslSpan::new(2, 8));
    assert_eq!(
        err_comment_ctrl.kind,
        ShaderDslErrorKind::ControlCharacter { byte: 0x00 }
    );
}

#[test]
fn expression_nesting_depth_ceiling_fails_closed() {
    let depth = MAX_SHADER_DSL_EXPR_DEPTH + 4;
    let mut src = String::from("let x = ");
    for _ in 0..depth {
        src.push('(');
    }
    src.push_str("1.0");
    for _ in 0..depth {
        src.push(')');
    }
    src.push_str(";\n");

    let err = expect_err(&src);
    assert_eq!(
        err.kind,
        ShaderDslErrorKind::ExprDepthExceeded {
            max: MAX_SHADER_DSL_EXPR_DEPTH,
        }
    );
}

#[test]
fn syntax_literal_and_identifier_errors_report_line_and_col() {
    let err_semi = expect_err("param a: float = 1.0\n");
    assert_eq!(err_semi.span.line, 2);
    assert!(matches!(
        err_semi.kind,
        ShaderDslErrorKind::UnexpectedEof { .. }
    ));

    let err_suffix = expect_err("let x = 1.0f;\n");
    assert_eq!(err_suffix.span, ShaderDslSpan::new(1, 9));
    assert!(matches!(
        err_suffix.kind,
        ShaderDslErrorKind::InvalidLiteral { .. }
    ));

    let err_range_lit = expect_err("let x = 1e9;\n");
    assert!(matches!(
        err_range_lit.kind,
        ShaderDslErrorKind::InvalidLiteral { .. }
    ));

    let err_reserved = expect_err("let toon_ramp = 1.0;\n");
    assert_eq!(err_reserved.span, ShaderDslSpan::new(1, 5));
    assert!(matches!(
        err_reserved.kind,
        ShaderDslErrorKind::InvalidIdentifier { .. }
    ));

    let long_name = "a".repeat(65);
    let err_long = expect_err(&format!("let {long_name} = 1.0;\n"));
    assert!(matches!(
        err_long.kind,
        ShaderDslErrorKind::InvalidIdentifier { .. }
    ));
}

#[test]
fn type_mismatch_undefined_duplicate_channel_and_cycle_fail_closed() {
    let err_ty = expect_err("param c: color = color(1.0, 1.0, 1.0, 1.0);\nlet x: vec3 = c;\n");
    assert_eq!(err_ty.span.line, 2);
    assert!(matches!(
        err_ty.kind,
        ShaderDslErrorKind::TypeMismatch { .. }
    ));

    let err_add = expect_err(
        "param c: color = color(1.0, 1.0, 1.0, 1.0);\nparam f: float = 1.0;\nlet x = c + f;\n",
    );
    assert_eq!(err_add.span.line, 3);
    assert!(matches!(
        err_add.kind,
        ShaderDslErrorKind::TypeMismatch { .. }
    ));

    let err_dup = expect_err("param a: float = 1.0;\nlet a = 2.0;\n");
    assert_eq!(err_dup.span.line, 2);
    assert_eq!(
        err_dup.kind,
        ShaderDslErrorKind::DuplicateSymbol {
            name: "a".to_owned(),
        }
    );

    let err_fn = expect_err("let x = nope(1.0);\n");
    assert_eq!(
        err_fn.kind,
        ShaderDslErrorKind::UnknownFunction {
            name: "nope".to_owned(),
        }
    );

    let err_arity = expect_err("let x = dot(world_normal());\n");
    assert!(matches!(
        err_arity.kind,
        ShaderDslErrorKind::InvalidArity { .. }
    ));

    let err_ch = expect_err("let u = uv0();\nlet z = u.z;\n");
    assert_eq!(err_ch.span.line, 2);
    assert!(matches!(
        err_ch.kind,
        ShaderDslErrorKind::InvalidChannel { .. }
    ));

    let err_cycle = expect_err("let a = b + 1.0;\nlet b = a + 1.0;\n");
    assert!(matches!(
        err_cycle.kind,
        ShaderDslErrorKind::CycleDetected { .. }
    ));
}

#[test]
fn param_range_and_surface_block_errors_fail_closed() {
    let err_range = expect_err("param p: float = 0.5 range(2.0, 1.0);\n");
    assert!(matches!(
        err_range.kind,
        ShaderDslErrorKind::InvalidParamRange { .. }
    ));

    let err_step = expect_err("param p: float = 0.5 range(0.0, 1.0, -0.1);\n");
    assert!(matches!(
        err_step.kind,
        ShaderDslErrorKind::InvalidParamRange { .. }
    ));

    let err_no_albedo = expect_err("let a: float = 1.0;\nsurface { alpha: a }\n");
    assert!(matches!(
        err_no_albedo.kind,
        ShaderDslErrorKind::InvalidSurface { .. }
    ));

    let err_unknown_field =
        expect_err("let c = color(1.0, 1.0, 1.0, 1.0);\nsurface { albedo: c, bogus: c }\n");
    assert!(matches!(
        err_unknown_field.kind,
        ShaderDslErrorKind::InvalidSurface { .. }
    ));

    let err_dup_field =
        expect_err("let c = color(1.0, 1.0, 1.0, 1.0);\nsurface { albedo: c, albedo: c }\n");
    assert!(matches!(
        err_dup_field.kind,
        ShaderDslErrorKind::InvalidSurface { .. }
    ));

    let err_multi_surface = expect_err(
        "let c = color(1.0, 1.0, 1.0, 1.0);\nsurface { albedo: c }\nsurface { albedo: c }\n",
    );
    assert!(matches!(
        err_multi_surface.kind,
        ShaderDslErrorKind::InvalidSurface { .. }
    ));
}

#[test]
fn resource_budget_ceilings_fail_closed() {
    // 1. Param budget (> MAX_SHADER_PARAMS)
    let mut param_src = String::new();
    for i in 0..=MAX_SHADER_PARAMS {
        let _ = writeln!(param_src, "param p_{i}: float = 0.0;");
    }
    let err_param = expect_err(&param_src);
    assert_eq!(
        err_param.kind,
        ShaderDslErrorKind::ParamBudgetExceeded {
            count: MAX_SHADER_PARAMS + 1,
            max: MAX_SHADER_PARAMS,
        }
    );

    // 2. Texture slot budget (> MAX_SHADER_TEX_SLOTS)
    let mut tex_src = String::new();
    for i in 0..=MAX_SHADER_TEX_SLOTS {
        let _ = writeln!(tex_src, "tex t_{i};");
    }
    let err_tex = expect_err(&tex_src);
    assert_eq!(
        err_tex.kind,
        ShaderDslErrorKind::TexSlotBudgetExceeded {
            count: MAX_SHADER_TEX_SLOTS + 1,
            max: MAX_SHADER_TEX_SLOTS,
        }
    );

    // 3. Texture sample budget (> MAX_SHADER_SAMPLES)
    let mut sample_src = String::from("tex t0;\n");
    for i in 0..=MAX_SHADER_SAMPLES {
        let _ = writeln!(sample_src, "let s_{i}: color = sample_tex2d(t0);");
    }
    let err_sample = expect_err(&sample_src);
    assert_eq!(
        err_sample.kind,
        ShaderDslErrorKind::SampleBudgetExceeded {
            count: MAX_SHADER_SAMPLES + 1,
            max: MAX_SHADER_SAMPLES,
        }
    );

    // 4. Total node budget (> MAX_SHADER_NODES)
    let mut node_src = String::new();
    for i in 0..=MAX_SHADER_NODES {
        let _ = writeln!(node_src, "let c_{i}: float = 1.0;");
    }
    let err_node = expect_err(&node_src);
    assert_eq!(
        err_node.kind,
        ShaderDslErrorKind::NodeBudgetExceeded {
            count: MAX_SHADER_NODES + 1,
            max: MAX_SHADER_NODES,
        }
    );
}

#[test]
fn deep_binary_and_postfix_chains_and_span_edge_cases_fail_closed() {
    // Long binary operator chain must fail closed in parser before building deep Box AST.
    let mut bin_src = String::from("let x = 1.0");
    for _ in 0..(MAX_SHADER_DSL_EXPR_DEPTH + 4) {
        bin_src.push_str(" + 1.0");
    }
    bin_src.push_str(";\n");
    let err_bin = expect_err(&bin_src);
    assert_eq!(
        err_bin.kind,
        ShaderDslErrorKind::ExprDepthExceeded {
            max: MAX_SHADER_DSL_EXPR_DEPTH,
        }
    );

    // Long postfix channel chain must fail closed in parser before building deep Box AST.
    let mut post_src = String::from("let x = uv0()");
    for _ in 0..(MAX_SHADER_DSL_EXPR_DEPTH + 4) {
        post_src.push_str(".x");
    }
    post_src.push_str(";\n");
    let err_post = expect_err(&post_src);
    assert_eq!(
        err_post.kind,
        ShaderDslErrorKind::ExprDepthExceeded {
            max: MAX_SHADER_DSL_EXPR_DEPTH,
        }
    );

    // `range` diagnostic span must point at the `range` keyword (column 22).
    let err_range = expect_err("param p: float = 0.5 range(2.0, 1.0);\n");
    assert_eq!(err_range.span, ShaderDslSpan::new(1, 22));
    assert!(matches!(
        err_range.kind,
        ShaderDslErrorKind::InvalidParamRange { .. }
    ));

    // Negative literal followed by `.x` must reach channel typechecking consistently.
    let err_neg_ch = expect_err("let x = -1.0.x;\n");
    assert!(matches!(
        err_neg_ch.kind,
        ShaderDslErrorKind::InvalidChannel { .. }
    ));

    // Arity check precedes placeholder check uniformly across unary/binary built-ins.
    let err_unary_arity = expect_err("let x = abs(_, 1.0);\n");
    assert!(matches!(
        err_unary_arity.kind,
        ShaderDslErrorKind::InvalidArity { .. }
    ));
}
