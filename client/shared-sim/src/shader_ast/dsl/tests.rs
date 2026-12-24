//! Round-trip and built-in template tests for Shader text DSL (s-1048).

use super::*;
use crate::scene_store::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, ShaderMode};
use crate::shader_ast::{ShaderGraph, ShaderOp, ShaderValueType};
use alchemy_protocol::{edit_field_id, shader_mode};

fn assert_roundtrip(src: &str) -> ShaderGraph {
    let graph = match parse_shader_dsl(src) {
        Ok(g) => g,
        Err(err) => panic!("expected valid Shader DSL, got error: {err}\nsource:\n{src}"),
    };
    assert!(
        graph.is_valid(),
        "parsed graph must satisfy is_valid(), errors: {:?}",
        graph.errors
    );
    let formatted = format_shader_dsl(&graph);
    let reparsed = match parse_shader_dsl(&formatted) {
        Ok(g) => g,
        Err(err) => panic!("reparse failed: {err}\nformatted:\n{formatted}"),
    };
    assert_eq!(
        reparsed, graph,
        "parse(format(graph)) must equal graph\nformatted:\n{formatted}"
    );
    let reformatted = format_shader_dsl(&reparsed);
    assert_eq!(
        reformatted, formatted,
        "format must be idempotent on canonical graphs"
    );
    graph
}

#[test]
fn builtin_liltoon_template_parses_validates_and_roundtrips_verbatim() {
    let src = builtin_liltoon_dsl();
    let graph = assert_roundtrip(src);
    assert_eq!(format_shader_dsl(&graph), src);
    assert_eq!(graph.root.mode, ShaderMode::DualAst);
    assert!(graph.surface_output_idx.is_some());
    assert_eq!(graph.param_schema.params.len(), 11);
    assert_eq!(graph.param_schema.textures.len(), 2);
    assert_eq!(graph.sample_count, 2);
    assert!(graph.param_schema.find_param("base_color").is_some());
    assert!(graph.param_schema.find_param("shadow_border").is_some());
    assert!(graph.param_schema.find_param("rim_power").is_some());
    assert!(graph.param_schema.find_param("matcap_strength").is_some());
    assert!(graph.param_schema.find_texture("main_tex").is_some());
    assert!(graph.param_schema.find_texture("matcap_tex").is_some());
}

#[test]
fn builtin_pbs_template_parses_validates_and_roundtrips_verbatim() {
    let src = builtin_pbs_dsl();
    let graph = assert_roundtrip(src);
    assert_eq!(format_shader_dsl(&graph), src);
    assert!(graph.surface_output_idx.is_some());
    assert_eq!(graph.param_schema.params.len(), 4);
    assert_eq!(graph.param_schema.textures.len(), 1);
    assert_eq!(graph.sample_count, 1);
    assert!(graph.param_schema.find_param("metallic").is_some());
    assert!(graph.param_schema.find_param("roughness").is_some());
}

#[test]
fn roundtrip_covers_all_45_shader_ops_and_param_variants() {
    let src = r#"
        // Value params with 2/3/4-arg range and defaults, plus texture params
        param p_f: float = -0.25 range(-1.0, 2.0, 0.05, 1.0);
        param p_c: color = color(0.8, 0.7, 0.6, 1.0);
        param p_v4: vec4 = vec4(1.0, 2.0, 3.0, 4.0) range(0.0, 10.0, 0.5);
        tex t_main;
        tex t_matcap = comp(42);

        // Built-in fragment inputs & constants
        let uv: vec2 = uv0();
        let wn: vec3 = world_normal();
        let vd: vec3 = view_dir();
        let wp: vec3 = world_pos();
        let c_f: float = 0.5;
        let c_v2: vec2 = vec2(0.25, 0.75);
        let c_v3: vec3 = vec3(0.0, 1.0, 0.0);
        let c_v4: vec4 = vec4(1.0, 0.0, 0.0, 1.0);
        let c_col: color = color(0.2, 0.3, 0.4, 1.0);

        // Arithmetic & unary/binary/ternary math
        let m_add: float = p_f + c_f;
        let m_sub: float = m_add - c_f;
        let m_mul: color = p_c * c_f;
        let m_div: float = m_sub / c_f;
        let m_neg: float = -m_div;
        let m_abs: float = abs(m_neg);
        let m_sin: float = sin(m_abs);
        let m_cos: float = cos(m_sin);
        let m_sqrt: float = sqrt(m_abs);
        let m_floor: float = floor(m_sqrt);
        let m_ceil: float = ceil(m_floor);
        let m_fract: float = fract(m_ceil);
        let m_sat: float = saturate(m_fract);
        let m_om: float = one_minus(m_sat);
        let m_min: float = min(m_om, c_f);
        let m_max: float = max(m_min, c_f);
        let m_pow: float = pow(m_max, c_f);
        let m_step: float = step(c_f, m_pow);
        let m_lerp: color = lerp(m_mul, c_col, m_step);
        let m_clamp: color = clamp(m_lerp, c_f, m_max);
        let m_smooth: color = smoothstep(c_f, m_max, m_clamp);

        // Vector ops & MakeVec* & ExtractChannel
        let v_dot: float = dot(wn, vd);
        let v_cross: vec3 = cross(wn, wp);
        let v_len: float = length(v_cross);
        let v_norm: vec3 = normalize(v_cross);
        let v_refl: vec3 = reflect(vd, v_norm);
        let v_mk2: vec2 = vec2(v_dot, v_len);
        let v_mk3: vec3 = vec3(v_dot, v_len, m_sat);
        let v_mk4: vec4 = vec4(v_dot, v_len, m_sat, c_f);
        let v_mkc: color = color(v_dot, v_len, m_sat, c_f);
        let ch_x: float = v_mk2.x;
        let ch_y: float = v_mk3.y;
        let ch_z: float = p_v4.z;
        let ch_a: float = v_mkc.a;

        // Texture sampling & standard blocks (including sparse `_` optional ports)
        let s_def: color = sample_tex2d(t_main);
        let s_uv: color = sample_tex2d(t_main, uv);
        let b_toon: color = toon_ramp(s_uv, p_c, _, ch_x);
        let b_rim: color = rim_light(p_c, _, ch_y);
        let b_mc: color = matcap(t_matcap, _, ch_z, ch_a);
        let b_pbr: color = pbr_lighting(b_toon, _, _, v_refl);
        let combined: color = b_pbr + b_rim + b_mc + s_def + m_smooth;

        surface {
            albedo: combined,
            emission: c_col,
            alpha: ch_a,
            normal: v_norm,
        }
    "#;
    let graph = assert_roundtrip(src);
    assert_eq!(graph.sample_count, 3);
    assert!(graph.nodes.iter().any(|n| n.op == ShaderOp::ToonRamp));
    assert!(graph.nodes.iter().any(|n| n.op == ShaderOp::RimLight));
    assert!(graph.nodes.iter().any(|n| n.op == ShaderOp::MatCap));
    assert!(graph.nodes.iter().any(|n| n.op == ShaderOp::PbrLighting));
    assert!(graph.nodes.iter().any(|n| n.op == ShaderOp::ExtractChannel));
    assert!(graph.nodes.iter().any(|n| n.op == ShaderOp::SurfaceOut));

    // Verify sparse `_` optional port preservation on ToonRamp (in_c == 0, in_d != 0).
    let toon = match graph.nodes.iter().find(|n| n.op == ShaderOp::ToonRamp) {
        Some(n) => n,
        None => panic!("expected ToonRamp node"),
    };
    assert_eq!(toon.inputs[2], 0);
    assert_ne!(toon.inputs[3], 0);
}

#[test]
fn inline_expressions_out_of_order_lets_and_negative_zero_normalize_deterministically() {
    let src = r#"
        // Out-of-order let bindings, omitted type annotations, inline expressions, and -0.0
        let final_c = (a + b) * 0.5;
        let a = sample_tex2d(albedo_tex);
        let b = color(-0.0, 0.25, 0.5, 1.0);
        tex albedo_tex;
        surface {
            albedo: final_c,
        }
    "#;
    let graph = assert_roundtrip(src);
    assert!(graph.surface_output_idx.is_some());
    assert_eq!(graph.param_schema.textures.len(), 1);
    assert_eq!(graph.sample_count, 1);
}

#[test]
fn empty_and_surface_free_graphs_roundtrip() {
    let empty = assert_roundtrip("");
    assert!(empty.nodes.is_empty());
    assert!(empty.surface_output_idx.is_none());

    let no_surface = assert_roundtrip("param gain: float = 1.0;\nlet doubled = gain * 2.0;\n");
    assert!(no_surface.surface_output_idx.is_none());
    assert_eq!(no_surface.param_schema.params.len(), 1);
}

#[test]
fn scene_store_graph_with_irregular_slot_names_normalizes_and_roundtrips() {
    let mut store = SceneStore::new();
    let mut lamport = 0u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };

    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 1000,
            kind: ComponentKind::ShaderRoot,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1000,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(shader_mode::DUAL_AST),
            ts: next_ts(),
        })
        .is_success());

    struct NodeSpec<'a> {
        eid: u32,
        cid: u64,
        name: &'a str,
        op: ShaderOp,
        vt: ShaderValueType,
        inputs: [u64; 4],
    }

    // Node 101: empty name, Const Color
    // Node 102: reserved name "surface", Const Color
    // Node 103: duplicate/invalid name "bad name!", Add(101, 102)
    // Node 104: SurfaceOut(103)
    let specs = [
        NodeSpec {
            eid: 11,
            cid: 101,
            name: "",
            op: ShaderOp::Const,
            vt: ShaderValueType::Color,
            inputs: [0; 4],
        },
        NodeSpec {
            eid: 12,
            cid: 102,
            name: "surface",
            op: ShaderOp::Const,
            vt: ShaderValueType::Color,
            inputs: [0; 4],
        },
        NodeSpec {
            eid: 13,
            cid: 103,
            name: "bad name!",
            op: ShaderOp::Add,
            vt: ShaderValueType::Color,
            inputs: [101, 102, 0, 0],
        },
        NodeSpec {
            eid: 14,
            cid: 104,
            name: "",
            op: ShaderOp::SurfaceOut,
            vt: ShaderValueType::SurfaceOutput,
            inputs: [103, 0, 0, 0],
        },
    ];
    for NodeSpec {
        eid,
        cid,
        name,
        op,
        vt,
        inputs,
    } in specs
    {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: Some(10),
                ts: next_ts(),
            })
            .is_success());
        if !name.is_empty() {
            assert!(store
                .apply(CrdtOp::SetProperty {
                    node: eid,
                    prop_key: edit_field_id::NODE_NAME,
                    value: PropValue::Bytes(name.as_bytes().to_vec()),
                    ts: next_ts(),
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
                value: PropValue::U32(vt as u32),
                ts: next_ts(),
            })
            .is_success());
        let keys = [
            edit_field_id::SHADER_NODE_IN_A,
            edit_field_id::SHADER_NODE_IN_B,
            edit_field_id::SHADER_NODE_IN_C,
            edit_field_id::SHADER_NODE_IN_D,
        ];
        for (k, target) in keys.into_iter().zip(inputs) {
            if target != 0 {
                assert!(store
                    .apply(CrdtOp::SetComponentProperty {
                        component_id: cid,
                        prop_key: k,
                        value: PropValue::ComponentRef(target),
                        ts: next_ts(),
                    })
                    .is_success());
            }
        }
    }

    let extracted = match ShaderGraph::from_scene_store(&store, 1000) {
        Some(g) => g,
        None => panic!("expected extracted ShaderGraph"),
    };
    assert!(extracted.is_valid());
    let formatted = format_shader_dsl(&extracted);
    let reparsed = assert_roundtrip(&formatted);
    assert_eq!(reparsed.nodes.len(), 4);
    assert!(reparsed.surface_output_idx.is_some());
}

#[test]
fn operator_precedence_binds_mul_tighter_than_add_and_reverse_let_chain_succeeds() {
    let src = r#"
        param a: float = 1.0;
        param b: float = 2.0;
        param c: float = 3.0;
        let res = a + b * c;
    "#;
    let graph = assert_roundtrip(src);
    let res_node = match graph.nodes.iter().find(|n| n.name == "res") {
        Some(n) => n,
        None => panic!("expected 'res' node"),
    };
    assert_eq!(res_node.op, ShaderOp::Add);
    let rhs_node = match graph.find_node(res_node.inputs[1]) {
        Some(n) => n,
        None => panic!("expected rhs Mul node"),
    };
    assert_eq!(rhs_node.op, ShaderOp::Mul);

    // 40-step reverse-declared `let` chain must succeed without tripping expression depth.
    use std::fmt::Write as _;
    let mut rev_src = String::from("param seed: float = 1.0;\n");
    for i in 0..40usize {
        if i + 1 < 40 {
            let _ = writeln!(rev_src, "let v_{i} = v_{} + seed;", i + 1);
        } else {
            let _ = writeln!(rev_src, "let v_{i} = seed + seed;");
        }
    }
    let rev_graph = assert_roundtrip(&rev_src);
    assert_eq!(rev_graph.nodes.len(), 41);
}
