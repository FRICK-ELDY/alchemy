//! Self-contained GLB 2.0 builder for extracted FBX scenes (s-1157).
//!
//! # Guarantees
//! - Emits a spec-compliant, 4-byte-aligned GLB 2.0 binary (`"glTF"`, version 2) with
//!   `POSITION`, `NORMAL`, `TEXCOORD_0`, optional `JOINTS_0`/`WEIGHTS_0`/`inverseBindMatrices`,
//!   optional morph targets (`targets` + `extras.targetNames`), and optional embedded texture.
//! - Enforces [`AssetDecodeBudget::max_input_bytes`] on the final GLB output fail-closed.

#![forbid(unsafe_code)]

use serde_json::{json, Value};

use crate::asset_decode_budget::AssetDecodeBudget;

use super::extract::ExtractedFbxScene;
use super::FbxImportError;

const GLB_MAGIC: [u8; 4] = *b"glTF";
const GLB_VERSION_2: u32 = 2;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

pub(super) fn build_glb_from_fbx_scene(
    scene: &ExtractedFbxScene,
    budget: &AssetDecodeBudget,
) -> Result<Vec<u8>, FbxImportError> {
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views: Vec<Value> = Vec::new();
    let mut accessors: Vec<Value> = Vec::new();

    let push_view =
        |bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8], target: Option<u32>| -> usize {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let offset = bin.len();
            bin.extend_from_slice(data);
            let mut obj = json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": data.len(),
            });
            if let Some(t) = target {
                obj["target"] = json!(t);
            }
            let idx = views.len();
            views.push(obj);
            idx
        };

    // 1. POSITION
    let (pos_min, pos_max) = compute_vec3_bounds(&scene.mesh.positions);
    let pos_bytes = bytemuck::cast_slice(&scene.mesh.positions);
    let pos_view = push_view(&mut bin, &mut buffer_views, pos_bytes, Some(34962));
    let pos_acc = accessors.len();
    accessors.push(json!({
        "bufferView": pos_view,
        "componentType": 5126,
        "count": scene.mesh.positions.len(),
        "type": "VEC3",
        "min": pos_min,
        "max": pos_max,
    }));

    // 2. NORMAL
    let norm_bytes = bytemuck::cast_slice(&scene.mesh.normals);
    let norm_view = push_view(&mut bin, &mut buffer_views, norm_bytes, Some(34962));
    let norm_acc = accessors.len();
    accessors.push(json!({
        "bufferView": norm_view,
        "componentType": 5126,
        "count": scene.mesh.normals.len(),
        "type": "VEC3",
    }));

    // 3. TEXCOORD_0
    let uv_bytes = bytemuck::cast_slice(&scene.mesh.uvs);
    let uv_view = push_view(&mut bin, &mut buffer_views, uv_bytes, Some(34962));
    let uv_acc = accessors.len();
    accessors.push(json!({
        "bufferView": uv_view,
        "componentType": 5126,
        "count": scene.mesh.uvs.len(),
        "type": "VEC2",
    }));

    // 4. INDICES
    let idx_bytes = bytemuck::cast_slice(&scene.mesh.indices);
    let idx_view = push_view(&mut bin, &mut buffer_views, idx_bytes, Some(34963));
    let idx_acc = accessors.len();
    accessors.push(json!({
        "bufferView": idx_view,
        "componentType": 5125,
        "count": scene.mesh.indices.len(),
        "type": "SCALAR",
    }));

    let mut attributes = json!({
        "POSITION": pos_acc,
        "NORMAL": norm_acc,
        "TEXCOORD_0": uv_acc,
    });

    // 5. Optional JOINTS_0 / WEIGHTS_0
    if let (Some(joints), Some(weights)) = (&scene.mesh.joints, &scene.mesh.weights) {
        let j_bytes = bytemuck::cast_slice(joints);
        let j_view = push_view(&mut bin, &mut buffer_views, j_bytes, Some(34962));
        let j_acc = accessors.len();
        accessors.push(json!({
            "bufferView": j_view,
            "componentType": 5123,
            "count": joints.len(),
            "type": "VEC4",
        }));
        let w_bytes = bytemuck::cast_slice(weights);
        let w_view = push_view(&mut bin, &mut buffer_views, w_bytes, Some(34962));
        let w_acc = accessors.len();
        accessors.push(json!({
            "bufferView": w_view,
            "componentType": 5126,
            "count": weights.len(),
            "type": "VEC4",
        }));
        attributes["JOINTS_0"] = json!(j_acc);
        attributes["WEIGHTS_0"] = json!(w_acc);
    }

    // 6. Optional Morph Targets
    let mut targets_json = Vec::new();
    let mut target_names = Vec::new();
    for mt in &scene.mesh.morph_targets {
        let (dmin, dmax) = compute_vec3_bounds(&mt.position_deltas);
        let d_bytes = bytemuck::cast_slice(&mt.position_deltas);
        let d_view = push_view(&mut bin, &mut buffer_views, d_bytes, Some(34962));
        let d_acc = accessors.len();
        accessors.push(json!({
            "bufferView": d_view,
            "componentType": 5126,
            "count": mt.position_deltas.len(),
            "type": "VEC3",
            "min": dmin,
            "max": dmax,
        }));
        targets_json.push(json!({ "POSITION": d_acc }));
        target_names.push(mt.name.clone());
    }

    // 7. Optional Skin
    let mut skins_json = Vec::new();
    if let Some(skin) = &scene.skin {
        let ibm_bytes = bytemuck::cast_slice(&skin.inverse_bind_matrices);
        let ibm_view = push_view(&mut bin, &mut buffer_views, ibm_bytes, None);
        let ibm_acc = accessors.len();
        accessors.push(json!({
            "bufferView": ibm_view,
            "componentType": 5126,
            "count": skin.inverse_bind_matrices.len(),
            "type": "MAT4",
        }));
        skins_json.push(json!({
            "joints": skin.joint_nodes,
            "inverseBindMatrices": ibm_acc,
        }));
    }

    // 8. Optional embedded texture + material
    let mut images_json = Vec::new();
    let mut textures_json = Vec::new();
    let mut materials_json = Vec::new();
    if let Some(tex) = &scene.base_color_texture {
        let img_view = push_view(&mut bin, &mut buffer_views, &tex.bytes, None);
        images_json.push(json!({
            "bufferView": img_view,
            "mimeType": tex.mime_type,
        }));
        textures_json.push(json!({ "source": 0 }));
        materials_json.push(json!({
            "name": "FbxMaterial",
            "pbrMetallicRoughness": {
                "baseColorTexture": { "index": 0 }
            }
        }));
    } else {
        materials_json.push(json!({
            "name": "FbxMaterial",
            "pbrMetallicRoughness": {
                "baseColorFactor": [1.0, 1.0, 1.0, 1.0]
            }
        }));
    }

    let mut primitive = json!({
        "attributes": attributes,
        "indices": idx_acc,
        "material": 0,
    });
    if !targets_json.is_empty() {
        primitive["targets"] = Value::Array(targets_json);
    }

    let mut mesh_obj = json!({
        "name": "FbxMesh",
        "primitives": [primitive],
    });
    if !target_names.is_empty() {
        mesh_obj["weights"] = json!(vec![0.0f32; target_names.len()]);
        mesh_obj["extras"] = json!({ "targetNames": target_names });
    }

    // 9. Nodes & Scene roots
    let mut is_child = vec![false; scene.nodes.len()];
    for n in &scene.nodes {
        for &c in &n.children {
            if c < is_child.len() {
                is_child[c] = true;
            }
        }
    }
    let root_nodes: Vec<usize> = is_child
        .iter()
        .enumerate()
        .filter_map(|(i, &child)| (!child).then_some(i))
        .collect();

    let mut nodes_json = Vec::with_capacity(scene.nodes.len());
    let mut attached_mesh = false;
    for n in &scene.nodes {
        let mut obj = json!({
            "name": n.name,
            "translation": n.translation,
            "rotation": n.rotation,
            "scale": n.scale,
        });
        if !n.children.is_empty() {
            obj["children"] = json!(n.children);
        }
        if n.is_mesh_node && !attached_mesh {
            obj["mesh"] = json!(0);
            if !skins_json.is_empty() {
                obj["skin"] = json!(0);
            }
            attached_mesh = true;
        }
        nodes_json.push(obj);
    }

    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

    let mut gltf = json!({
        "asset": { "version": "2.0", "generator": "alchemy-fbx-native" },
        "scene": 0,
        "scenes": [{ "nodes": root_nodes }],
        "nodes": nodes_json,
        "meshes": [mesh_obj],
        "materials": materials_json,
        "accessors": accessors,
        "bufferViews": buffer_views,
        "buffers": [{ "byteLength": bin.len() }],
    });
    if !skins_json.is_empty() {
        gltf["skins"] = Value::Array(skins_json);
    }
    if !images_json.is_empty() {
        gltf["images"] = Value::Array(images_json);
        gltf["textures"] = Value::Array(textures_json);
    }

    let mut json_bytes = serde_json::to_vec(&gltf).map_err(|_| FbxImportError::MalformedBinary)?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    if total_len > budget.max_input_bytes {
        return Err(FbxImportError::BudgetExceeded);
    }

    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(&GLB_MAGIC);
    glb.extend_from_slice(&GLB_VERSION_2.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&CHUNK_BIN.to_le_bytes());
    glb.extend_from_slice(&bin);
    Ok(glb)
}

fn compute_vec3_bounds(vecs: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in vecs {
        for i in 0..3 {
            min[i] = min[i].min(v[i]);
            max[i] = max[i].max(v[i]);
        }
    }
    if vecs.is_empty() {
        ([0.0; 3], [0.0; 3])
    } else {
        (min, max)
    }
}
