//! Static metadata types shared by Formula and Shader `NodeCatalog` entries (s-1056).
//!
//! Guarantees:
//! - All descriptors are `'static` `Copy` data with zero heap allocations.
//! - [`NodeDomain::from_u32`] fails closed (`None`) on unknown wire discriminants.
//!
//! Non-guarantees:
//! - Dynamic runtime registration of untrusted third-party node types.

#![forbid(unsafe_code)]

use crate::dual_ast::{FormulaOp, FormulaValueType};
use crate::shader_ast::{ShaderOp, ShaderValueType};

/// Node graph domain hosted by the shared [`super::NodeCatalogEntry`] registry.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NodeDomain {
    /// Dual-AST reactive logic / Formula graph (`FormulaRoot` / `FormulaNode`).
    #[default]
    Formula = 0,
    /// Dual-AST shader material graph (`ShaderRoot` / `ShaderNode`, s-1063).
    Shader = 1,
}

impl NodeDomain {
    /// UI / wire labels aligned 1:1 with discriminants `0..=1`.
    pub const LABELS: &'static [&'static str] = &["Formula", "Shader"];

    /// Parse from wire `u32` discriminant (unknown fails closed to `None`).
    #[inline]
    #[must_use]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Formula),
            1 => Some(Self::Shader),
            _ => None,
        }
    }

    /// Stable canonical label for UI tabs and diagnostics.
    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        Self::LABELS[self as usize]
    }
}

/// Execution lane of a node port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodePortLane {
    /// Continuous Dataflow value port (`in_a..=in_c` / `DataOut`).
    Dataflow,
    /// Discrete Impulse trigger/sink port (`impulse_in` / `ImpulseOut`).
    Impulse,
}

/// Value type descriptor carried on a catalog port specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodePortType {
    /// Concrete [`FormulaValueType`] port.
    Formula(FormulaValueType),
    /// Concrete [`ShaderValueType`] port.
    Shader(ShaderValueType),
    /// Polymorphic / type-preserving Dataflow port (e.g. `Add`, `Min`, `Select`, `Abs`).
    AnyData,
    /// Discrete Impulse flow port.
    Impulse,
}

/// Static input or output port specification for a catalog node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodePortSpec {
    /// Short port label shown on cards, browsers, and completion signatures.
    pub name: &'static str,
    /// Execution lane of this port.
    pub lane: NodePortLane,
    /// Static value type or polymorphic constraint.
    pub value_type: NodePortType,
}

/// Domain-specific payload required to spawn or identify a catalog node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodePayloadSpec {
    /// `FormulaNode` operation discriminant and default `value_type`.
    Formula {
        op: FormulaOp,
        default_value_type: FormulaValueType,
    },
    /// `ShaderNode` operation discriminant and default `value_type` (s-1063).
    Shader {
        op: ShaderOp,
        default_value_type: ShaderValueType,
    },
}

/// One static node definition in the shared Formula / Shader `NodeCatalog`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeCatalogEntry {
    /// Globally unique stable key across all domains (e.g. `"formula.math.sin"`).
    pub key: &'static str,
    /// Graph domain (`Formula` or `Shader`).
    pub domain: NodeDomain,
    /// Human-readable display name shown in `NodeBrowser` and 3D cards.
    pub display_name: &'static str,
    /// Hierarchical category path (e.g. `&["Math", "Trig"]`, `&["Input", "Time"]`).
    pub category_path: &'static [&'static str],
    /// Ordered input port specifications (Dataflow inputs followed by Impulse input if any).
    pub inputs: &'static [NodePortSpec],
    /// Ordered output port specifications.
    pub outputs: &'static [NodePortSpec],
    /// Additional search aliases (matched ASCII case-insensitively).
    pub aliases: &'static [&'static str],
    /// Canonical Formula/Shader DSL symbol or built-in function name, if applicable.
    pub dsl_symbol: Option<&'static str>,
    /// Concise one-line description for tooltips and completion hints.
    pub summary: &'static str,
    /// Domain-specific spawn payload.
    pub payload: NodePayloadSpec,
}

impl NodeCatalogEntry {
    /// Count of Dataflow input ports declared on this entry.
    #[inline]
    #[must_use]
    pub const fn data_input_count(&self) -> usize {
        let mut count = 0;
        let mut i = 0;
        while i < self.inputs.len() {
            if matches!(self.inputs[i].lane, NodePortLane::Dataflow) {
                count += 1;
            }
            i += 1;
        }
        count
    }

    /// True if this entry exposes at least one Dataflow output port.
    #[inline]
    #[must_use]
    pub const fn has_data_output(&self) -> bool {
        let mut i = 0;
        while i < self.outputs.len() {
            if matches!(self.outputs[i].lane, NodePortLane::Dataflow) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// True if this entry exposes an Impulse input port.
    #[inline]
    #[must_use]
    pub const fn has_impulse_input(&self) -> bool {
        let mut i = 0;
        while i < self.inputs.len() {
            if matches!(self.inputs[i].lane, NodePortLane::Impulse) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// True if this entry exposes an Impulse output port.
    #[inline]
    #[must_use]
    pub const fn has_impulse_output(&self) -> bool {
        let mut i = 0;
        while i < self.outputs.len() {
            if matches!(self.outputs[i].lane, NodePortLane::Impulse) {
                return true;
            }
            i += 1;
        }
        false
    }
}
