//! Bounded glTF node hierarchy extraction, cycle detection, and depth validation (s-1149).

use std::collections::BTreeMap;

use crate::liltoon_import::json_parse::JsonValue;

use super::contract::{
    AvatarImportBudget, AvatarImportDiagnostics, AvatarImportError, AvatarImportWarningKind,
};

/// Parsed lightweight node record from glTF JSON.
#[derive(Clone, Debug)]
pub(crate) struct ParsedGltfNode {
    pub(crate) name: Option<String>,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
    pub(crate) translation: [f32; 3],
}

pub(crate) fn parse_and_validate_nodes(
    root: &BTreeMap<String, JsonValue>,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Result<(Vec<ParsedGltfNode>, usize), AvatarImportError> {
    let Some(nodes_val) = root.get("nodes") else {
        return Ok((Vec::new(), 0));
    };
    let Some(nodes_arr) = nodes_val.as_array() else {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::MalformedExtensionField,
            "nodes",
            "glTF `nodes` field is not an array",
        );
        return Ok((Vec::new(), 0));
    };

    if nodes_arr.len() > budget.max_nodes {
        return Err(AvatarImportError::TooManyNodes {
            count: nodes_arr.len(),
            max_nodes: budget.max_nodes,
        });
    }

    let node_count = nodes_arr.len();
    let mut nodes = Vec::with_capacity(node_count);

    for (idx, item) in nodes_arr.iter().enumerate() {
        let obj = item.as_object();
        let name = obj
            .and_then(|m| m.get("name"))
            .and_then(JsonValue::as_str)
            .map(ToString::to_string);
        let translation = obj
            .and_then(|m| m.get("translation"))
            .and_then(read_finite_vec3)
            .unwrap_or([0.0, 0.0, 0.0]);
        let mut children = Vec::new();
        if let Some(ch_arr) = obj
            .and_then(|m| m.get("children"))
            .and_then(JsonValue::as_array)
        {
            for ch in ch_arr {
                if let Some(child_idx) = ch.as_usize() {
                    if child_idx >= node_count {
                        return Err(AvatarImportError::InvalidNodeChildIndex {
                            node: idx,
                            child: child_idx,
                        });
                    }
                    children.push(child_idx);
                } else {
                    diagnostics.push_warning(
                        budget.max_diagnostics,
                        AvatarImportWarningKind::MalformedExtensionField,
                        format!("nodes[{idx}].children"),
                        "non-integer child index ignored",
                    );
                }
            }
        }
        nodes.push(ParsedGltfNode {
            name,
            parent: None,
            children,
            translation,
        });
    }

    // Wire parent pointers and reject multi-parent DAGs fail-closed.
    for parent_idx in 0..node_count {
        let children_copy = nodes[parent_idx].children.clone();
        for child_idx in children_copy {
            if let Some(first_parent) = nodes[child_idx].parent {
                return Err(AvatarImportError::MultipleNodeParents {
                    child: child_idx,
                    first_parent,
                    second_parent: parent_idx,
                });
            }
            nodes[child_idx].parent = Some(parent_idx);
        }
    }

    let parents: Vec<Option<usize>> = nodes.iter().map(|n| n.parent).collect();
    let max_depth = validate_hierarchy_acyclic_and_depth(&parents, budget.max_skeleton_depth)?;
    Ok((nodes, max_depth))
}

/// Validate that a `parent` table has no cycles and no node exceeds `max_skeleton_depth`.
///
/// Depth of a root node (`parent == None`) is `0`; a direct child has depth `1`, etc.
pub(crate) fn validate_hierarchy_acyclic_and_depth(
    parents: &[Option<usize>],
    max_skeleton_depth: usize,
) -> Result<usize, AvatarImportError> {
    let n = parents.len();
    let mut cached_depth: Vec<Option<usize>> = vec![None; n];
    let mut state: Vec<u8> = vec![0; n]; // 0 = unvisited, 1 = visiting, 2 = done
    let mut path = Vec::new();
    let mut max_depth = 0usize;

    for start in 0..n {
        if state[start] == 2 {
            continue;
        }
        path.clear();
        let mut cur = start;
        let base_depth = loop {
            if state[cur] == 1 {
                return Err(AvatarImportError::SkeletonCycleDetected { node: cur });
            }
            if state[cur] == 2 {
                break cached_depth[cur].unwrap_or(0);
            }
            state[cur] = 1;
            path.push(cur);
            match parents[cur] {
                None => break 0,
                Some(p) if p >= n => {
                    return Err(AvatarImportError::InvalidNodeChildIndex {
                        node: p,
                        child: cur,
                    });
                }
                Some(p) => {
                    cur = p;
                }
            }
        };

        let start_depth = if parents[path[path.len() - 1]].is_none() {
            0
        } else {
            base_depth + 1
        };
        for (d, &node) in (start_depth..).zip(path.iter().rev()) {
            if d > max_skeleton_depth {
                return Err(AvatarImportError::SkeletonDepthExceeded {
                    depth: d,
                    max_depth: max_skeleton_depth,
                });
            }
            cached_depth[node] = Some(d);
            state[node] = 2;
            if d > max_depth {
                max_depth = d;
            }
        }
    }

    Ok(max_depth)
}

fn read_finite_vec3(val: &JsonValue) -> Option<[f32; 3]> {
    let arr = val.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let x = arr[0].as_f32()?;
    let y = arr[1].as_f32()?;
    let z = arr[2].as_f32()?;
    if x.is_finite() && y.is_finite() && z.is_finite() {
        Some([x, y, z])
    } else {
        None
    }
}
