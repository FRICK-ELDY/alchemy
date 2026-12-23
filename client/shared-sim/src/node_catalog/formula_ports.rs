//! Shared port slices, category path constants, and entry builder for `FORMULA_NODE_CATALOG` (s-1056).

#![forbid(unsafe_code)]

use crate::dual_ast::{FormulaOp, FormulaValueType};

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

const fn imp_port(name: &'static str) -> NodePortSpec {
    NodePortSpec {
        name,
        lane: NodePortLane::Impulse,
        value_type: NodePortType::Impulse,
    }
}

const T_BOOL: NodePortType = NodePortType::Formula(FormulaValueType::Bool);
const T_F32: NodePortType = NodePortType::Formula(FormulaValueType::F32);
const T_VEC3: NodePortType = NodePortType::Formula(FormulaValueType::Vec3);
const T_QUAT: NodePortType = NodePortType::Formula(FormulaValueType::Quat);
const T_ANY: NodePortType = NodePortType::AnyData;

pub(super) const NO_PORTS: &[NodePortSpec] = &[];
pub(super) const IN_IMP: &[NodePortSpec] = &[imp_port("exec")];
pub(super) const OUT_IMP: &[NodePortSpec] = &[imp_port("next")];
pub(super) const OUT_ANY: &[NodePortSpec] = &[data_port("out", T_ANY)];
pub(super) const OUT_BOOL: &[NodePortSpec] = &[data_port("out", T_BOOL)];
pub(super) const OUT_F32: &[NodePortSpec] = &[data_port("out", T_F32)];
pub(super) const OUT_VEC3: &[NodePortSpec] = &[data_port("out", T_VEC3)];
pub(super) const OUT_QUAT: &[NodePortSpec] = &[data_port("out", T_QUAT)];

pub(super) const IN_1_ANY: &[NodePortSpec] = &[data_port("x", T_ANY)];
pub(super) const IN_1_F32: &[NodePortSpec] = &[data_port("x", T_F32)];
pub(super) const IN_1_BOOL: &[NodePortSpec] = &[data_port("x", T_BOOL)];
pub(super) const IN_1_VEC3: &[NodePortSpec] = &[data_port("v", T_VEC3)];
pub(super) const IN_2_ANY: &[NodePortSpec] = &[data_port("a", T_ANY), data_port("b", T_ANY)];
pub(super) const IN_2_F32_POW: &[NodePortSpec] =
    &[data_port("base", T_F32), data_port("exp", T_F32)];
pub(super) const IN_2_BOOL: &[NodePortSpec] = &[data_port("a", T_BOOL), data_port("b", T_BOOL)];
pub(super) const IN_2_VEC3: &[NodePortSpec] = &[data_port("a", T_VEC3), data_port("b", T_VEC3)];
pub(super) const IN_LERP: &[NodePortSpec] = &[
    data_port("a", T_ANY),
    data_port("b", T_ANY),
    data_port("t", T_F32),
];
pub(super) const IN_CLAMP: &[NodePortSpec] = &[
    data_port("x", T_ANY),
    data_port("min", T_ANY),
    data_port("max", T_ANY),
];
pub(super) const IN_SELECT: &[NodePortSpec] = &[
    data_port("cond", T_BOOL),
    data_port("then", T_ANY),
    data_port("else", T_ANY),
];
pub(super) const IN_SMOOTHSTEP: &[NodePortSpec] = &[
    data_port("edge0", T_F32),
    data_port("edge1", T_F32),
    data_port("x", T_F32),
];
pub(super) const IN_MAKE_VEC3: &[NodePortSpec] = &[
    data_port("x", T_F32),
    data_port("y", T_F32),
    data_port("z", T_F32),
];
pub(super) const IN_MAKE_QUAT: &[NodePortSpec] = &[
    data_port("axis_or_rx", T_ANY),
    data_port("angle_or_ry", T_F32),
    data_port("rz", T_F32),
];
pub(super) const IN_SET_ANY: &[NodePortSpec] = &[data_port("value", T_ANY), imp_port("exec")];
pub(super) const IN_SET_BOOL: &[NodePortSpec] = &[data_port("active", T_BOOL), imp_port("exec")];
pub(super) const IN_IF: &[NodePortSpec] = &[data_port("cond", T_BOOL), imp_port("exec")];
pub(super) const IN_DELAY: &[NodePortSpec] = &[data_port("seconds", T_F32), imp_port("exec")];
pub(super) const OUT_IMP_IF: &[NodePortSpec] = &[imp_port("true"), imp_port("false")];
pub(super) const OUT_IMP_SEQ: &[NodePortSpec] = &[imp_port("first"), imp_port("second")];
pub(super) const IN_DRIVE_DELTA: &[NodePortSpec] =
    &[data_port("delta_y", T_ANY), data_port("delta_yaw", T_F32)];

pub(super) const CAT_INPUT_CONST: &[&str] = &["Input", "Constants"];
pub(super) const CAT_INPUT_SCENE: &[&str] = &["Input", "Scene"];
pub(super) const CAT_INPUT_TIME: &[&str] = &["Input", "Time"];
pub(super) const CAT_MATH_ARITH: &[&str] = &["Math", "Arithmetic"];
pub(super) const CAT_MATH_TRIG: &[&str] = &["Math", "Trig"];
pub(super) const CAT_MATH_FUNC: &[&str] = &["Math", "Functions"];
pub(super) const CAT_MATH_VEC: &[&str] = &["Math", "Vector"];
pub(super) const CAT_LOGIC_CMP: &[&str] = &["Logic", "Comparison"];
pub(super) const CAT_LOGIC_BOOL: &[&str] = &["Logic", "Boolean"];
pub(super) const CAT_FLOW_CONTROL: &[&str] = &["Flow", "Control"];
pub(super) const CAT_FLOW_IMPULSE: &[&str] = &["Flow", "Impulse"];
pub(super) const CAT_DEBUG_DISPLAY: &[&str] = &["Debug", "Display"];
pub(super) const CAT_ACT_STATE: &[&str] = &["Actions", "State"];
pub(super) const CAT_ACT_SCENE: &[&str] = &["Actions", "Scene"];

#[allow(clippy::too_many_arguments)]
pub(super) const fn make_entry(
    key: &'static str,
    display_name: &'static str,
    category_path: &'static [&'static str],
    inputs: &'static [NodePortSpec],
    outputs: &'static [NodePortSpec],
    aliases: &'static [&'static str],
    dsl_symbol: Option<&'static str>,
    summary: &'static str,
    op: FormulaOp,
    default_value_type: FormulaValueType,
) -> NodeCatalogEntry {
    NodeCatalogEntry {
        key,
        domain: NodeDomain::Formula,
        display_name,
        category_path,
        inputs,
        outputs,
        aliases,
        dsl_symbol,
        summary,
        payload: NodePayloadSpec::Formula {
            op,
            default_value_type,
        },
    }
}
