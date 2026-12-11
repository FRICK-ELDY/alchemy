//! GLB / glTF decode resource budgets (x0085 / x00d1 / improvement P1-2 / P2-3).
//!
//! Guarantees:
//! - input bytes checked **before** parse / buffer import
//! - declared + actual buffer bytes, decoded image bytes, and RGBA retain **only when
//!   conversion succeeds**, counted toward `expanded_bytes` before mesh `Vec` growth
//! - vertex / index caps use accessor **counts** before collecting into `Vec`
//! - image pixel caps applied from **header dimensions before full decode** (x00d1);
//!   decode must report the same width/height (mismatch → `Err`)
//! - textured mesh paths convert each image to RGBA **once** and share (`Arc`); no
//!   per-primitive RGBA `Vec` multiplication within budget
//!
//! Non-guarantees:
//! - peak inside a single `image` crate decode of one embedded texture (mitigated by
//!   header pixel gate + input ≤32 MiB and fail-fast after each image)
//! - dimension probe for formats other than PNG / JPEG (those fail closed before decode)
//! - assets-server quarantine heuristics

use anyhow::{bail, Result};

/// Default max GLB / blob bytes accepted for decode (below assets upload 100 MiB).
pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
/// Buffers + decoded image pixel bytes.
pub const MAX_EXPANDED_BYTES: usize = 128 * 1024 * 1024;
/// Total POSITION counts across collected primitives.
pub const MAX_VERTICES: usize = 500_000;
/// Total index counts (or sequential fill) across collected primitives.
pub const MAX_INDICES: usize = 1_500_000;
/// Sum of `width * height` across **all** decoded images in the asset.
pub const MAX_IMAGE_PIXELS: usize = 16_777_216; // 4096²

/// S16: Per-entity vertex ceiling admitted to GPU world mesh cache (over → fallback box).
pub const MAX_ENTITY_VERTICES: usize = 100_000;
/// S16: Room-wide cumulative vertex ceiling across all resident world meshes.
pub const MAX_ROOM_VERTICES: usize = 1_000_000;
/// S16: Per-entity estimated GPU VRAM ceiling (32 MiB; vertex + index + baseColor RGBA).
pub const MAX_ENTITY_VRAM_BYTES: usize = 32 * 1024 * 1024;
/// S16: Room-wide cumulative estimated GPU VRAM ceiling (256 MiB).
pub const MAX_ROOM_VRAM_BYTES: usize = 256 * 1024 * 1024;
/// GPU `MeshVertex` stride in bytes (position 12 + normal 12 + uv 8 + tangent 16).
pub const GPU_VERTEX_STRIDE_BYTES: usize = 48;
/// Distance (meters) above which a world mesh switches from Full geometry to ProxyBox LOD (S16).
pub const LOD_FULL_TO_PROXY_DIST_M: f32 = 45.0;
/// Distance (meters) below which a ProxyBox LOD switches back to Full geometry (hysteresis · S16).
pub const LOD_PROXY_TO_FULL_DIST_M: f32 = 40.0;

/// Estimated GPU footprint of one resident world mesh (S16).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshResourceUsage {
    pub vertices: usize,
    pub vram_bytes: usize,
}

/// Compute estimated GPU vertex + index + RGBA texture footprint for one mesh (S16).
#[must_use]
pub fn estimate_mesh_usage(
    vertices: usize,
    indices: usize,
    base_color_dims: Option<(u32, u32)>,
) -> MeshResourceUsage {
    let vbo_bytes = vertices.saturating_mul(GPU_VERTEX_STRIDE_BYTES);
    let ibo_bytes = indices.saturating_mul(std::mem::size_of::<u32>());
    let tex_bytes = base_color_dims
        .map(|(w, h)| (w as usize).saturating_mul(h as usize).saturating_mul(4))
        .unwrap_or(0);
    MeshResourceUsage {
        vertices,
        vram_bytes: vbo_bytes
            .saturating_add(ibo_bytes)
            .saturating_add(tex_bytes),
    }
}

/// Admission outcome for a decoded world mesh against per-entity and room-wide budgets (S16).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomAssetBudgetDecision {
    Accept,
    FallbackBox { reason: String },
}

/// Room-wide resident world-mesh budget tracker (per-entity & cumulative vertex/VRAM caps · S16).
#[derive(Clone, Debug)]
pub struct RoomAssetBudgetTracker {
    pub max_entity_vertices: usize,
    pub max_room_vertices: usize,
    pub max_entity_vram_bytes: usize,
    pub max_room_vram_bytes: usize,
    entries: std::collections::HashMap<String, MeshResourceUsage>,
    total_vertices: usize,
    total_vram_bytes: usize,
}

impl Default for RoomAssetBudgetTracker {
    fn default() -> Self {
        Self::standard()
    }
}

impl RoomAssetBudgetTracker {
    #[must_use]
    pub fn standard() -> Self {
        Self {
            max_entity_vertices: MAX_ENTITY_VERTICES,
            max_room_vertices: MAX_ROOM_VERTICES,
            max_entity_vram_bytes: MAX_ENTITY_VRAM_BYTES,
            max_room_vram_bytes: MAX_ROOM_VRAM_BYTES,
            entries: std::collections::HashMap::new(),
            total_vertices: 0,
            total_vram_bytes: 0,
        }
    }

    #[cfg(test)]
    pub fn with_caps(
        max_entity_vertices: usize,
        max_room_vertices: usize,
        max_entity_vram_bytes: usize,
        max_room_vram_bytes: usize,
    ) -> Self {
        Self {
            max_entity_vertices,
            max_room_vertices,
            max_entity_vram_bytes,
            max_room_vram_bytes,
            entries: std::collections::HashMap::new(),
            total_vertices: 0,
            total_vram_bytes: 0,
        }
    }

    #[inline]
    pub fn total_vertices(&self) -> usize {
        self.total_vertices
    }

    #[inline]
    pub fn total_vram_bytes(&self) -> usize {
        self.total_vram_bytes
    }

    /// Admit or reject `blake3` with `usage` against per-entity and room-wide caps.
    ///
    /// On reject, any previous resident entry for `blake3` is evicted so stale totals never leak.
    pub fn try_admit(&mut self, blake3: &str, usage: MeshResourceUsage) -> RoomAssetBudgetDecision {
        if usage.vertices > self.max_entity_vertices {
            self.remove(blake3);
            return RoomAssetBudgetDecision::FallbackBox {
                reason: format!(
                    "Asset fallback box: entity vertices {} > cap {}",
                    usage.vertices, self.max_entity_vertices
                ),
            };
        }
        if usage.vram_bytes > self.max_entity_vram_bytes {
            self.remove(blake3);
            return RoomAssetBudgetDecision::FallbackBox {
                reason: format!(
                    "Asset fallback box: entity VRAM {} B > cap {} B",
                    usage.vram_bytes, self.max_entity_vram_bytes
                ),
            };
        }

        let prev = self.entries.get(blake3).copied().unwrap_or_default();
        let next_vertices = self
            .total_vertices
            .saturating_sub(prev.vertices)
            .saturating_add(usage.vertices);
        if next_vertices > self.max_room_vertices {
            self.remove(blake3);
            return RoomAssetBudgetDecision::FallbackBox {
                reason: format!(
                    "Asset fallback box: room vertices {} > cap {}",
                    next_vertices, self.max_room_vertices
                ),
            };
        }

        let next_vram = self
            .total_vram_bytes
            .saturating_sub(prev.vram_bytes)
            .saturating_add(usage.vram_bytes);
        if next_vram > self.max_room_vram_bytes {
            self.remove(blake3);
            return RoomAssetBudgetDecision::FallbackBox {
                reason: format!(
                    "Asset fallback box: room VRAM {} B > cap {} B",
                    next_vram, self.max_room_vram_bytes
                ),
            };
        }

        self.total_vertices = next_vertices;
        self.total_vram_bytes = next_vram;
        self.entries.insert(blake3.to_string(), usage);
        RoomAssetBudgetDecision::Accept
    }

    pub fn remove(&mut self, blake3: &str) {
        if let Some(prev) = self.entries.remove(blake3) {
            self.total_vertices = self.total_vertices.saturating_sub(prev.vertices);
            self.total_vram_bytes = self.total_vram_bytes.saturating_sub(prev.vram_bytes);
        }
    }

    pub fn retain(&mut self, keep: &std::collections::HashSet<String>) {
        self.entries.retain(|k, _| keep.contains(k));
        self.recompute_totals();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_vertices = 0;
        self.total_vram_bytes = 0;
    }

    fn recompute_totals(&mut self) {
        let mut verts = 0usize;
        let mut vram = 0usize;
        for u in self.entries.values() {
            verts = verts.saturating_add(u.vertices);
            vram = vram.saturating_add(u.vram_bytes);
        }
        self.total_vertices = verts;
        self.total_vram_bytes = vram;
    }
}

/// Distance-based world mesh LOD tier (S16).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeshLodLevel {
    /// Full GLB geometry.
    #[default]
    Full,
    /// Lightweight unit-cube proxy drawn at long distance.
    ProxyBox,
}

/// Select next [`MeshLodLevel`] with hysteresis band `[LOD_PROXY_TO_FULL_DIST_M, LOD_FULL_TO_PROXY_DIST_M]` (S16).
#[must_use]
pub fn select_mesh_lod(distance_m: f32, prev: MeshLodLevel) -> MeshLodLevel {
    if !distance_m.is_finite() || distance_m < 0.0 {
        return MeshLodLevel::ProxyBox;
    }
    match prev {
        MeshLodLevel::Full => {
            if distance_m >= LOD_FULL_TO_PROXY_DIST_M {
                MeshLodLevel::ProxyBox
            } else {
                MeshLodLevel::Full
            }
        }
        MeshLodLevel::ProxyBox => {
            if distance_m <= LOD_PROXY_TO_FULL_DIST_M {
                MeshLodLevel::Full
            } else {
                MeshLodLevel::ProxyBox
            }
        }
    }
}

/// Running counters + hard caps for one GLB load.
#[derive(Clone, Debug)]
pub struct AssetDecodeBudget {
    pub max_input_bytes: usize,
    pub max_expanded_bytes: usize,
    pub max_vertices: usize,
    pub max_indices: usize,
    pub max_image_pixels: usize,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_over_budget_errs() {
        let b = AssetDecodeBudget::for_test(8, 1024, 100, 100, 100);
        assert!(b.check_input_bytes(9).is_err());
        assert!(b.check_input_bytes(8).is_ok());
    }

    #[test]
    fn vertex_counter_errs_past_cap() {
        let mut b = AssetDecodeBudget::for_test(1024, 1024, 3, 100, 100);
        assert!(b.add_vertices(2).is_ok());
        assert!(b.add_vertices(2).is_err());
    }

    #[test]
    fn expanded_and_index_and_pixels_counters() {
        let mut b = AssetDecodeBudget::for_test(1024, 10, 100, 5, 4);
        assert!(b.add_expanded_bytes(6).is_ok());
        assert!(b.add_expanded_bytes(5).is_err());

        let mut b = AssetDecodeBudget::for_test(1024, 1024, 100, 5, 4);
        assert!(b.add_indices(5).is_ok());
        assert!(b.add_indices(1).is_err());

        let mut b = AssetDecodeBudget::for_test(1024, 1024, 100, 100, 4);
        assert!(b.add_image_pixels(2, 2).is_ok());
        assert!(b.add_image_pixels(1, 1).is_err());
    }

    #[test]
    fn s16_room_asset_budget_caps_entity_and_room_and_evicts_on_retain() {
        let mut tracker = RoomAssetBudgetTracker::with_caps(1_000, 2_000, 100_000, 180_000);

        // Over single-entity vertex cap -> fallback box
        let over_verts = estimate_mesh_usage(1_001, 3_000, None);
        assert!(matches!(
            tracker.try_admit("aaa", over_verts),
            RoomAssetBudgetDecision::FallbackBox { .. }
        ));
        assert_eq!(tracker.total_vertices(), 0);

        // Over single-entity VRAM cap (256x256 RGBA = 262,144 B > 100,000 B) -> fallback box
        let over_vram = estimate_mesh_usage(100, 300, Some((256, 256)));
        assert!(matches!(
            tracker.try_admit("bbb", over_vram),
            RoomAssetBudgetDecision::FallbackBox { .. }
        ));

        // Admit two valid meshes (800 verts each, ~45 KB each)
        let ok_mesh = estimate_mesh_usage(800, 1_500, None);
        assert_eq!(
            tracker.try_admit("m1", ok_mesh),
            RoomAssetBudgetDecision::Accept
        );
        assert_eq!(
            tracker.try_admit("m2", ok_mesh),
            RoomAssetBudgetDecision::Accept
        );
        assert_eq!(tracker.total_vertices(), 1_600);

        // Third mesh exceeds room vertex cap (1,600 + 800 = 2,400 > 2,000) -> fallback box, m1/m2 kept
        assert!(matches!(
            tracker.try_admit("m3", ok_mesh),
            RoomAssetBudgetDecision::FallbackBox { .. }
        ));
        assert_eq!(tracker.total_vertices(), 1_600);

        // Retain only m1 -> frees m2 -> m3 can now be admitted
        let keep: std::collections::HashSet<String> = ["m1".to_string()].into_iter().collect();
        tracker.retain(&keep);
        assert_eq!(tracker.total_vertices(), 800);
        assert_eq!(
            tracker.try_admit("m3", ok_mesh),
            RoomAssetBudgetDecision::Accept
        );
        assert_eq!(tracker.total_vertices(), 1_600);
    }

    #[test]
    fn s16_mesh_lod_hysteresis_and_non_finite_safety() {
        assert_eq!(
            select_mesh_lod(10.0, MeshLodLevel::Full),
            MeshLodLevel::Full
        );
        assert_eq!(
            select_mesh_lod(LOD_FULL_TO_PROXY_DIST_M, MeshLodLevel::Full),
            MeshLodLevel::ProxyBox
        );
        // Inside hysteresis band (42m): ProxyBox stays ProxyBox
        assert_eq!(
            select_mesh_lod(42.0, MeshLodLevel::ProxyBox),
            MeshLodLevel::ProxyBox
        );
        // Drops below LOD_PROXY_TO_FULL_DIST_M (39m): returns to Full
        assert_eq!(
            select_mesh_lod(39.0, MeshLodLevel::ProxyBox),
            MeshLodLevel::Full
        );
        // Non-finite / negative distance fails safe to ProxyBox
        assert_eq!(
            select_mesh_lod(f32::NAN, MeshLodLevel::Full),
            MeshLodLevel::ProxyBox
        );
        assert_eq!(
            select_mesh_lod(-5.0, MeshLodLevel::Full),
            MeshLodLevel::ProxyBox
        );
    }
}
