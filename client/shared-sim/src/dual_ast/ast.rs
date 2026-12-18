//! Dual-AST representation for deterministic sandboxed reactive Logic (S15).
//!
//! Guarantees:
//! - Deterministic graph extraction from [`SceneStore`] (`ComponentKind::Logic`) ordered by
//!   `component_id` ascending and bounded by [`MAX_LOGIC_NODES_PER_TICK`].
//! - Kahn topological ordering with explicit cycle detection (`cycle_nodes`) so evaluation
//!   cannot loop infinitely even on hostile cyclic references.
//! - Bidirectional canonical text DSL representation (`to_dsl_text` / `parse_dsl_text`)
//!   with strict finite-number and size bounds (no dynamic code execution / `eval`).
//!
//! Non-guarantees:
//! - Turing-complete scripting, arbitrary heap allocation, or external I/O.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;

use alchemy_protocol::edit_field_id;

use crate::scene_store::{
    ComponentId, ComponentKind, EntityId, PropValue, SceneStore, LOGIC_SCALAR_MAX,
    LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX,
};

/// Hard ceiling on Logic nodes evaluated in one room tick (DoS budget).
pub const MAX_LOGIC_NODES_PER_TICK: usize = 1024;
/// Hard ceiling on canonical DSL bytes accepted by [`parse_dsl_text`].
pub const MAX_DSL_TEXT_BYTES: usize = 256 * 1024;

/// Reactive Logic node category (`edit_field_id::LOGIC_KIND`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogicNodeKind {
    #[default]
    Switch = 0,
    Timer = 1,
    Variable = 2,
    Branch = 3,
    Driver = 4,
    /// Linear interpolation: clamps upstream `t ∈ [0, 1]` and outputs `value_a + (value_b - value_a) * t` (S28).
    MathLerp = 5,
    /// Addition: outputs `upstream + value_a` (or `value_a + value_b` when no upstream · S28).
    MathAdd = 6,
    /// Multiplication: outputs `upstream * value_a` (or `value_a * value_b` when no upstream · S28).
    MathMul = 7,
}

impl LogicNodeKind {
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Switch),
            1 => Some(Self::Timer),
            2 => Some(Self::Variable),
            3 => Some(Self::Branch),
            4 => Some(Self::Driver),
            5 => Some(Self::MathLerp),
            6 => Some(Self::MathAdd),
            7 => Some(Self::MathMul),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Switch => "Switch",
            Self::Timer => "Timer",
            Self::Variable => "Variable",
            Self::Branch => "Branch",
            Self::Driver => "Driver",
            Self::MathLerp => "MathLerp",
            Self::MathAdd => "MathAdd",
            Self::MathMul => "MathMul",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "Switch" => Some(Self::Switch),
            "Timer" => Some(Self::Timer),
            "Variable" => Some(Self::Variable),
            "Branch" => Some(Self::Branch),
            "Driver" => Some(Self::Driver),
            "MathLerp" => Some(Self::MathLerp),
            "MathAdd" => Some(Self::MathAdd),
            "MathMul" => Some(Self::MathMul),
            _ => None,
        }
    }
}

/// Output action performed when a Logic node drives a target (`edit_field_id::LOGIC_TARGET_OP`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogicTargetOp {
    #[default]
    ToggleLight = 0,
    SetLightIntensity = 1,
    SetEmissive = 2,
    MoveDoorY = 3,
    RotateDoorYaw = 4,
    SetNodeActive = 5,
    ToggleVariable = 6,
    /// Generic registry-validated F32 component field write (`target_component`, field id = `value_b as u32` · S28).
    SetComponentFieldF32 = 7,
}

impl LogicTargetOp {
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::ToggleLight),
            1 => Some(Self::SetLightIntensity),
            2 => Some(Self::SetEmissive),
            3 => Some(Self::MoveDoorY),
            4 => Some(Self::RotateDoorYaw),
            5 => Some(Self::SetNodeActive),
            6 => Some(Self::ToggleVariable),
            7 => Some(Self::SetComponentFieldF32),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToggleLight => "ToggleLight",
            Self::SetLightIntensity => "SetLightIntensity",
            Self::SetEmissive => "SetEmissive",
            Self::MoveDoorY => "MoveDoorY",
            Self::RotateDoorYaw => "RotateDoorYaw",
            Self::SetNodeActive => "SetNodeActive",
            Self::ToggleVariable => "ToggleVariable",
            Self::SetComponentFieldF32 => "SetComponentFieldF32",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "ToggleLight" => Some(Self::ToggleLight),
            "SetLightIntensity" => Some(Self::SetLightIntensity),
            "SetEmissive" => Some(Self::SetEmissive),
            "MoveDoorY" => Some(Self::MoveDoorY),
            "RotateDoorYaw" => Some(Self::RotateDoorYaw),
            "SetNodeActive" => Some(Self::SetNodeActive),
            "ToggleVariable" => Some(Self::ToggleVariable),
            "SetComponentFieldF32" => Some(Self::SetComponentFieldF32),
            _ => None,
        }
    }
}

/// Branch comparison predicate (`edit_field_id::LOGIC_COMPARE_OP`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogicCompareOp {
    #[default]
    Truthy = 0,
    Equal = 1,
    Greater = 2,
    Less = 3,
    Not = 4,
}

impl LogicCompareOp {
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Truthy),
            1 => Some(Self::Equal),
            2 => Some(Self::Greater),
            3 => Some(Self::Less),
            4 => Some(Self::Not),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Truthy => "Truthy",
            Self::Equal => "Equal",
            Self::Greater => "Greater",
            Self::Less => "Less",
            Self::Not => "Not",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "Truthy" => Some(Self::Truthy),
            "Equal" => Some(Self::Equal),
            "Greater" => Some(Self::Greater),
            "Less" => Some(Self::Less),
            "Not" => Some(Self::Not),
            _ => None,
        }
    }

    #[inline]
    pub fn eval(self, lhs: f32, rhs: f32) -> bool {
        if !lhs.is_finite() || !rhs.is_finite() {
            return false;
        }
        match self {
            Self::Truthy => lhs > 0.5,
            Self::Equal => (lhs - rhs).abs() < 1e-3,
            Self::Greater => lhs > rhs,
            Self::Less => lhs < rhs,
            Self::Not => lhs <= 0.5,
        }
    }
}

/// One node in the Dual-AST [`LogicGraph`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicGraphNode {
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub enabled: bool,
    pub kind: LogicNodeKind,
    pub source_entity: EntityId,
    pub source_component: ComponentId,
    pub target_entity: EntityId,
    pub target_component: ComponentId,
    pub target_op: LogicTargetOp,
    pub compare_op: LogicCompareOp,
    pub value_a: f32,
    pub value_b: f32,
    pub pulse: u32,
    /// Optional monotonic pulse counter observed from a live attached `UiButton`
    /// referenced by `source_component`. Kept separate from `pulse` so disabling,
    /// detaching, or re-attaching the button never causes spurious Switch toggles.
    pub source_button_pulse: Option<u32>,
}

/// Error returned when parsing canonical Dual-AST text DSL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DslParseError {
    InputTooLarge,
    TooManyNodes,
    MalformedLine(usize),
    InvalidField(usize, &'static str),
    DuplicateComponentId(usize, ComponentId),
}

/// Deterministic directed acyclic evaluation graph (with explicit cycle quarantine).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogicGraph {
    /// Nodes sorted by `component_id` ascending.
    pub nodes: Vec<LogicGraphNode>,
    /// Topological evaluation indices into [`Self::nodes`] (excludes cyclic nodes).
    pub topo_order: Vec<usize>,
    /// Component IDs quarantined due to a dependency cycle (never looped infinitely).
    pub cycle_nodes: Vec<ComponentId>,
    /// True when the scene contained more than [`MAX_LOGIC_NODES_PER_TICK`] Logic nodes.
    pub truncated: bool,
}

impl LogicGraph {
    /// Extract a deterministic bounded [`LogicGraph`] from all live `ComponentKind::Logic` records.
    pub fn from_scene_store(store: &SceneStore) -> Self {
        let mut nodes: Vec<LogicGraphNode> = Vec::new();
        for comp in store.live_components() {
            if comp.kind != ComponentKind::Logic {
                continue;
            }
            let kind = match comp.property(edit_field_id::LOGIC_KIND) {
                Some(PropValue::U32(k)) => LogicNodeKind::from_u32(*k).unwrap_or_default(),
                _ => LogicNodeKind::Switch,
            };
            let source_entity = match comp.property(edit_field_id::LOGIC_SOURCE_ENTITY) {
                Some(PropValue::EntityRef(id)) => *id,
                _ => 0,
            };
            let source_component = match comp.property(edit_field_id::LOGIC_SOURCE_COMPONENT) {
                Some(PropValue::ComponentRef(id)) => *id,
                _ => 0,
            };
            let target_entity = match comp.property(edit_field_id::LOGIC_TARGET_ENTITY) {
                Some(PropValue::EntityRef(id)) => *id,
                _ => 0,
            };
            let target_component = match comp.property(edit_field_id::LOGIC_TARGET_COMPONENT) {
                Some(PropValue::ComponentRef(id)) => *id,
                _ => 0,
            };
            let target_op = match comp.property(edit_field_id::LOGIC_TARGET_OP) {
                Some(PropValue::U32(k)) => LogicTargetOp::from_u32(*k).unwrap_or_default(),
                _ => LogicTargetOp::ToggleLight,
            };
            let compare_op = match comp.property(edit_field_id::LOGIC_COMPARE_OP) {
                Some(PropValue::U32(k)) => LogicCompareOp::from_u32(*k).unwrap_or_default(),
                _ => LogicCompareOp::Truthy,
            };
            let value_a = match comp.property(edit_field_id::LOGIC_VALUE_A) {
                Some(PropValue::F32(v)) if v.is_finite() => {
                    v.clamp(LOGIC_SCALAR_MIN, LOGIC_SCALAR_MAX)
                }
                _ => 0.0,
            };
            let value_b = match comp.property(edit_field_id::LOGIC_VALUE_B) {
                Some(PropValue::F32(v)) if v.is_finite() => {
                    v.clamp(LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX)
                }
                _ => 1.0,
            };
            let pulse = match comp.property(edit_field_id::LOGIC_PULSE) {
                Some(PropValue::U32(p)) => *p,
                _ => 0,
            };
            // Allow a live attached `UiButton` referenced via `LOGIC_SOURCE_COMPONENT`
            // to trigger this Logic node without conflating detach/disable with a click.
            let source_button_pulse = if source_component != 0 {
                store
                    .component(source_component)
                    .filter(|src_comp| {
                        src_comp.attached
                            && src_comp.enabled
                            && store.is_live(src_comp.owner)
                            && src_comp.kind == ComponentKind::UiButton
                    })
                    .map(
                        |src_comp| match src_comp.property(edit_field_id::UI_BUTTON_PULSE) {
                            Some(PropValue::U32(p)) => *p,
                            _ => 0,
                        },
                    )
            } else {
                None
            };
            nodes.push(LogicGraphNode {
                component_id: comp.id,
                owner_entity_id: comp.owner,
                enabled: comp.enabled,
                kind,
                source_entity,
                source_component,
                target_entity,
                target_component,
                target_op,
                compare_op,
                value_a,
                value_b,
                pulse,
                source_button_pulse,
            });
        }
        // Sort deterministically by component_id before truncating to budget.
        nodes.sort_unstable_by_key(|n| n.component_id);
        let truncated = nodes.len() > MAX_LOGIC_NODES_PER_TICK;
        if truncated {
            nodes.truncate(MAX_LOGIC_NODES_PER_TICK);
        }
        Self::from_nodes(nodes, truncated)
    }

    /// Build topological order and cycle quarantine from a sorted/unsorted slice of nodes.
    pub fn from_nodes(mut nodes: Vec<LogicGraphNode>, truncated: bool) -> Self {
        nodes.sort_unstable_by_key(|n| n.component_id);
        nodes.dedup_by_key(|n| n.component_id);
        let n = nodes.len();
        let mut id_to_idx: BTreeMap<ComponentId, usize> = BTreeMap::new();
        for (idx, node) in nodes.iter().enumerate() {
            id_to_idx.insert(node.component_id, idx);
        }

        let mut indegree = vec![0usize; n];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (idx, node) in nodes.iter().enumerate() {
            // Read dependency: source_component -> idx
            if node.source_component != 0 {
                if let Some(&src_idx) = id_to_idx.get(&node.source_component) {
                    if !outgoing[src_idx].contains(&idx) {
                        outgoing[src_idx].push(idx);
                        indegree[idx] += 1;
                    }
                }
            }
            // Write dependency: ToggleVariable writer -> target Variable node
            if node.target_op == LogicTargetOp::ToggleVariable && node.target_component != 0 {
                if let Some(&dst_idx) = id_to_idx.get(&node.target_component) {
                    if !outgoing[idx].contains(&dst_idx) {
                        outgoing[idx].push(dst_idx);
                        indegree[dst_idx] += 1;
                    }
                }
            }
        }

        let mut queue: VecDeque<usize> = VecDeque::new();
        for (idx, &deg) in indegree.iter().enumerate() {
            if deg == 0 {
                queue.push_back(idx);
            }
        }

        let mut topo_order = Vec::with_capacity(n);
        while let Some(u) = queue.pop_front() {
            topo_order.push(u);
            for &v in &outgoing[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    queue.push_back(v);
                }
            }
        }

        let mut cycle_nodes = Vec::new();
        if topo_order.len() < n {
            for (idx, &deg) in indegree.iter().enumerate() {
                if deg > 0 {
                    cycle_nodes.push(nodes[idx].component_id);
                }
            }
        }

        Self {
            nodes,
            topo_order,
            cycle_nodes,
            truncated,
        }
    }

    /// Serialize this graph into canonical deterministic Dual-AST text DSL.
    pub fn to_dsl_text(&self) -> String {
        let mut out = String::with_capacity(self.nodes.len() * 96);
        for n in &self.nodes {
            let _ = writeln!(
                out,
                "(node {} owner={} enabled={} kind={} src_e={} src_c={} dst_e={} dst_c={} op={} cmp={} a={:.4} b={:.4} pulse={})",
                n.component_id,
                n.owner_entity_id,
                u8::from(n.enabled),
                n.kind.as_str(),
                n.source_entity,
                n.source_component,
                n.target_entity,
                n.target_component,
                n.target_op.as_str(),
                n.compare_op.as_str(),
                n.value_a,
                n.value_b,
                n.pulse,
            );
        }
        out
    }

    /// Look up the topological-sorted index of a node by `component_id`.
    #[inline]
    pub fn find_node(&self, component_id: ComponentId) -> Option<&LogicGraphNode> {
        self.nodes
            .binary_search_by_key(&component_id, |n| n.component_id)
            .ok()
            .map(|idx| &self.nodes[idx])
    }
}

/// Parse canonical Dual-AST text DSL produced by [`LogicGraph::to_dsl_text`] back into nodes.
pub fn parse_dsl_text(text: &str) -> Result<Vec<LogicGraphNode>, DslParseError> {
    if text.len() > MAX_DSL_TEXT_BYTES {
        return Err(DslParseError::InputTooLarge);
    }
    let mut nodes = Vec::new();
    let mut seen_ids = std::collections::BTreeSet::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if nodes.len() >= MAX_LOGIC_NODES_PER_TICK {
            return Err(DslParseError::TooManyNodes);
        }
        let inner = trimmed
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .ok_or(DslParseError::MalformedLine(line_no))?;
        let mut parts = inner.split_whitespace();
        if parts.next() != Some("node") {
            return Err(DslParseError::MalformedLine(line_no));
        }
        let component_id: ComponentId = parts
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|&id| id != 0)
            .ok_or(DslParseError::InvalidField(line_no, "component_id"))?;
        if !seen_ids.insert(component_id) {
            return Err(DslParseError::DuplicateComponentId(line_no, component_id));
        }

        let mut node = LogicGraphNode {
            component_id,
            owner_entity_id: 0,
            enabled: true,
            kind: LogicNodeKind::Switch,
            source_entity: 0,
            source_component: 0,
            target_entity: 0,
            target_component: 0,
            target_op: LogicTargetOp::ToggleLight,
            compare_op: LogicCompareOp::Truthy,
            value_a: 0.0,
            value_b: 1.0,
            pulse: 0,
            source_button_pulse: None,
        };
        for tok in parts {
            let (k, v) = tok
                .split_once('=')
                .ok_or(DslParseError::MalformedLine(line_no))?;
            match k {
                "owner" => {
                    node.owner_entity_id = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "owner"))?;
                }
                "enabled" => {
                    node.enabled = match v {
                        "1" | "true" => true,
                        "0" | "false" => false,
                        _ => return Err(DslParseError::InvalidField(line_no, "enabled")),
                    };
                }
                "kind" => {
                    node.kind = LogicNodeKind::parse_str(v)
                        .ok_or(DslParseError::InvalidField(line_no, "kind"))?;
                }
                "src_e" => {
                    node.source_entity = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "src_e"))?;
                }
                "src_c" => {
                    node.source_component = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "src_c"))?;
                }
                "dst_e" => {
                    node.target_entity = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "dst_e"))?;
                }
                "dst_c" => {
                    node.target_component = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "dst_c"))?;
                }
                "op" => {
                    node.target_op = LogicTargetOp::parse_str(v)
                        .ok_or(DslParseError::InvalidField(line_no, "op"))?;
                }
                "cmp" => {
                    node.compare_op = LogicCompareOp::parse_str(v)
                        .ok_or(DslParseError::InvalidField(line_no, "cmp"))?;
                }
                "a" => {
                    let f: f32 = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "a"))?;
                    if !f.is_finite() || !(LOGIC_SCALAR_MIN..=LOGIC_SCALAR_MAX).contains(&f) {
                        return Err(DslParseError::InvalidField(line_no, "a"));
                    }
                    node.value_a = f;
                }
                "b" => {
                    let f: f32 = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "b"))?;
                    if !f.is_finite() || !(LOGIC_SCALAR_MIN..=LOGIC_VALUE_B_MAX).contains(&f) {
                        return Err(DslParseError::InvalidField(line_no, "b"));
                    }
                    node.value_b = f;
                }
                "pulse" => {
                    node.pulse = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "pulse"))?;
                }
                _ => return Err(DslParseError::InvalidField(line_no, "unknown_key")),
            }
        }
        nodes.push(node);
    }
    Ok(nodes)
}
