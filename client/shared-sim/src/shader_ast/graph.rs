//! Deterministic `ShaderGraph` extraction, Kahn topological sort, cycle quarantine,
//! static type checking, and resource budget validation (s-1047).
//!
//! Guarantees:
//! - Extracts `ShaderRoot` graphs (`1 node = 1 direct child Slot` carrying `ShaderNode`,
//!   identifying each node via existing `NODE_NAME`).
//! - Deterministic Kahn topological ordering over data edges (`in_a..=in_d`) with explicit
//!   cycle quarantine (`cycle_nodes`) and zero dynamic loops.
//! - Enforces fail-closed resource budgets (`MAX_SHADER_NODES`, `MAX_SHADER_PARAMS`,
//!   `MAX_SHADER_TEX_SLOTS`, `MAX_SHADER_SAMPLES`) and static port type checking.
//! - Produces a deterministic [`ShaderParamSchema`] independent of Slot insertion order.
//!
//! Non-guarantees:
//! - Shader text DSL parsing/formatting (see s-1048) or WGSL codegen / async PSO (see s-1049).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use alchemy_protocol::edit_field_id;

use crate::scene_store::{
    ComponentId, ComponentKind, ComponentRecord, EntityId, PropValue, SceneStore, ShaderMode,
    SHADER_ROOT_DEFAULT_MODE, SHADER_ROOT_SCHEMA_VERSION_V1,
};

use super::budget::{ShaderValidationError, MAX_SHADER_NODES, MAX_SHADER_SAMPLES};
use super::schema::{build_param_schema, ShaderParamSchema};
use super::typecheck::validate_node_types;
use super::types::{ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};

/// Extracted `ShaderRoot` metadata for one shader graph boundary in [`ShaderGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderGraphRoot {
    pub root_component_id: ComponentId,
    pub root_entity_id: EntityId,
    pub mode: ShaderMode,
    pub unpacked: bool,
    pub enabled: bool,
    pub schema_version: u32,
}

/// One typed multi-port node in [`ShaderGraph`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderGraphNode {
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub root_entity_id: EntityId,
    pub enabled: bool,
    /// Identifier / display name read from the child Slot's `NODE_NAME` (empty if unset).
    pub name: String,
    pub op: ShaderOp,
    pub value_type: ShaderValueType,
    /// Connected upstream `ShaderNode` `ComponentId`s for ports `[in_a, in_b, in_c, in_d]` (`0` = unset).
    pub inputs: [ComponentId; 4],
    /// Constant value or exposed parameter default value (`4×f32`, finite).
    pub const_f32x4: [f32; 4],
    /// Parameter UI range `[min, max, step, flags]` (`4×f32`, finite, `min <= max`).
    pub param_range: [f32; 4],
    /// Auxiliary integer parameter (e.g. channel index for `ExtractChannel`).
    pub param_u32: u32,
    /// Optional default `Texture2D` component reference for `ParamTexture` (`0` = unset).
    pub texture_ref: ComponentId,
}

/// Deterministic validated typed Shader DAG extracted from one `ShaderRoot` (s-1047).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderGraph {
    /// Owning `ShaderRoot` metadata.
    pub root: ShaderGraphRoot,
    /// Extracted `ShaderNode` entries sorted by `component_id` ascending.
    pub nodes: Vec<ShaderGraphNode>,
    /// Deterministic Kahn topological indices into [`Self::nodes`] over active nodes,
    /// excluding cyclic and disabled nodes.
    pub topo_order: Vec<usize>,
    /// `ShaderNode` `ComponentId`s quarantined due to a dependency cycle.
    pub cycle_nodes: Vec<ComponentId>,
    /// `ShaderNode` `ComponentId`s quarantined fail-closed due to malformed properties.
    pub quarantined_nodes: Vec<ComponentId>,
    /// Index into [`Self::nodes`] of the unique enabled `SurfaceOut` node, if present.
    pub surface_output_idx: Option<usize>,
    /// Normalized, name-sorted parameter metadata table for Material / Inspector / WGSL stages.
    pub param_schema: ShaderParamSchema,
    /// Total texture sample instruction count (`SampleTex2D` + `MatCap`).
    pub sample_count: usize,
    /// All fail-closed validation diagnostics collected during extraction and verification.
    pub errors: Vec<ShaderValidationError>,
}

impl ShaderGraph {
    /// True iff extraction, topological sorting, type checking, schema building, and all
    /// resource budgets succeeded with zero violations.
    #[inline]
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty() && self.cycle_nodes.is_empty() && self.quarantined_nodes.is_empty()
    }

    /// Look up a node by `component_id` via binary search.
    #[inline]
    pub fn find_node(&self, component_id: ComponentId) -> Option<&ShaderGraphNode> {
        self.nodes
            .binary_search_by_key(&component_id, |n| n.component_id)
            .ok()
            .map(|idx| &self.nodes[idx])
    }

    /// Extract and validate one [`ShaderGraph`] rooted at `root_component_id` in `store`.
    ///
    /// Returns `None` if `root_component_id` is missing, detached, not a `ShaderRoot`,
    /// or its owner entity is not live.
    pub fn from_scene_store(store: &SceneStore, root_component_id: ComponentId) -> Option<Self> {
        if root_component_id == 0 {
            return None;
        }
        let root_comp = store.component(root_component_id)?;
        if !root_comp.attached
            || root_comp.kind != ComponentKind::ShaderRoot
            || !store.is_live(root_comp.owner)
        {
            return None;
        }

        let mut pre_errors = Vec::new();
        let root = extract_root_meta(root_comp, &mut pre_errors);

        let mut nodes = Vec::new();
        let mut quarantined_nodes = Vec::new();

        // 1 node = 1 direct child Slot under the ShaderRoot owner entity.
        for &child_eid in store.children_of(Some(root.root_entity_id)) {
            if !store.is_live(child_eid) {
                continue;
            }
            let slot_name = match store.property(child_eid, edit_field_id::NODE_NAME) {
                Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("").to_owned(),
                _ => String::new(),
            };
            for comp in store.entity_components(child_eid) {
                if comp.kind != ComponentKind::ShaderNode {
                    continue;
                }
                match extract_shader_node(comp, root.root_entity_id, &slot_name) {
                    Some(node) => nodes.push(node),
                    None => {
                        quarantined_nodes.push(comp.id);
                        pre_errors.push(ShaderValidationError::MalformedNode {
                            component_id: comp.id,
                        });
                    }
                }
            }
        }

        Some(Self::from_parts(root, nodes, quarantined_nodes, pre_errors))
    }

    /// Build Kahn topological order, cycle quarantine, static type check, budget check,
    /// and [`ShaderParamSchema`] from raw graph parts.
    pub fn from_parts(
        root: ShaderGraphRoot,
        mut nodes: Vec<ShaderGraphNode>,
        mut quarantined_nodes: Vec<ComponentId>,
        mut errors: Vec<ShaderValidationError>,
    ) -> Self {
        nodes.sort_unstable_by_key(|n| n.component_id);
        nodes.dedup_by_key(|n| n.component_id);
        quarantined_nodes.sort_unstable();
        quarantined_nodes.dedup();

        let total_node_count = nodes.len().saturating_add(quarantined_nodes.len());
        if total_node_count > MAX_SHADER_NODES {
            errors.push(ShaderValidationError::NodeBudgetExceeded {
                count: total_node_count,
                max: MAX_SHADER_NODES,
            });
            nodes.truncate(MAX_SHADER_NODES);
        }

        let n = nodes.len();
        let mut id_to_idx: BTreeMap<ComponentId, usize> = BTreeMap::new();
        let mut active_count = 0usize;
        for (idx, node) in nodes.iter().enumerate() {
            if node.enabled {
                id_to_idx.insert(node.component_id, idx);
                active_count += 1;
            }
        }

        let mut indegree = vec![0usize; n];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];

        for (idx, node) in nodes.iter().enumerate() {
            if !node.enabled {
                continue;
            }
            let arity = node.op.input_arity();
            for (port, &src_cid) in node.inputs.iter().take(arity).enumerate() {
                if src_cid == 0 {
                    continue;
                }
                if let Some(&src_idx) = id_to_idx.get(&src_cid) {
                    if nodes[src_idx].root_entity_id == node.root_entity_id {
                        if !outgoing[src_idx].contains(&idx) {
                            outgoing[src_idx].push(idx);
                            indegree[idx] += 1;
                        }
                    } else {
                        errors.push(ShaderValidationError::DanglingInput {
                            node_id: node.component_id,
                            port: port as u8,
                            target_id: src_cid,
                        });
                    }
                } else {
                    errors.push(ShaderValidationError::DanglingInput {
                        node_id: node.component_id,
                        port: port as u8,
                        target_id: src_cid,
                    });
                }
            }
        }

        // BTreeSet guarantees deterministic lowest-index (lowest component_id) tie-breaking.
        let mut ready: BTreeSet<usize> = BTreeSet::new();
        for (idx, node) in nodes.iter().enumerate() {
            if node.enabled && indegree[idx] == 0 {
                ready.insert(idx);
            }
        }

        let mut topo_order = Vec::with_capacity(active_count);
        while let Some(u) = ready.pop_first() {
            topo_order.push(u);
            for &v in &outgoing[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    ready.insert(v);
                }
            }
        }

        let mut cycle_nodes = Vec::new();
        if topo_order.len() < active_count {
            for (idx, node) in nodes.iter().enumerate() {
                if node.enabled && indegree[idx] > 0 {
                    cycle_nodes.push(node.component_id);
                    errors.push(ShaderValidationError::CycleDetected {
                        component_id: node.component_id,
                    });
                }
            }
        }

        // Static port type validation, SurfaceOut uniqueness, and sample budget counting.
        let mut surface_output_idx: Option<usize> = None;
        let mut sample_count = 0usize;

        for (idx, node) in nodes.iter().enumerate() {
            if !node.enabled {
                continue;
            }
            sample_count = sample_count.saturating_add(node.op.texture_sample_cost());
            if node.op == ShaderOp::SurfaceOut {
                if surface_output_idx.is_some() {
                    errors.push(ShaderValidationError::MultipleSurfaceOutputs {
                        node_id: node.component_id,
                    });
                } else {
                    surface_output_idx = Some(idx);
                }
            }

            let arity = node.op.input_arity();
            let mut input_types = [None; 4];
            for (port, &src_cid) in node.inputs.iter().take(arity).enumerate() {
                if src_cid == 0 {
                    continue;
                }
                if let Some(&src_idx) = id_to_idx.get(&src_cid) {
                    if nodes[src_idx].root_entity_id == node.root_entity_id {
                        input_types[port] = Some(nodes[src_idx].value_type);
                    }
                }
            }
            validate_node_types(
                node.component_id,
                node.op,
                node.value_type,
                node.param_u32,
                input_types,
                &mut errors,
            );
        }

        if sample_count > MAX_SHADER_SAMPLES {
            errors.push(ShaderValidationError::SampleBudgetExceeded {
                count: sample_count,
                max: MAX_SHADER_SAMPLES,
            });
        }

        let param_schema = build_param_schema(&nodes, &mut errors);

        Self {
            root,
            nodes,
            topo_order,
            cycle_nodes,
            quarantined_nodes,
            surface_output_idx,
            param_schema,
            sample_count,
            errors,
        }
    }
}

/// Extract all live `ShaderRoot` graphs in deterministic `root_component_id` ascending order.
///
/// Duplicate `ShaderRoot` components on the same entity are retained with a fail-closed
/// [`ShaderValidationError::DuplicateRootOnEntity`] diagnostic.
pub fn extract_all_shader_graphs(store: &SceneStore) -> Vec<ShaderGraph> {
    let mut seen_entities: BTreeSet<EntityId> = BTreeSet::new();
    let mut graphs = Vec::new();
    for comp in store
        .components_of_kind(ComponentKind::ShaderRoot)
        .filter(|c| store.is_live(c.owner))
    {
        if let Some(mut graph) = ShaderGraph::from_scene_store(store, comp.id) {
            if !seen_entities.insert(comp.owner) {
                graph
                    .errors
                    .push(ShaderValidationError::DuplicateRootOnEntity {
                        root_component_id: comp.id,
                        entity_id: comp.owner,
                    });
            }
            graphs.push(graph);
        }
    }
    graphs
}

fn extract_root_meta(
    comp: &ComponentRecord,
    errors: &mut Vec<ShaderValidationError>,
) -> ShaderGraphRoot {
    let schema_version = match comp.property(edit_field_id::SHADER_ROOT_SCHEMA_VERSION) {
        None => SHADER_ROOT_SCHEMA_VERSION_V1,
        Some(PropValue::U32(v)) => {
            if *v != SHADER_ROOT_SCHEMA_VERSION_V1 {
                errors.push(ShaderValidationError::InvalidRootSchemaVersion {
                    root_component_id: comp.id,
                    found: *v,
                });
            }
            *v
        }
        Some(_) => {
            errors.push(ShaderValidationError::MalformedRootProperty {
                root_component_id: comp.id,
                field_id: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            });
            0
        }
    };
    let mode = match comp.property(edit_field_id::SHADER_ROOT_MODE) {
        None => ShaderMode::from_u32(SHADER_ROOT_DEFAULT_MODE).unwrap_or_default(),
        Some(PropValue::U32(raw)) => match ShaderMode::from_u32(*raw) {
            Some(m) => m,
            None => {
                errors.push(ShaderValidationError::MalformedRootProperty {
                    root_component_id: comp.id,
                    field_id: edit_field_id::SHADER_ROOT_MODE,
                });
                ShaderMode::default()
            }
        },
        Some(_) => {
            errors.push(ShaderValidationError::MalformedRootProperty {
                root_component_id: comp.id,
                field_id: edit_field_id::SHADER_ROOT_MODE,
            });
            ShaderMode::default()
        }
    };
    let unpacked = match comp.property(edit_field_id::SHADER_ROOT_UNPACKED) {
        Some(PropValue::Bool(b)) => *b,
        None => false,
        Some(_) => {
            errors.push(ShaderValidationError::MalformedRootProperty {
                root_component_id: comp.id,
                field_id: edit_field_id::SHADER_ROOT_UNPACKED,
            });
            false
        }
    };
    ShaderGraphRoot {
        root_component_id: comp.id,
        root_entity_id: comp.owner,
        mode,
        unpacked,
        enabled: comp.enabled,
        schema_version,
    }
}

fn extract_shader_node(
    comp: &ComponentRecord,
    root_entity_id: EntityId,
    slot_name: &str,
) -> Option<ShaderGraphNode> {
    let op = match comp.property(edit_field_id::SHADER_NODE_OP) {
        None => ShaderOp::default(),
        Some(PropValue::U32(raw)) => ShaderOp::from_u32(*raw)?,
        Some(_) => return None,
    };
    let value_type = match comp.property(edit_field_id::SHADER_NODE_VALUE_TYPE) {
        None => ShaderValueType::default(),
        Some(PropValue::U32(raw)) => ShaderValueType::from_u32(*raw)?,
        Some(_) => return None,
    };
    let in_a = read_comp_ref(comp, edit_field_id::SHADER_NODE_IN_A)?;
    let in_b = read_comp_ref(comp, edit_field_id::SHADER_NODE_IN_B)?;
    let in_c = read_comp_ref(comp, edit_field_id::SHADER_NODE_IN_C)?;
    let in_d = read_comp_ref(comp, edit_field_id::SHADER_NODE_IN_D)?;
    let const_f32x4 = match comp.property(edit_field_id::SHADER_NODE_CONST_F32X4) {
        None => [0.0; 4],
        Some(PropValue::F32x4(v)) if valid_bounded_f32x4(v) => *v,
        Some(_) => return None,
    };
    let param_range = match comp.property(edit_field_id::SHADER_NODE_PARAM_RANGE) {
        None => [0.0, 1.0, 0.0, 0.0],
        Some(PropValue::F32x4(v)) if valid_bounded_f32x4(v) && v[0] <= v[1] && v[2] >= 0.0 => *v,
        Some(_) => return None,
    };
    let param_u32 = match comp.property(edit_field_id::SHADER_NODE_PARAM_U32) {
        None => 0,
        Some(PropValue::U32(v)) => *v,
        Some(_) => return None,
    };
    let texture_ref = read_comp_ref(comp, edit_field_id::SHADER_NODE_TEXTURE_REF)?;

    Some(ShaderGraphNode {
        component_id: comp.id,
        owner_entity_id: comp.owner,
        root_entity_id,
        enabled: comp.enabled,
        name: slot_name.to_owned(),
        op,
        value_type,
        inputs: [in_a, in_b, in_c, in_d],
        const_f32x4,
        param_range,
        param_u32,
        texture_ref,
    })
}

fn valid_bounded_f32x4(v: &[f32; 4]) -> bool {
    v.iter()
        .all(|x| x.is_finite() && (SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(x))
}

fn read_comp_ref(comp: &ComponentRecord, field_id: u32) -> Option<ComponentId> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::ComponentRef(id)) => Some(*id),
        Some(_) => None,
    }
}
