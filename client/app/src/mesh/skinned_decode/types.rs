//! CPU data structures for decoded skinned meshes, BlendShapes, skeletons, and avatar metadata (s-1149).

use std::sync::Arc;

use alchemy_client_core::avatar_import::{
    AlchemyExpressionToggleSpec, AvatarImportDiagnostics, AvatarImportSourceKind,
    AvatarStructureClassification, HumanoidBoneMap, SpringBoneSpec,
};
use alchemy_client_core::liltoon_import::LilToonImportResult;
use glam::Mat4;

use super::super::primitives::{CpuMeshSubmesh, CpuRgbaImage};

/// Sparse per-vertex position & normal delta for one BlendShape (morph target) (s-1149).
// 未結線 (s-1149): s-1150 GPU BlendShape バッファ構築から参照されるデータ型
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendShapeDelta {
    /// Index into [`CpuSkinnedMesh::positions`] / [`CpuSkinnedMesh::normals`].
    pub vertex_index: u32,
    /// Finite position offset in mesh-local space.
    pub position_delta: [f32; 3],
    /// Finite normal offset in mesh-local space (`[0, 0, 0]` when absent).
    pub normal_delta: [f32; 3],
}

/// One named BlendShape (morph target) with sparse non-zero deltas (s-1149).
// 未結線 (s-1149): s-1150 / s-1152 表情・リップシンク駆動から参照されるデータ型
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct BlendShapeTarget {
    pub name: Option<String>,
    pub deltas: Vec<BlendShapeDelta>,
}

/// One node in a decoded glTF skeleton hierarchy (s-1149).
// 未結線 (s-1149): s-1150 / s-1151 スキニング・IK 構築から参照されるノード型
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonNode {
    pub node_index: usize,
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub local_transform: Mat4,
    pub rest_world: Mat4,
}

/// One skin joint binding a glTF node index to its inverse bind matrix (s-1149).
// 未結線 (s-1149): s-1150 GPU ボーンパレット生成から参照されるジョイント型
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinJoint {
    pub node_index: usize,
    pub inverse_bind_matrix: Mat4,
}

/// Decoded acyclic skeleton hierarchy, skin joints, and resolved Humanoid bone map (s-1149).
// 未結線 (s-1149): s-1150 / s-1151 スキニング・IK 構築から参照される骨格型
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct Skeleton {
    pub nodes: Vec<SkeletonNode>,
    pub joints: Vec<SkinJoint>,
    pub humanoid: HumanoidBoneMap,
    pub source_kind: AvatarImportSourceKind,
    pub max_depth: usize,
}

/// Full CPU representation of a decoded `.vrm` / `.glb` / `.gltf` skinned or static model (s-1149).
// 未結線 (s-1149): s-1150 GPU スキニングアップロードおよび s-1153 D&D 召喚から利用されるデコード結果型
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct CpuSkinnedMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub uv0: Vec<[f32; 2]>,
    /// Per-vertex 4 bone indices into [`Skeleton::joints`] (`[0; 4]` for unskinned meshes).
    pub joints: Vec<[u16; 4]>,
    /// Per-vertex normalized 4 bone weights (`[0.0; 4]` for unskinned meshes; sum == 1.0 when skinned).
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub base_color: Option<Arc<CpuRgbaImage>>,
    pub submeshes: Vec<CpuMeshSubmesh>,
    pub blend_shapes: Vec<BlendShapeTarget>,
    pub skeleton: Skeleton,
    pub materials: Vec<LilToonImportResult>,
    pub spring_bones: Vec<SpringBoneSpec>,
    pub alchemy_expressions: Vec<AlchemyExpressionToggleSpec>,
    pub classification: AvatarStructureClassification,
    pub diagnostics: AvatarImportDiagnostics,
    pub radius: f32,
}
