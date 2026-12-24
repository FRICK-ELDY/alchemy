//! Shared port slices, category path constants, and entry builder for `SHADER_NODE_CATALOG` (s-1063).

#![forbid(unsafe_code)]

use crate::shader_ast::{ShaderOp, ShaderValueType};

use super::entry::{
    NodeCatalogEntry, NodeDomain, NodePayloadSpec, NodePortLane, NodePortSpec, NodePortType,
};

const fn data_port(name: &'static str, ty: NodePortType) -> NodePortSpec {
    NodePortSpec {
        name,
        lane: NodePortLane::Dataflow,
        value_type: ty,
    }
}

const T_FLOAT: NodePortType = NodePortType::Shader(ShaderValueType::Float);
const T_VEC2: NodePortType = NodePortType::Shader(ShaderValueType::Vec2);
const T_VEC3: NodePortType = NodePortType::Shader(ShaderValueType::Vec3);
const T_VEC4: NodePortType = NodePortType::Shader(ShaderValueType::Vec4);
const T_COLOR: NodePortType = NodePortType::Shader(ShaderValueType::Color);
const T_TEX2D: NodePortType = NodePortType::Shader(ShaderValueType::Texture2D);
const T_ANY: NodePortType = NodePortType::AnyData;

pub(super) const NO_PORTS: &[NodePortSpec] = &[];
pub(super) const OUT_ANY: &[NodePortSpec] = &[data_port("out", T_ANY)];
pub(super) const OUT_FLOAT: &[NodePortSpec] = &[data_port("out", T_FLOAT)];
pub(super) const OUT_VEC2: &[NodePortSpec] = &[data_port("out", T_VEC2)];
pub(super) const OUT_VEC3: &[NodePortSpec] = &[data_port("out", T_VEC3)];
pub(super) const OUT_VEC4: &[NodePortSpec] = &[data_port("out", T_VEC4)];
pub(super) const OUT_COLOR: &[NodePortSpec] = &[data_port("out", T_COLOR)];
pub(super) const OUT_TEX2D: &[NodePortSpec] = &[data_port("out", T_TEX2D)];

pub(super) const IN_1_ANY: &[NodePortSpec] = &[data_port("x", T_ANY)];
pub(super) const IN_2_ANY: &[NodePortSpec] = &[data_port("a", T_ANY), data_port("b", T_ANY)];
pub(super) const IN_2_POW: &[NodePortSpec] = &[data_port("base", T_ANY), data_port("exp", T_ANY)];
pub(super) const IN_2_STEP: &[NodePortSpec] = &[data_port("edge", T_ANY), data_port("x", T_ANY)];
pub(super) const IN_2_VEC3: &[NodePortSpec] = &[data_port("a", T_VEC3), data_port("b", T_VEC3)];
pub(super) const IN_REFLECT: &[NodePortSpec] = &[data_port("i", T_VEC3), data_port("n", T_VEC3)];
pub(super) const IN_LERP: &[NodePortSpec] = &[
    data_port("a", T_ANY),
    data_port("b", T_ANY),
    data_port("t", T_FLOAT),
];
pub(super) const IN_CLAMP: &[NodePortSpec] = &[
    data_port("x", T_ANY),
    data_port("min", T_ANY),
    data_port("max", T_ANY),
];
pub(super) const IN_SMOOTHSTEP: &[NodePortSpec] = &[
    data_port("edge0", T_ANY),
    data_port("edge1", T_ANY),
    data_port("x", T_ANY),
];
pub(super) const IN_MAKE_VEC2: &[NodePortSpec] =
    &[data_port("x", T_FLOAT), data_port("y", T_FLOAT)];
pub(super) const IN_MAKE_VEC3: &[NodePortSpec] = &[
    data_port("x", T_FLOAT),
    data_port("y", T_FLOAT),
    data_port("z", T_FLOAT),
];
pub(super) const IN_MAKE_VEC4: &[NodePortSpec] = &[
    data_port("x", T_FLOAT),
    data_port("y", T_FLOAT),
    data_port("z", T_FLOAT),
    data_port("w", T_FLOAT),
];
pub(super) const IN_SAMPLE_TEX2D: &[NodePortSpec] =
    &[data_port("tex", T_TEX2D), data_port("uv", T_VEC2)];
pub(super) const IN_TOON_RAMP: &[NodePortSpec] = &[
    data_port("base", T_COLOR),
    data_port("shadow", T_COLOR),
    data_port("border", T_FLOAT),
    data_port("blur", T_FLOAT),
];
pub(super) const IN_RIM_LIGHT: &[NodePortSpec] = &[
    data_port("color", T_COLOR),
    data_port("power", T_FLOAT),
    data_port("strength", T_FLOAT),
    data_port("border", T_FLOAT),
];
pub(super) const IN_MATCAP: &[NodePortSpec] = &[
    data_port("tex", T_TEX2D),
    data_port("tint", T_COLOR),
    data_port("strength", T_FLOAT),
    data_port("mask", T_FLOAT),
];
pub(super) const IN_PBR_LIGHTING: &[NodePortSpec] = &[
    data_port("base", T_COLOR),
    data_port("metallic", T_FLOAT),
    data_port("roughness", T_FLOAT),
    data_port("normal", T_VEC3),
];
pub(super) const IN_SURFACE_OUT: &[NodePortSpec] = &[
    data_port("albedo", T_COLOR),
    data_port("emission", T_COLOR),
    data_port("alpha", T_FLOAT),
    data_port("normal", T_VEC3),
];

pub(super) const CAT_PARAMETERS: &[&str] = &["Parameters"];
pub(super) const CAT_INPUT_CONST: &[&str] = &["Input", "Constants"];
pub(super) const CAT_INPUT_GEOMETRY: &[&str] = &["Input", "Geometry"];
pub(super) const CAT_MATH_ARITH: &[&str] = &["Math", "Arithmetic"];
pub(super) const CAT_MATH_TRIG: &[&str] = &["Math", "Trig"];
pub(super) const CAT_MATH_FUNC: &[&str] = &["Math", "Functions"];
pub(super) const CAT_MATH_VEC: &[&str] = &["Math", "Vector"];
pub(super) const CAT_TEXTURE: &[&str] = &["Texture"];
pub(super) const CAT_LIGHTING: &[&str] = &["Lighting"];
pub(super) const CAT_OUTPUT: &[&str] = &["Output"];

#[allow(clippy::too_many_arguments)]
pub(super) const fn make_shader_entry(
    key: &'static str,
    display_name: &'static str,
    category_path: &'static [&'static str],
    inputs: &'static [NodePortSpec],
    outputs: &'static [NodePortSpec],
    aliases: &'static [&'static str],
    dsl_symbol: Option<&'static str>,
    summary: &'static str,
    op: ShaderOp,
    default_value_type: ShaderValueType,
) -> NodeCatalogEntry {
    NodeCatalogEntry {
        key,
        domain: NodeDomain::Shader,
        display_name,
        category_path,
        inputs,
        outputs,
        aliases,
        dsl_symbol,
        summary,
        payload: NodePayloadSpec::Shader {
            op,
            default_value_type,
        },
    }
}
