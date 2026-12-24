//! Static `ShaderOp` catalog table covering all 45 Shader operations 1:1 (s-1063).
//!
//! Guarantees:
//! - [`SHADER_NODE_CATALOG`] is indexed 1:1 by `ShaderOp as usize` (`0..=44`), verified at
//!   compile time by a `const` invariant block.
//! - Every entry declares non-empty `category_path`, unique `key`, valid `default_value_type`,
//!   and port specifications matching `shader_ast::op_shader_input_count` / `op_has_shader_data_out`.
//!
//! Non-guarantees:
//! - WGSL code generation or GPU PSO compilation (see `shader_ast::wgsl_emit`).

#![forbid(unsafe_code)]

use crate::shader_ast::{ShaderOp, ShaderValueType};

use super::entry::{NodeCatalogEntry, NodePayloadSpec};
use super::shader_ports::{
    make_shader_entry, CAT_INPUT_CONST, CAT_INPUT_GEOMETRY, CAT_MATH_ARITH, CAT_MATH_FUNC,
    CAT_MATH_TRIG, CAT_PARAMETERS, IN_1_ANY, IN_2_ANY, IN_2_POW, IN_2_STEP, IN_CLAMP, IN_LERP,
    IN_SMOOTHSTEP, NO_PORTS, OUT_ANY, OUT_COLOR, OUT_FLOAT, OUT_TEX2D, OUT_VEC2, OUT_VEC3,
    OUT_VEC4,
};
use super::shader_surface::SHADER_SURFACE_ENTRIES;

const SHADER_CORE_ENTRIES: [NodeCatalogEntry; 30] = [
    // 0..=3: Parameters
    make_shader_entry(
        "shader.param.float",
        "ParamFloat",
        CAT_PARAMETERS,
        NO_PORTS,
        OUT_FLOAT,
        &["param", "float", "scalar", "slider"],
        Some("param"),
        "Exposed scalar float material parameter",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.param.color",
        "ParamColor",
        CAT_PARAMETERS,
        NO_PORTS,
        OUT_COLOR,
        &["param", "color", "rgba", "tint"],
        None,
        "Exposed RGBA color material parameter",
        ShaderOp::ParamColor,
        ShaderValueType::Color,
    ),
    make_shader_entry(
        "shader.param.vec4",
        "ParamVec4",
        CAT_PARAMETERS,
        NO_PORTS,
        OUT_VEC4,
        &["param", "vec4", "vector"],
        None,
        "Exposed 4-component float vector parameter",
        ShaderOp::ParamVec4,
        ShaderValueType::Vec4,
    ),
    make_shader_entry(
        "shader.param.texture",
        "ParamTexture",
        CAT_PARAMETERS,
        NO_PORTS,
        OUT_TEX2D,
        &["tex", "texture", "tex2d", "image"],
        Some("tex"),
        "Exposed 2D texture slot material parameter",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
    ),
    // 4: Constant
    make_shader_entry(
        "shader.input.const",
        "Const",
        CAT_INPUT_CONST,
        NO_PORTS,
        OUT_ANY,
        &["literal", "constant", "value"],
        None,
        "Typed numeric or color shader constant",
        ShaderOp::Const,
        ShaderValueType::Float,
    ),
    // 5..=8: Built-in fragment geometry inputs
    make_shader_entry(
        "shader.input.uv0",
        "Uv0",
        CAT_INPUT_GEOMETRY,
        NO_PORTS,
        OUT_VEC2,
        &["uv", "texcoord"],
        Some("uv0"),
        "Primary mesh UV texture coordinate",
        ShaderOp::Uv0,
        ShaderValueType::Vec2,
    ),
    make_shader_entry(
        "shader.input.world_normal",
        "WorldNormal",
        CAT_INPUT_GEOMETRY,
        NO_PORTS,
        OUT_VEC3,
        &["normal", "nrm"],
        Some("world_normal"),
        "Interpolated world-space surface normal",
        ShaderOp::WorldNormal,
        ShaderValueType::Vec3,
    ),
    make_shader_entry(
        "shader.input.view_dir",
        "ViewDir",
        CAT_INPUT_GEOMETRY,
        NO_PORTS,
        OUT_VEC3,
        &["view", "camera_dir"],
        Some("view_dir"),
        "Normalized world-space view direction",
        ShaderOp::ViewDir,
        ShaderValueType::Vec3,
    ),
    make_shader_entry(
        "shader.input.world_pos",
        "WorldPos",
        CAT_INPUT_GEOMETRY,
        NO_PORTS,
        OUT_VEC3,
        &["position", "pos"],
        Some("world_pos"),
        "World-space fragment position",
        ShaderOp::WorldPos,
        ShaderValueType::Vec3,
    ),
    // 9..=13: Arithmetic
    make_shader_entry(
        "shader.math.add",
        "Add",
        CAT_MATH_ARITH,
        IN_2_ANY,
        OUT_ANY,
        &["+", "plus", "sum"],
        Some("+"),
        "Component-wise addition",
        ShaderOp::Add,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.sub",
        "Sub",
        CAT_MATH_ARITH,
        IN_2_ANY,
        OUT_ANY,
        &["-", "minus", "subtract"],
        Some("-"),
        "Component-wise subtraction",
        ShaderOp::Sub,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.mul",
        "Mul",
        CAT_MATH_ARITH,
        IN_2_ANY,
        OUT_ANY,
        &["*", "multiply", "scale"],
        Some("*"),
        "Component-wise multiplication (or vector * scalar)",
        ShaderOp::Mul,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.div",
        "Div",
        CAT_MATH_ARITH,
        IN_2_ANY,
        OUT_ANY,
        &["/", "divide"],
        Some("/"),
        "Component-wise safe division",
        ShaderOp::Div,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.neg",
        "Neg",
        CAT_MATH_ARITH,
        IN_1_ANY,
        OUT_ANY,
        &["negate", "unary minus"],
        Some("-"),
        "Component-wise negation",
        ShaderOp::Neg,
        ShaderValueType::Float,
    ),
    // 14..=29: Math functions & trig
    make_shader_entry(
        "shader.math.abs",
        "Abs",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["absolute"],
        Some("abs"),
        "Component-wise absolute value",
        ShaderOp::Abs,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.sin",
        "Sin",
        CAT_MATH_TRIG,
        IN_1_ANY,
        OUT_ANY,
        &["sine"],
        Some("sin"),
        "Component-wise sine (radians)",
        ShaderOp::Sin,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.cos",
        "Cos",
        CAT_MATH_TRIG,
        IN_1_ANY,
        OUT_ANY,
        &["cosine"],
        Some("cos"),
        "Component-wise cosine (radians)",
        ShaderOp::Cos,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.sqrt",
        "Sqrt",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["square root"],
        Some("sqrt"),
        "Component-wise safe square root",
        ShaderOp::Sqrt,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.floor",
        "Floor",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["round down"],
        Some("floor"),
        "Component-wise floor",
        ShaderOp::Floor,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.ceil",
        "Ceil",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["round up"],
        Some("ceil"),
        "Component-wise ceiling",
        ShaderOp::Ceil,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.fract",
        "Fract",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["frac", "fractional"],
        Some("fract"),
        "Component-wise fractional part (x - floor(x))",
        ShaderOp::Fract,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.saturate",
        "Saturate",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["clamp01"],
        Some("saturate"),
        "Clamp each component to [0.0, 1.0]",
        ShaderOp::Saturate,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.one_minus",
        "OneMinus",
        CAT_MATH_FUNC,
        IN_1_ANY,
        OUT_ANY,
        &["invert", "1-x"],
        Some("one_minus"),
        "Compute 1.0 - x component-wise",
        ShaderOp::OneMinus,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.min",
        "Min",
        CAT_MATH_FUNC,
        IN_2_ANY,
        OUT_ANY,
        &["minimum"],
        Some("min"),
        "Component-wise minimum",
        ShaderOp::Min,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.max",
        "Max",
        CAT_MATH_FUNC,
        IN_2_ANY,
        OUT_ANY,
        &["maximum"],
        Some("max"),
        "Component-wise maximum",
        ShaderOp::Max,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.pow",
        "Pow",
        CAT_MATH_FUNC,
        IN_2_POW,
        OUT_ANY,
        &["power", "exponent"],
        Some("pow"),
        "Component-wise safe power (base^exp)",
        ShaderOp::Pow,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.step",
        "Step",
        CAT_MATH_FUNC,
        IN_2_STEP,
        OUT_ANY,
        &["threshold"],
        Some("step"),
        "Return 0.0 if x < edge else 1.0",
        ShaderOp::Step,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.lerp",
        "Lerp",
        CAT_MATH_FUNC,
        IN_LERP,
        OUT_ANY,
        &["mix", "interpolate"],
        Some("lerp"),
        "Linear interpolation between a and b by t",
        ShaderOp::Lerp,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.clamp",
        "Clamp",
        CAT_MATH_FUNC,
        IN_CLAMP,
        OUT_ANY,
        &["limit", "bound"],
        Some("clamp"),
        "Clamp x between min and max",
        ShaderOp::Clamp,
        ShaderValueType::Float,
    ),
    make_shader_entry(
        "shader.math.smoothstep",
        "Smoothstep",
        CAT_MATH_FUNC,
        IN_SMOOTHSTEP,
        OUT_ANY,
        &["hermite", "ramp"],
        Some("smoothstep"),
        "Smooth Hermite interpolation between edge0 and edge1",
        ShaderOp::Smoothstep,
        ShaderValueType::Float,
    ),
];

const fn concat_shader_catalog() -> [NodeCatalogEntry; 45] {
    let mut out = [SHADER_CORE_ENTRIES[0]; 45];
    let mut i = 0;
    while i < 30 {
        out[i] = SHADER_CORE_ENTRIES[i];
        i += 1;
    }
    let mut j = 0;
    while j < 15 {
        out[30 + j] = SHADER_SURFACE_ENTRIES[j];
        j += 1;
    }
    out
}

const SHADER_NODE_CATALOG_STORAGE: [NodeCatalogEntry; 45] = concat_shader_catalog();

/// Complete static catalog of all [`ShaderOp`] variants, ordered by discriminant `0..=44`.
pub static SHADER_NODE_CATALOG: &[NodeCatalogEntry] = &SHADER_NODE_CATALOG_STORAGE;

/// Look up the static [`NodeCatalogEntry`] for a [`ShaderOp`] in O(1).
#[inline]
#[must_use]
pub const fn shader_catalog_entry(op: ShaderOp) -> &'static NodeCatalogEntry {
    &SHADER_NODE_CATALOG[op as usize]
}

// Compile-time invariants:
// 1. `SHADER_NODE_CATALOG.len()` matches `ShaderOp::LABELS.len()` (1:1 coverage).
// 2. Entry at index `i` carries `NodePayloadSpec::Shader { op, default_value_type }` with
//    `op as usize == i` and `op.accepts_output_type(default_value_type)`.
const _: () = {
    assert!(
        SHADER_NODE_CATALOG.len() == ShaderOp::LABELS.len(),
        "SHADER_NODE_CATALOG must match ShaderOp::LABELS 1:1"
    );
    let mut i = 0;
    while i < SHADER_NODE_CATALOG.len() {
        let entry = &SHADER_NODE_CATALOG[i];
        match entry.payload {
            NodePayloadSpec::Shader {
                op,
                default_value_type,
            } => {
                assert!(
                    op as usize == i,
                    "SHADER_NODE_CATALOG index must match ShaderOp discriminant"
                );
                assert!(
                    op.accepts_output_type(default_value_type),
                    "SHADER_NODE_CATALOG default_value_type must be accepted by ShaderOp"
                );
            }
            NodePayloadSpec::Formula { .. } => {
                panic!("SHADER_NODE_CATALOG must not contain Formula entries");
            }
        }
        i += 1;
    }
};
