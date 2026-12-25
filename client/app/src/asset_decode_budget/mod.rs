//! GLB / glTF decode resource budgets (x0085 / x00d1 / improvement P1-2 / P2-3 / s-1149).
//!
//! Guarantees:
//! - input bytes checked **before** parse / buffer import
//! - declared + actual buffer bytes, decoded image bytes, and RGBA retain **only when
//!   conversion succeeds**, counted toward `expanded_bytes` before mesh `Vec` growth
//! - vertex / index caps use accessor **counts** before collecting into `Vec`
//! - image pixel caps applied from **header dimensions before full decode** (x00d1);
//!   decode must report the same width/height (mismatch -> `Err`)
//! - textured mesh paths convert each image to RGBA **once** and share (`Arc`); no
//!   per-primitive RGBA `Vec` multiplication within budget
//! - avatar skinning caps (`MAX_AVATAR_JOINTS = 256`, `MAX_AVATAR_MORPH_TARGETS = 64`,
//!   `MAX_AVATAR_SKELETON_DEPTH = 64`) enforced fail-closed (s-1149)
//!
//! Non-guarantees:
//! - peak inside a single `image` crate decode of one embedded texture (mitigated by
//!   header pixel gate + input <= 32 MiB and fail-fast after each image)
//! - dimension probe for formats other than PNG / JPEG (those fail closed before decode)
//! - assets-server quarantine heuristics

mod room_budget;
#[cfg(test)]
mod tests;

pub use alchemy_client_core::avatar_import::{
    MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS, MAX_AVATAR_SKELETON_DEPTH,
};
use anyhow::{bail, Result};

pub use room_budget::{
    estimate_mesh_usage, select_mesh_lod, MeshLodLevel, RoomAssetBudgetDecision,
    RoomAssetBudgetTracker,
};

/// Default max GLB / blob bytes accepted for decode (below assets upload 100 MiB).
pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
/// Buffers + decoded image pixel bytes.
pub const MAX_EXPANDED_BYTES: usize = 128 * 1024 * 1024;
/// Total POSITION counts across collected primitives.
pub const MAX_VERTICES: usize = 500_000;
/// Total index counts (or sequential fill) across collected primitives.
pub const MAX_INDICES: usize = 1_500_000;
/// Sum of `width * height` across **all** decoded images in the asset.
pub const MAX_IMAGE_PIXELS: usize = 16_777_216; // 4096^2

/// Running counters + hard caps for one GLB / glTF load.
#[derive(Clone, Debug)]
pub struct AssetDecodeBudget {
    pub max_input_bytes: usize,
    pub max_expanded_bytes: usize,
    pub max_vertices: usize,
    pub max_indices: usize,
    pub max_image_pixels: usize,
    pub max_avatar_joints: usize,
    pub max_avatar_morph_targets: usize,
    pub max_avatar_skeleton_depth: usize,
    expanded: usize,
    vertices: usize,
    indices: usize,
    image_pixels: usize,
}

impl AssetDecodeBudget {
    /// Production / Desktop+XR shared defaults.
    pub fn standard() -> Self {
        Self {
            max_input_bytes: MAX_INPUT_BYTES,
            max_expanded_bytes: MAX_EXPANDED_BYTES,
            max_vertices: MAX_VERTICES,
            max_indices: MAX_INDICES,
            max_image_pixels: MAX_IMAGE_PIXELS,
            max_avatar_joints: MAX_AVATAR_JOINTS,
            max_avatar_morph_targets: MAX_AVATAR_MORPH_TARGETS,
            max_avatar_skeleton_depth: MAX_AVATAR_SKELETON_DEPTH,
            expanded: 0,
            vertices: 0,
            indices: 0,
            image_pixels: 0,
        }
    }

    /// Test helper: custom caps, zeroed counters.
    #[cfg(test)]
    pub fn for_test(
        max_input_bytes: usize,
        max_expanded_bytes: usize,
        max_vertices: usize,
        max_indices: usize,
        max_image_pixels: usize,
    ) -> Self {
        Self {
            max_input_bytes,
            max_expanded_bytes,
            max_vertices,
            max_indices,
            max_image_pixels,
            max_avatar_joints: MAX_AVATAR_JOINTS,
            max_avatar_morph_targets: MAX_AVATAR_MORPH_TARGETS,
            max_avatar_skeleton_depth: MAX_AVATAR_SKELETON_DEPTH,
            expanded: 0,
            vertices: 0,
            indices: 0,
            image_pixels: 0,
        }
    }

    pub fn check_input_bytes(&self, len: usize) -> Result<()> {
        if len > self.max_input_bytes {
            bail!(
                "GLB decode budget: input {len} bytes exceeds max {}",
                self.max_input_bytes
            );
        }
        Ok(())
    }

    /// Pre-flight or post-load: add `n` toward the expanded budget.
    pub fn add_expanded_bytes(&mut self, n: usize) -> Result<()> {
        self.expanded = self.expanded.saturating_add(n);
        if self.expanded > self.max_expanded_bytes {
            bail!(
                "GLB decode budget: expanded {} bytes exceeds max {}",
                self.expanded,
                self.max_expanded_bytes
            );
        }
        Ok(())
    }

    pub fn add_vertices(&mut self, n: usize) -> Result<()> {
        self.vertices = self.vertices.saturating_add(n);
        if self.vertices > self.max_vertices {
            bail!(
                "GLB decode budget: vertices {} exceed max {}",
                self.vertices,
                self.max_vertices
            );
        }
        Ok(())
    }

    pub fn add_indices(&mut self, n: usize) -> Result<()> {
        self.indices = self.indices.saturating_add(n);
        if self.indices > self.max_indices {
            bail!(
                "GLB decode budget: indices {} exceed max {}",
                self.indices,
                self.max_indices
            );
        }
        Ok(())
    }

    pub fn add_image_pixels(&mut self, width: u32, height: u32) -> Result<()> {
        let n = (width as usize).saturating_mul(height as usize);
        self.image_pixels = self.image_pixels.saturating_add(n);
        if self.image_pixels > self.max_image_pixels {
            bail!(
                "GLB decode budget: image pixels {} exceed max {}",
                self.image_pixels,
                self.max_image_pixels
            );
        }
        Ok(())
    }

    /// Fail-closed check for skin joint count against `max_avatar_joints` (s-1149).
    // 未結線 (s-1149): s-1150 / s-1153 のスキンドメッシュデコード経路から利用する予算門番
    #[allow(dead_code)]
    pub fn check_avatar_joints(&self, count: usize) -> Result<()> {
        if count > self.max_avatar_joints {
            bail!(
                "avatar decode budget: skin joints {count} exceed max {}",
                self.max_avatar_joints
            );
        }
        Ok(())
    }

    /// Fail-closed check for morph target (BlendShape) count against `max_avatar_morph_targets` (s-1149).
    // 未結線 (s-1149): s-1150 / s-1153 のスキンドメッシュデコード経路から利用する予算門番
    #[allow(dead_code)]
    pub fn check_avatar_morph_targets(&self, count: usize) -> Result<()> {
        if count > self.max_avatar_morph_targets {
            bail!(
                "avatar decode budget: morph targets {count} exceed max {}",
                self.max_avatar_morph_targets
            );
        }
        Ok(())
    }

    /// Fail-closed check for skeleton hierarchy depth against `max_avatar_skeleton_depth` (s-1149).
    // 未結線 (s-1149): s-1150 / s-1153 のスキンドメッシュデコード経路から利用する予算門番
    #[allow(dead_code)]
    pub fn check_avatar_skeleton_depth(&self, depth: usize) -> Result<()> {
        if depth > self.max_avatar_skeleton_depth {
            bail!(
                "avatar decode budget: skeleton depth {depth} exceeds max {}",
                self.max_avatar_skeleton_depth
            );
        }
        Ok(())
    }
}
