//! Room-wide resident world-mesh budget tracker and distance-based LOD selector (S16).

/// S16: Per-entity vertex ceiling admitted to GPU world mesh cache (over -> fallback box).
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
