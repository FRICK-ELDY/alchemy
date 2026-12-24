//! Unit tests for deterministic WGSL emission, 16-byte uniform layout packing,
//! uniform control flow placement, and fail-closed IR rejection (s-1049).

#![forbid(unsafe_code)]

use crate::scene_store::ShaderMode;
use crate::shader_ast::{
    builtin_liltoon_dsl, builtin_pbs_dsl, parse_shader_dsl, ShaderGraph, ShaderGraphNode,
    ShaderGraphRoot, ShaderOp, ShaderValueType,
};

use super::{emit_wgsl, WgslEmitError};

fn parse_graph(src: &str) -> Result<ShaderGraph, String> {
    parse_shader_dsl(src).map_err(|errs| format!("DSL parse failed: {errs:?}"))
}

fn assert_all_texture_samples_before_discard(wgsl: &str) {
    let Some(fs_pos) = wgsl.find("fn fs_main") else {
        panic!("missing fn fs_main in emitted WGSL");
    };
    let fs_body = &wgsl[fs_pos..];
    let Some(discard_pos) = fs_body.find("discard;") else {
        panic!("missing screen-door discard in fs_main");
    };
    let mut search_from = 0usize;
    let mut sample_count = 0usize;
    while let Some(rel) = fs_body[search_from..].find("textureSample(") {
        let abs = search_from + rel;
        assert!(
            abs < discard_pos,
            "textureSample at byte {abs} must appear before discard at byte {discard_pos}"
        );
        sample_count += 1;
        search_from = abs + "textureSample(".len();
    }
    assert!(
        sample_count > 0,
        "expected at least one textureSample in fs_main"
    );
}

#[test]
fn emit_builtin_liltoon_is_deterministic_and_aligned() -> Result<(), String> {
    let graph = parse_graph(builtin_liltoon_dsl())?;
    let a = emit_wgsl(&graph).map_err(|e| format!("emit failed: {e:?}"))?;
    let b = emit_wgsl(&graph).map_err(|e| format!("emit failed: {e:?}"))?;
    assert_eq!(a, b);
    assert_eq!(a.texture_slot_count, 2);
    assert!(a.layout.total_size >= 16);
    assert_eq!(a.layout.total_size % 16, 0);

    for field in &a.layout.fields {
        let expected_align = match field.value_type {
            ShaderValueType::Float => 4,
            ShaderValueType::Color | ShaderValueType::Vec4 => 16,
            other => panic!("unexpected uniform field type: {other:?}"),
        };
        assert_eq!(field.byte_offset % expected_align, 0);
        assert!(field.byte_offset + field.byte_size <= a.layout.total_size);
    }

    let defaults = a.layout.pack_default_bytes();
    assert_eq!(defaults.len(), a.layout.total_size as usize);

    assert!(a
        .wgsl
        .contains("@group(0) @binding(0) var<uniform> uniforms: Uniforms;"));
    assert!(a
        .wgsl
        .contains("@group(1) @binding(0) var dual_sampler: sampler;"));
    assert!(a
        .wgsl
        .contains("@group(1) @binding(1) var<uniform> dual_params: DualAstParams;"));
    assert!(a
        .wgsl
        .contains("@group(1) @binding(2) var tex_0: texture_2d<f32>;"));
    assert!(a
        .wgsl
        .contains("@group(1) @binding(3) var tex_1: texture_2d<f32>;"));
    assert!(a
        .wgsl
        .contains("@group(2) @binding(0) var<uniform> world_lights: WorldLightsUniform;"));
    assert!(a.wgsl.contains("eval_toon_ramp_block("));
    assert!(a.wgsl.contains("eval_rim_light_block("));
    assert!(a.wgsl.contains("eval_matcap_block("));
    assert_all_texture_samples_before_discard(&a.wgsl);
    Ok(())
}

#[test]
fn emit_builtin_pbs_packs_defaults_at_exact_offsets() -> Result<(), String> {
    let graph = parse_graph(builtin_pbs_dsl())?;
    let emitted = emit_wgsl(&graph).map_err(|e| format!("emit failed: {e:?}"))?;
    assert_eq!(emitted.texture_slot_count, 1);
    assert_eq!(emitted.layout.total_size % 16, 0);

    // Name-sorted fields: base_color (Color @0), emission_color (Color @16),
    // metallic (Float @32), roughness (Float @36) -> total_size = 48.
    assert_eq!(emitted.layout.total_size, 48);
    let Some(base_f) = emitted.layout.find_field("base_color") else {
        return Err("missing base_color field".to_owned());
    };
    let Some(emis_f) = emitted.layout.find_field("emission_color") else {
        return Err("missing emission_color field".to_owned());
    };
    let Some(metal_f) = emitted.layout.find_field("metallic") else {
        return Err("missing metallic field".to_owned());
    };
    let Some(rough_f) = emitted.layout.find_field("roughness") else {
        return Err("missing roughness field".to_owned());
    };
    assert_eq!(base_f.byte_offset, 0);
    assert_eq!(emis_f.byte_offset, 16);
    assert_eq!(metal_f.byte_offset, 32);
    assert_eq!(rough_f.byte_offset, 36);

    let bytes = emitted.layout.pack_default_bytes();
    assert_eq!(bytes.len(), 48);
    let rough_bytes: [u8; 4] = bytes[36..40]
        .try_into()
        .map_err(|_| "slice len".to_owned())?;
    assert!((f32::from_le_bytes(rough_bytes) - 0.5).abs() < 1e-6);
    assert!(emitted.wgsl.contains("eval_pbr_lighting_block("));
    assert_all_texture_samples_before_discard(&emitted.wgsl);
    Ok(())
}

#[test]
fn emit_empty_params_and_mixed_alignment_layout() -> Result<(), String> {
    let empty_dsl = r#"
let c: color = color(0.25, 0.5, 0.75, 1.0);
surface {
    albedo: c,
}
"#;
    let g_empty = parse_graph(empty_dsl)?;
    let e_empty = emit_wgsl(&g_empty).map_err(|e| format!("emit failed: {e:?}"))?;
    assert_eq!(e_empty.layout.fields.len(), 0);
    assert_eq!(e_empty.layout.total_size, 16);
    assert!(e_empty.wgsl.contains("_reserved: vec4<f32>,"));
    assert_eq!(e_empty.layout.pack_default_bytes().len(), 16);

    // Mixed Float then Color forces explicit 12-byte padding before vec4<f32>.
    let mixed_dsl = r#"
param a_scalar: float = 0.75 range(0.0, 1.0);
param b_tint: color = color(0.1, 0.2, 0.3, 1.0);
param c_scalar: float = 2.0 range(0.0, 4.0);
let scaled: color = b_tint * a_scalar;
surface {
    albedo: scaled,
    alpha: c_scalar,
}
"#;
    let g_mixed = parse_graph(mixed_dsl)?;
    let e_mixed = emit_wgsl(&g_mixed).map_err(|e| format!("emit failed: {e:?}"))?;
    // a_scalar @0 (4B), pad 12B, b_tint @16 (16B), c_scalar @32 (4B), pad 12B -> 48B.
    assert_eq!(e_mixed.layout.total_size, 48);
    let Some(fa) = e_mixed.layout.find_field("a_scalar") else {
        return Err("missing a_scalar".to_owned());
    };
    let Some(fb) = e_mixed.layout.find_field("b_tint") else {
        return Err("missing b_tint".to_owned());
    };
    let Some(fc) = e_mixed.layout.find_field("c_scalar") else {
        return Err("missing c_scalar".to_owned());
    };
    assert_eq!(fa.byte_offset, 0);
    assert_eq!(fb.byte_offset, 16);
    assert_eq!(fc.byte_offset, 32);
    assert!(e_mixed.wgsl.contains("_pad_0: f32,"));
    assert!(e_mixed.wgsl.contains("p_b_tint: vec4<f32>,"));
    Ok(())
}

#[test]
fn emit_custom_graph_with_math_vectors_and_sampling() -> Result<(), String> {
    let custom_dsl = r#"
param gain: float = 1.2 range(0.0, 4.0);
param tint: color = color(0.9, 0.8, 0.7, 1.0);
tex albedo_tex;
let uv: vec2 = uv0();
let n: vec3 = world_normal();
let v: vec3 = view_dir();
let wp: vec3 = world_pos();
let d: float = dot(n, v);
let refl: vec3 = reflect(v, n);
let cr: vec3 = cross(n, refl);
let cr_n: vec3 = normalize(cr);
let l: float = length(cr_n);
let wave: float = sin(wp.x) + cos(wp.y);
let s_val: float = smoothstep(0.0, 1.0, saturate(abs(wave) / max(gain, 0.1)));
let p_val: float = pow(sqrt(max(s_val, 0.01)), 2.0);
let mix_val: float = lerp(p_val, one_minus(fract(ceil(floor(l)))), clamp(d, 0.0, 1.0));
let v2: vec2 = vec2(uv.x, uv.y);
let v3: vec3 = vec3(mix_val, mix_val, mix_val);
let v4: color = color(v3.x, v3.y, v3.z, 1.0);
let samp: color = sample_tex2d(albedo_tex, v2);
let final_c: color = samp * tint * v4;
surface {
    albedo: final_c,
    alpha: final_c.w,
}
"#;
    let graph = parse_graph(custom_dsl)?;
    let emitted = emit_wgsl(&graph).map_err(|e| format!("emit failed: {e:?}"))?;
    assert_all_texture_samples_before_discard(&emitted.wgsl);
    assert!(emitted.wgsl.contains("safe_div_f32("));
    assert!(emitted.wgsl.contains("safe_smoothstep_f32("));
    assert!(emitted.wgsl.contains("safe_normalize_vec3("));
    Ok(())
}

#[test]
fn emit_rejects_invalid_cyclic_and_missing_surface_graphs_fail_closed() {
    let root = ShaderGraphRoot {
        root_component_id: 1,
        root_entity_id: 1,
        mode: ShaderMode::DualAst,
        unpacked: false,
        enabled: true,
        schema_version: 1,
    };

    // 1) Missing SurfaceOut -> MissingSurfaceOutput
    let const_only = ShaderGraphNode {
        component_id: 10,
        owner_entity_id: 10,
        root_entity_id: 1,
        enabled: true,
        name: "c".to_owned(),
        op: ShaderOp::Const,
        value_type: ShaderValueType::Color,
        inputs: [0; 4],
        const_f32x4: [1.0; 4],
        param_range: [0.0, 1.0, 0.0, 0.0],
        param_u32: 0,
        texture_ref: 0,
    };
    let g_no_surf = ShaderGraph::from_parts(root, vec![const_only], Vec::new(), Vec::new());
    assert!(g_no_surf.is_valid());
    assert_eq!(
        emit_wgsl(&g_no_surf),
        Err(WgslEmitError::MissingSurfaceOutput)
    );

    // 2) Cyclic graph -> InvalidGraph with cycle_count > 0
    let cyc_a = ShaderGraphNode {
        component_id: 20,
        owner_entity_id: 20,
        root_entity_id: 1,
        enabled: true,
        name: "a".to_owned(),
        op: ShaderOp::Add,
        value_type: ShaderValueType::Float,
        inputs: [21, 21, 0, 0],
        const_f32x4: [0.0; 4],
        param_range: [0.0, 1.0, 0.0, 0.0],
        param_u32: 0,
        texture_ref: 0,
    };
    let cyc_b = ShaderGraphNode {
        component_id: 21,
        owner_entity_id: 21,
        root_entity_id: 1,
        enabled: true,
        name: "b".to_owned(),
        op: ShaderOp::Add,
        value_type: ShaderValueType::Float,
        inputs: [20, 20, 0, 0],
        const_f32x4: [0.0; 4],
        param_range: [0.0, 1.0, 0.0, 0.0],
        param_u32: 0,
        texture_ref: 0,
    };
    let g_cyc = ShaderGraph::from_parts(root, vec![cyc_a, cyc_b], Vec::new(), Vec::new());
    assert!(!g_cyc.is_valid());
    assert!(matches!(
        emit_wgsl(&g_cyc),
        Err(WgslEmitError::InvalidGraph { cycle_count, .. }) if cycle_count == 2
    ));
}

#[test]
fn emit_wgsl_fails_closed_on_manually_constructed_invalid_schema() -> Result<(), String> {
    let base_graph = parse_graph(builtin_pbs_dsl())?;

    let mut bad_ident = base_graph.clone();
    bad_ident.param_schema.params[0].name = "bad; inject()".to_owned();
    assert!(matches!(
        emit_wgsl(&bad_ident),
        Err(WgslEmitError::InvalidGraph { .. })
    ));

    let mut unsorted = base_graph.clone();
    unsorted.param_schema.params.reverse();
    assert!(matches!(
        emit_wgsl(&unsorted),
        Err(WgslEmitError::InvalidGraph { .. })
    ));

    let mut bad_slot = base_graph;
    bad_slot
        .param_schema
        .textures
        .push(crate::shader_ast::ShaderTextureDecl {
            name: "BadTex".to_owned(),
            tex_slot: crate::shader_ast::MAX_SHADER_TEX_SLOTS as u32,
            node_id: 9999,
            default_texture_ref: 0,
        });
    assert!(matches!(
        emit_wgsl(&bad_slot),
        Err(WgslEmitError::InvalidGraph { .. })
    ));
    Ok(())
}
