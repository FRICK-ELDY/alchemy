//! FBX `Objects` / `Connections` scene orchestration and hierarchy validation (s-1157).
//!
//! # Guarantees
//! - Selects the primary mesh geometry deterministically (in document appearance order).
//! - Validates single-parent acyclic node hierarchy before GLB emission.
//! - Delegates geometry/skin/morph extraction to `geometry.rs` and textures to `texture.rs`.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::path::Path;

use glam::{EulerRot, Quat};

use crate::asset_decode_budget::AssetDecodeBudget;

use super::binary::{FbxDocument, FbxNode};
use super::geometry::{
    build_morph_targets, clean_fbx_name, extract_skinning, parse_cluster, parse_mesh_geometry,
    parse_shape, triangulate_polygons, RawCluster, RawGeometry, RawShape,
};
use super::texture::extract_texture_from_node;
use super::FbxImportError;

#[derive(Clone, Debug)]
pub(super) struct ExtractedFbxScene {
    pub nodes: Vec<ExtractedNode>,
    pub mesh: ExtractedMesh,
    pub skin: Option<ExtractedSkin>,
    pub base_color_texture: Option<ExtractedTexture>,
}

#[derive(Clone, Debug)]
pub(super) struct ExtractedNode {
    pub name: String,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub children: Vec<usize>,
    pub is_mesh_node: bool,
}

#[derive(Clone, Debug)]
pub(super) struct ExtractedMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub joints: Option<Vec<[u16; 4]>>,
    pub weights: Option<Vec<[f32; 4]>>,
    pub morph_targets: Vec<ExtractedMorphTarget>,
}

#[derive(Clone, Debug)]
pub(super) struct ExtractedMorphTarget {
    pub name: String,
    pub position_deltas: Vec<[f32; 3]>,
}

#[derive(Clone, Debug)]
pub(super) struct ExtractedSkin {
    pub joint_nodes: Vec<usize>,
    pub inverse_bind_matrices: Vec<[f32; 16]>,
}

#[derive(Clone, Debug)]
pub(super) struct ExtractedTexture {
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

struct RawModel {
    name: String,
    kind: String,
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}

pub(super) fn extract_fbx_scene(
    doc: &FbxDocument,
    base_dir: Option<&Path>,
    budget: &mut AssetDecodeBudget,
) -> Result<ExtractedFbxScene, FbxImportError> {
    let objects = doc
        .children
        .iter()
        .find(|n| n.name == "Objects")
        .ok_or(FbxImportError::NoGeometry)?;

    let mut geometries: HashMap<i64, RawGeometry> = HashMap::new();
    let mut geometry_order: Vec<i64> = Vec::new();
    let mut shapes: HashMap<i64, RawShape> = HashMap::new();
    let mut models: HashMap<i64, RawModel> = HashMap::new();
    let mut model_order: Vec<i64> = Vec::new();
    let mut clusters: HashMap<i64, RawCluster> = HashMap::new();
    let mut skins: Vec<i64> = Vec::new();
    let mut blendshape_deformers: HashSet<i64> = HashSet::new();
    let mut embedded_video_nodes: Vec<&FbxNode> = Vec::new();
    let mut fallback_texture_nodes: Vec<&FbxNode> = Vec::new();

    for node in &objects.children {
        match node.name.as_str() {
            "Geometry" => {
                let id = prop_id(node)?;
                let kind = node
                    .properties
                    .get(2)
                    .and_then(|p| p.as_str())
                    .unwrap_or("");
                if kind == "Shape" {
                    if let Some(shape) = parse_shape(node)? {
                        shapes.insert(id, shape);
                    }
                } else {
                    let geom = parse_mesh_geometry(node, budget)?;
                    if !geometries.contains_key(&id) {
                        geometry_order.push(id);
                    }
                    geometries.insert(id, geom);
                }
            }
            "Model" => {
                let id = prop_id(node)?;
                let model = parse_model(node)?;
                if !models.contains_key(&id) {
                    model_order.push(id);
                }
                models.insert(id, model);
            }
            "Deformer" => {
                let id = prop_id(node)?;
                let kind = node
                    .properties
                    .get(2)
                    .and_then(|p| p.as_str())
                    .unwrap_or("");
                if kind == "Skin" {
                    skins.push(id);
                } else if kind == "Cluster" {
                    clusters.insert(id, parse_cluster(node)?);
                } else if kind == "BlendShape" || kind == "BlendShapeChannel" {
                    blendshape_deformers.insert(id);
                }
            }
            "Video" => {
                if has_embedded_content(node) {
                    embedded_video_nodes.push(node);
                } else {
                    fallback_texture_nodes.push(node);
                }
            }
            "Texture" => {
                fallback_texture_nodes.push(node);
            }
            _ => {}
        }
    }

    let mut base_color_texture: Option<ExtractedTexture> = None;
    for node in embedded_video_nodes {
        if let Some(tex) = extract_texture_from_node(node, base_dir, budget)? {
            base_color_texture = Some(tex);
            break;
        }
    }
    if base_color_texture.is_none() {
        for node in fallback_texture_nodes {
            if let Some(tex) = extract_texture_from_node(node, base_dir, budget)? {
                base_color_texture = Some(tex);
                break;
            }
        }
    }

    let &geom_id = geometry_order.first().ok_or(FbxImportError::NoGeometry)?;
    let raw_geom = geometries
        .remove(&geom_id)
        .ok_or(FbxImportError::NoGeometry)?;

    let mut child_to_parents: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut parent_to_children: HashMap<i64, Vec<i64>> = HashMap::new();
    if let Some(conns) = doc.children.iter().find(|n| n.name == "Connections") {
        for c in conns.children_named("C") {
            let Some(child) = c.properties.get(1).and_then(|p| p.as_i64()) else {
                continue;
            };
            let Some(parent) = c.properties.get(2).and_then(|p| p.as_i64()) else {
                continue;
            };
            child_to_parents.entry(child).or_default().push(parent);
            parent_to_children.entry(parent).or_default().push(child);
        }
    }

    let (nodes, model_id_to_idx) = build_node_hierarchy(&model_order, &models, &child_to_parents)?;

    let vcount = raw_geom.positions.len();
    let indices = triangulate_polygons(&raw_geom.poly_indices, vcount, budget)?;
    let normals = if raw_geom.normals.len() == vcount {
        raw_geom.normals
    } else {
        vec![[0.0, 1.0, 0.0]; vcount]
    };
    let uvs = if raw_geom.uvs.len() == vcount {
        raw_geom.uvs
    } else {
        vec![[0.0, 0.0]; vcount]
    };

    let (skin, joints, weights) = extract_skinning(
        geom_id,
        vcount,
        &skins,
        &clusters,
        &parent_to_children,
        &model_id_to_idx,
    )?;

    let connected_shape_ids =
        collect_connected_shapes(geom_id, &shapes, &blendshape_deformers, &parent_to_children);
    let morph_targets = build_morph_targets(&shapes, &connected_shape_ids, vcount, budget)?;

    Ok(ExtractedFbxScene {
        nodes,
        mesh: ExtractedMesh {
            positions: raw_geom.positions,
            normals,
            uvs,
            indices,
            joints,
            weights,
            morph_targets,
        },
        skin,
        base_color_texture,
    })
}

fn has_embedded_content(node: &FbxNode) -> bool {
    node.child("Content")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_raw())
        .is_some_and(|b| !b.is_empty())
}

fn collect_connected_shapes(
    geom_id: i64,
    shapes: &HashMap<i64, RawShape>,
    blendshape_deformers: &HashSet<i64>,
    parent_to_children: &HashMap<i64, Vec<i64>>,
) -> Vec<i64> {
    const MAX_SHAPE_CONN_DEPTH: usize = 4;
    let mut visited: HashSet<i64> = HashSet::new();
    let mut stack: Vec<(i64, usize)> = vec![(geom_id, 0)];
    let mut out: Vec<i64> = Vec::new();
    visited.insert(geom_id);

    while let Some((cur, depth)) = stack.pop() {
        if depth >= MAX_SHAPE_CONN_DEPTH {
            continue;
        }
        let Some(kids) = parent_to_children.get(&cur) else {
            continue;
        };
        for &kid in kids {
            if shapes.contains_key(&kid) {
                if visited.insert(kid) {
                    out.push(kid);
                }
            } else if blendshape_deformers.contains(&kid) && visited.insert(kid) {
                stack.push((kid, depth + 1));
            }
        }
    }
    out
}

fn build_node_hierarchy(
    model_order: &[i64],
    models: &HashMap<i64, RawModel>,
    child_to_parents: &HashMap<i64, Vec<i64>>,
) -> Result<(Vec<ExtractedNode>, HashMap<i64, usize>), FbxImportError> {
    let mut model_id_to_idx: HashMap<i64, usize> = HashMap::new();
    let mut nodes: Vec<ExtractedNode> = Vec::with_capacity(model_order.len() + 1);
    for &mid in model_order {
        if let Some(m) = models.get(&mid) {
            let idx = nodes.len();
            model_id_to_idx.insert(mid, idx);
            nodes.push(ExtractedNode {
                name: m.name.clone(),
                translation: m.translation,
                rotation: m.rotation,
                scale: m.scale,
                children: Vec::new(),
                is_mesh_node: m.kind == "Mesh",
            });
        }
    }

    let mut parent_of: Vec<Option<usize>> = vec![None; nodes.len()];
    for &mid in model_order {
        let Some(&child_idx) = model_id_to_idx.get(&mid) else {
            continue;
        };
        if let Some(parents) = child_to_parents.get(&mid) {
            for &pid in parents {
                if let Some(&parent_idx) = model_id_to_idx.get(&pid) {
                    if parent_idx == child_idx {
                        return Err(FbxImportError::InvalidBoneReference);
                    }
                    if let Some(existing) = parent_of[child_idx] {
                        if existing != parent_idx {
                            return Err(FbxImportError::InvalidBoneReference);
                        }
                        continue;
                    }
                    parent_of[child_idx] = Some(parent_idx);
                    nodes[parent_idx].children.push(child_idx);
                }
            }
        }
    }

    // Fail-closed cycle check across all model nodes.
    for start in 0..nodes.len() {
        let mut cur = parent_of[start];
        let mut steps = 0usize;
        while let Some(p) = cur {
            if p == start || steps > nodes.len() {
                return Err(FbxImportError::InvalidBoneReference);
            }
            cur = parent_of[p];
            steps += 1;
        }
    }

    if !nodes.iter().any(|n| n.is_mesh_node) {
        nodes.push(ExtractedNode {
            name: "FbxMesh".to_string(),
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            children: Vec::new(),
            is_mesh_node: true,
        });
    }

    Ok((nodes, model_id_to_idx))
}

fn prop_id(node: &FbxNode) -> Result<i64, FbxImportError> {
    node.properties
        .first()
        .and_then(|p| p.as_i64())
        .ok_or(FbxImportError::MalformedBinary)
}

fn parse_model(node: &FbxNode) -> Result<RawModel, FbxImportError> {
    let name = clean_fbx_name(
        node.properties
            .get(1)
            .and_then(|p| p.as_str())
            .unwrap_or("Node"),
    );
    let kind = node
        .properties
        .get(2)
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let mut translation = [0.0f32; 3];
    let mut euler_deg = [0.0f32; 3];
    let mut scale = [1.0f32; 3];

    if let Some(props70) = node.child("Properties70") {
        for p in props70.children_named("P") {
            let pname = p.properties.first().and_then(|v| v.as_str()).unwrap_or("");
            if let Some(v) = read_p70_vec3(p) {
                if !v.iter().all(|x| x.is_finite()) {
                    return Err(FbxImportError::NonFiniteValue);
                }
                match pname {
                    "Lcl Translation" => translation = v,
                    "Lcl Rotation" => euler_deg = v,
                    "Lcl Scaling" => scale = v,
                    _ => {}
                }
            }
        }
    }

    let q = Quat::from_euler(
        EulerRot::XYZ,
        euler_deg[0].to_radians(),
        euler_deg[1].to_radians(),
        euler_deg[2].to_radians(),
    );
    Ok(RawModel {
        name,
        kind,
        translation,
        rotation: [q.x, q.y, q.z, q.w],
        scale,
    })
}

fn read_p70_vec3(p: &FbxNode) -> Option<[f32; 3]> {
    let x = p.properties.get(4)?.as_f64()? as f32;
    let y = p.properties.get(5)?.as_f64()? as f32;
    let z = p.properties.get(6)?.as_f64()? as f32;
    Some([x, y, z])
}
