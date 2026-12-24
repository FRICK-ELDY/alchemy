//! Unit tests for `MaterialDynamicParams` canonical codec and schema reconciliation (s-1050).

#![forbid(unsafe_code)]

use alchemy_protocol::{
    is_valid_material_dynamic_params_bytes, MAX_MATERIAL_DYNAMIC_PARAMS_BYTES,
    MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES,
};

use super::dynamic_params::{
    pack_dual_ast_uniform_bytes, resolve_dual_ast_texture_refs, resolve_effective_param_value,
    resolve_effective_texture_ref, DynamicParamValue, DynamicParamsError, MaterialDynamicParams,
};
use super::schema::{ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl};
use super::types::ShaderValueType;
use super::wgsl_emit::ShaderUniformLayout;

fn sample_schema() -> ShaderParamSchema {
    ShaderParamSchema {
        params: vec![
            ShaderParamDecl {
                name: "base_color".to_owned(),
                node_id: 10,
                value_type: ShaderValueType::Color,
                default_value: [0.8, 0.7, 0.6, 1.0],
                range: [0.0, 1.0, 0.01, 0.0],
            },
            ShaderParamDecl {
                name: "roughness".to_owned(),
                node_id: 11,
                value_type: ShaderValueType::Float,
                default_value: [0.5, 0.0, 0.0, 0.0],
                range: [0.04, 1.0, 0.01, 0.0],
            },
            ShaderParamDecl {
                name: "uv_st".to_owned(),
                node_id: 12,
                value_type: ShaderValueType::Vec4,
                default_value: [1.0, 1.0, 0.0, 0.0],
                range: [-10.0, 10.0, 0.1, 0.0],
            },
        ],
        textures: vec![
            ShaderTextureDecl {
                name: "albedo_tex".to_owned(),
                node_id: 20,
                tex_slot: 0,
                default_texture_ref: 700,
            },
            ShaderTextureDecl {
                name: "normal_tex".to_owned(),
                node_id: 21,
                tex_slot: 1,
                default_texture_ref: 0,
            },
        ],
    }
}

fn read_f32_le(buf: &[u8], offset: u32) -> f32 {
    let start = offset as usize;
    let Ok(raw) = <[u8; 4]>::try_from(&buf[start..start + 4]) else {
        panic!("uniform slice out of bounds at offset {offset}");
    };
    f32::from_le_bytes(raw)
}

#[test]
fn dynamic_params_encode_decode_is_deterministic_independent_of_insertion_order() {
    let mut a = MaterialDynamicParams::new();
    assert!(a
        .set("uv_st", DynamicParamValue::Vec4([2.0, 3.0, 0.5, -0.5]))
        .is_ok());
    assert!(a.set("roughness", DynamicParamValue::Float(0.25)).is_ok());
    assert!(a
        .set("albedo_tex", DynamicParamValue::TextureRef(900))
        .is_ok());
    assert!(a
        .set("base_color", DynamicParamValue::Color([0.1, 0.2, 0.3, 1.0]))
        .is_ok());

    let mut b = MaterialDynamicParams::new();
    assert!(b
        .set("albedo_tex", DynamicParamValue::TextureRef(900))
        .is_ok());
    assert!(b
        .set("base_color", DynamicParamValue::Color([0.1, 0.2, 0.3, 1.0]))
        .is_ok());
    assert!(b.set("roughness", DynamicParamValue::Float(0.25)).is_ok());
    assert!(b
        .set("uv_st", DynamicParamValue::Vec4([2.0, 3.0, 0.5, -0.5]))
        .is_ok());

    let Ok(bytes_a) = a.encode() else {
        panic!("encoding valid params A must succeed");
    };
    let Ok(bytes_b) = b.encode() else {
        panic!("encoding valid params B must succeed");
    };
    assert_eq!(bytes_a, bytes_b);
    assert!(is_valid_material_dynamic_params_bytes(&bytes_a));

    let Ok(decoded) = MaterialDynamicParams::decode(&bytes_a) else {
        panic!("decoding canonical bytes must succeed");
    };
    assert_eq!(decoded, a);

    // Empty roundtrip uses 0 bytes.
    let empty = MaterialDynamicParams::new();
    assert_eq!(empty.encode(), Ok(Vec::new()));
    assert_eq!(MaterialDynamicParams::decode(&[]), Ok(empty));
}

#[test]
fn dynamic_params_fail_closed_on_invalid_inputs_and_ceilings() {
    let mut params = MaterialDynamicParams::new();
    assert_eq!(
        params.set("1bad", DynamicParamValue::Float(1.0)),
        Err(DynamicParamsError::InvalidName)
    );
    assert_eq!(
        params.set("gain", DynamicParamValue::Float(f32::NAN)),
        Err(DynamicParamsError::NonFiniteFloat)
    );
    assert_eq!(
        params.set(
            "tint",
            DynamicParamValue::Color([1.0, f32::INFINITY, 0.0, 1.0])
        ),
        Err(DynamicParamsError::NonFiniteFloat)
    );

    // Exceed entry ceiling.
    for i in 0..MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES {
        assert!(params
            .set(format!("p_{i:02}"), DynamicParamValue::Float(i as f32))
            .is_ok());
    }
    assert_eq!(
        params.set("overflow", DynamicParamValue::Float(0.0)),
        Err(DynamicParamsError::EntryCountInvalid)
    );

    // Exceed byte ceiling even when entry count <= 40.
    let mut big = MaterialDynamicParams::new();
    for i in 0..18 {
        let name = format!("param_{i:02}_{}", "x".repeat(52));
        assert!(big.set(name, DynamicParamValue::Vec4([1.0; 4])).is_ok());
    }
    assert_eq!(big.encode(), Err(DynamicParamsError::PayloadTooLarge));

    // Malformed decode inputs fail closed.
    assert_eq!(
        MaterialDynamicParams::decode(b"BAD!"),
        Err(DynamicParamsError::MalformedFormat)
    );
    assert_eq!(
        MaterialDynamicParams::decode(&vec![0u8; MAX_MATERIAL_DYNAMIC_PARAMS_BYTES + 1]),
        Err(DynamicParamsError::PayloadTooLarge)
    );
}

#[test]
fn schema_reconciliation_ignores_unknown_keys_and_falls_back_for_missing_or_mismatched() {
    let schema = sample_schema();
    let layout = ShaderUniformLayout::from_schema(&schema);

    let mut overrides = MaterialDynamicParams::new();
    // Valid override for roughness.
    assert!(overrides
        .set("roughness", DynamicParamValue::Float(0.15))
        .is_ok());
    // Type mismatch for base_color (Float instead of Color) -> must fall back to default.
    assert!(overrides
        .set("base_color", DynamicParamValue::Float(0.99))
        .is_ok());
    // Unknown key removed from shader -> must be ignored fail-closed.
    assert!(overrides
        .set("deleted_param", DynamicParamValue::Float(42.0))
        .is_ok());
    // Texture override for slot 1; slot 0 missing -> falls back to default 700.
    assert!(overrides
        .set("normal_tex", DynamicParamValue::TextureRef(888))
        .is_ok());
    // Unknown texture key -> ignored.
    assert!(overrides
        .set("removed_tex", DynamicParamValue::TextureRef(999))
        .is_ok());

    let packed = pack_dual_ast_uniform_bytes(&layout, &overrides);
    assert_eq!(packed.len(), layout.total_size as usize);
    assert_eq!(packed, layout.pack_with_overrides(&overrides));

    let Some(f_color) = layout.find_field("base_color") else {
        panic!("base_color field missing");
    };
    assert!((read_f32_le(&packed, f_color.byte_offset) - 0.8).abs() < 1e-6);
    assert!((read_f32_le(&packed, f_color.byte_offset + 4) - 0.7).abs() < 1e-6);

    let Some(f_rough) = layout.find_field("roughness") else {
        panic!("roughness field missing");
    };
    assert!((read_f32_le(&packed, f_rough.byte_offset) - 0.15).abs() < 1e-6);

    // Missing key `uv_st` falls back to default `[1.0, 1.0, 0.0, 0.0]`.
    let Some(f_uv) = layout.find_field("uv_st") else {
        panic!("uv_st field missing");
    };
    assert!((read_f32_le(&packed, f_uv.byte_offset) - 1.0).abs() < 1e-6);
    assert!((read_f32_le(&packed, f_uv.byte_offset + 4) - 1.0).abs() < 1e-6);
    assert!((read_f32_le(&packed, f_uv.byte_offset + 8) - 0.0).abs() < 1e-6);

    assert_eq!(
        resolve_effective_param_value(&schema.params[0], &overrides),
        [0.8, 0.7, 0.6, 1.0]
    );
    assert_eq!(
        resolve_effective_param_value(&schema.params[1], &overrides),
        [0.15, 0.0, 0.0, 0.0]
    );

    let tex_slots = resolve_dual_ast_texture_refs(&schema, &overrides);
    assert_eq!(tex_slots[0], 700);
    assert_eq!(tex_slots[1], 888);
    assert_eq!(
        resolve_effective_texture_ref(&schema.textures[0], &overrides),
        700
    );
    assert_eq!(
        resolve_effective_texture_ref(&schema.textures[1], &overrides),
        888
    );
}
