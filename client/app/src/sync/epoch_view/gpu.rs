//! GPU-packed Epoch rows, WGSL interpolate pipeline, storage buffers, and CPU lerp twin.

use std::collections::HashMap;

use alchemy_shared_sim::sim_arena::SimFace;
use alchemy_shared_sim::tape::{EpochSheet, WorldTransformf64};
use bytemuck::{Pod, Zeroable};

use super::display::row_is_live;

/// GPU-side packed transform (f32) for storage-buffer interpolate — no CPU readback.
///
/// `teleport != 0` → skip Prev→Curr lerp (x00eb; sheet [`WorldTransformf64::FLAG_TELEPORT`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct GpuEpochRow {
    pub pos: [f32; 3],
    /// Non-zero: snap to Curr (maps `FLAG_TELEPORT`). Cleared on interpolate out.
    pub teleport: f32,
    pub rot: [f32; 4],
    pub scale: [f32; 3],
    pub row_id: u32,
}

impl GpuEpochRow {
    pub fn from_world(row_id: u32, xf: &WorldTransformf64) -> Self {
        Self {
            pos: [
                xf.position[0] as f32,
                xf.position[1] as f32,
                xf.position[2] as f32,
            ],
            teleport: if xf.is_teleport() { 1.0 } else { 0.0 },
            rot: xf.rotation,
            scale: xf.scale,
            row_id,
        }
    }

    /// Pack one row from a [`SimFace`] (2-tier `f64` cell origin + `f32` local + `STATE_TELEPORT_THIS_TICK` · s-1122).
    pub fn from_sim_face(row_id: u32, face: &SimFace) -> Self {
        let pos = face.world_pos_f64(row_id);
        Self {
            pos: [pos[0] as f32, pos[1] as f32, pos[2] as f32],
            teleport: if face.is_teleport(row_id) { 1.0 } else { 0.0 },
            rot: face.rot(row_id),
            scale: face.scale(row_id),
            row_id,
        }
    }
}

/// WGSL: appearance-only Prev/Curr lerp. Never writes back to CPU.
pub const INTERPOLATE_WGSL: &str = r#"
struct EpochRow {
    pos: vec3<f32>,
    teleport: f32,
    rot: vec4<f32>,
    scale: vec3<f32>,
    row_id: u32,
};

struct Params {
    alpha: f32,
    row_count: u32,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<storage, read> prev_rows: array<EpochRow>;
@group(0) @binding(1) var<storage, read> curr_rows: array<EpochRow>;
@group(0) @binding(2) var<storage, read_write> out_rows: array<EpochRow>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(64)
fn interpolate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= params.row_count) { return; }
    let a = params.alpha;
    let p = prev_rows[i];
    let c = curr_rows[i];
    var o: EpochRow;
    o.row_id = c.row_id;
    o.teleport = 0.0;
    // x00eb: Curr teleport → snap to Curr (Ring3 Published face; skip Lerp/Slerp).
    if (c.teleport != 0.0) {
        o.pos = c.pos;
        o.rot = c.rot;
        o.scale = c.scale;
        out_rows[i] = o;
        return;
    }
    o.pos = mix(p.pos, c.pos, a);
    // Hemisphere-aware nlerp: flip prev quat if dot < 0 so we take the short arc.
    var pr = p.rot;
    if (dot(pr, c.rot) < 0.0) {
        pr = -pr;
    }
    o.rot = normalize(mix(pr, c.rot, a));
    // Match CPU twin [`lerp_gpu_rows`]: near-zero scale → identity before consumers.
    var sc = mix(p.scale, c.scale, a);
    if (dot(sc, sc) < 1e-12) {
        sc = vec3<f32>(1.0, 1.0, 1.0);
    }
    o.scale = sc;
    out_rows[i] = o;
}
"#;

/// Sentinel pack index: vertex shader uses `model_override` instead of `epoch_out`.
pub const PACK_INDEX_MODEL_OVERRIDE: u32 = u32::MAX;

/// Populate `out` in place with the sorted `row_id` list shared by Prev/Curr packs (S17).
///
/// Reuses `out`'s allocation (no `BTreeSet` heap churn). Tombstoned rows are dropped.
pub fn aligned_row_ids_into(
    prev: &EpochSheet,
    curr: &EpochSheet,
    dirty_only: bool,
    out: &mut Vec<u32>,
) {
    out.clear();
    if dirty_only {
        out.extend(prev.iter_dirty_rows().filter(|&r| row_is_live(curr, r)));
        out.extend(curr.iter_dirty_rows().filter(|&r| row_is_live(curr, r)));
    } else {
        out.extend(prev.iter_active_rows().filter(|&r| row_is_live(curr, r)));
        out.extend(curr.iter_active_rows().filter(|&r| row_is_live(curr, r)));
    }
    out.sort_unstable();
    out.dedup();
}

/// Sorted `row_id` list shared by Prev/Curr packs so GPU index `i` is the same entity.
///
/// `dirty_only`: union of both sheets' dirty bits (still one aligned id list).
/// Tombstoned rows are dropped. **Draw path (x0091) uses full active** (`dirty_only=false`).
pub fn aligned_row_ids(prev: &EpochSheet, curr: &EpochSheet, dirty_only: bool) -> Vec<u32> {
    let mut ids = Vec::new();
    aligned_row_ids_into(prev, curr, dirty_only, &mut ids);
    ids
}

/// Pack Prev/Curr faces in place into `prev_rows` / `curr_rows` (reusing allocations · S17).
pub fn pack_aligned_gpu_faces_into(
    prev: &EpochSheet,
    curr: &EpochSheet,
    row_ids: &[u32],
    prev_rows: &mut Vec<GpuEpochRow>,
    curr_rows: &mut Vec<GpuEpochRow>,
) {
    prev_rows.clear();
    curr_rows.clear();
    for &row in row_ids {
        if !row_is_live(curr, row) {
            continue;
        }
        let ci = row as usize;
        let cxf = curr.world_transforms[ci];
        let curr_gen = curr.generation(row);
        let prev_usable = row_is_live(prev, row)
            && prev.generation(row) == curr_gen
            && (row as usize) < prev.world_transforms.len();
        let pxf = if prev_usable {
            prev.world_transforms[row as usize]
        } else {
            // Spawn / freelist reuse / tomb→live: hold at Curr (α-lerp no-op).
            cxf
        };
        prev_rows.push(GpuEpochRow::from_world(row, &pxf));
        curr_rows.push(GpuEpochRow::from_world(row, &cxf));
    }
}

/// Pack Prev/Curr GPU rows directly from [`SimArena`] `SimFace`s when available (s-1122).
///
/// Falls back to `EpochSheet` only for tests/callers that construct an `EpochSnapshotPair`
/// directly without driving `ArenaSnapshotPair` (i.e. `curr_face.slot_count() == 0`).
pub fn pack_aligned_gpu_faces_from_arena_into(
    prev_sheet: &EpochSheet,
    curr_sheet: &EpochSheet,
    prev_face: &SimFace,
    curr_face: &SimFace,
    row_ids: &[u32],
    prev_rows: &mut Vec<GpuEpochRow>,
    curr_rows: &mut Vec<GpuEpochRow>,
) {
    if curr_face.slot_count() == 0 {
        pack_aligned_gpu_faces_into(prev_sheet, curr_sheet, row_ids, prev_rows, curr_rows);
        return;
    }
    prev_rows.clear();
    curr_rows.clear();
    for &row in row_ids {
        if !row_is_live(curr_sheet, row) || (row as usize) >= curr_face.slot_count() {
            continue;
        }
        let curr_row = GpuEpochRow::from_sim_face(row, curr_face);
        let curr_gen = curr_sheet.generation(row);
        let prev_usable = row_is_live(prev_sheet, row)
            && prev_sheet.generation(row) == curr_gen
            && (row as usize) < prev_face.slot_count();
        let prev_row = if prev_usable {
            GpuEpochRow::from_sim_face(row, prev_face)
        } else {
            curr_row
        };
        prev_rows.push(prev_row);
        curr_rows.push(curr_row);
    }
}

/// Pack Prev/Curr faces with identical `row_id` order (index-aligned for WGSL mix).
/// Skips ids that are TOMBSTONE on Curr.
///
/// ABA / freelist reuse: if Prev is missing, TOMBSTONE, or generation ≠ Curr,
/// Prev sample is copied from Curr (no ghost→new entity lerp). Matches x008e
/// Prev/Curr ABA contract.
pub fn pack_aligned_gpu_faces(
    prev: &EpochSheet,
    curr: &EpochSheet,
    row_ids: &[u32],
) -> (Vec<GpuEpochRow>, Vec<GpuEpochRow>) {
    let mut prev_rows = Vec::with_capacity(row_ids.len());
    let mut curr_rows = Vec::with_capacity(row_ids.len());
    pack_aligned_gpu_faces_into(prev, curr, row_ids, &mut prev_rows, &mut curr_rows);
    (prev_rows, curr_rows)
}

/// Single-sheet pack (debug / non-lerp). Prefer [`pack_aligned_gpu_faces`] for interpolate.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "unit-tested API; SceneGpu uses aligned faces")
)]
pub fn pack_gpu_rows(sheet: &EpochSheet, dirty_only: bool) -> Vec<GpuEpochRow> {
    let ids = aligned_row_ids(sheet, sheet, dirty_only);
    let (rows, _) = pack_aligned_gpu_faces(sheet, sheet, &ids);
    rows
}

/// Fill `out` in place (reuse allocation) from **packed** Curr face + `owner_scope`.
///
/// Pass rows from [`pack_aligned_gpu_faces`] only — raw `row_ids` that still contain
/// non-live entries would desync indices if enumerated directly.
pub fn fill_entity_pack_index(
    out: &mut HashMap<u32, u32>,
    curr: &EpochSheet,
    packed: &[GpuEpochRow],
) {
    out.clear();
    for (i, row) in packed.iter().enumerate() {
        let idx = row.row_id as usize;
        if let Some(&entity_id) = curr.owner_scope.get(idx) {
            out.insert(entity_id, i as u32);
        }
    }
}

/// CPU twin of [`INTERPOLATE_WGSL`] (hemisphere-aware nlerp). No GPU readback.
///
/// Curr `teleport != 0` → snap to Curr (x00eb; skip ghosting across Spawn/Reparent/warp).
pub fn lerp_gpu_rows(prev: &GpuEpochRow, curr: &GpuEpochRow, alpha: f32) -> GpuEpochRow {
    if curr.teleport != 0.0 {
        return GpuEpochRow {
            pos: curr.pos,
            teleport: 0.0,
            rot: curr.rot,
            scale: curr.scale,
            row_id: curr.row_id,
        };
    }
    let a = alpha.clamp(0.0, 1.0);
    let mut pr = prev.rot;
    let cr = curr.rot;
    let dot = pr[0] * cr[0] + pr[1] * cr[1] + pr[2] * cr[2] + pr[3] * cr[3];
    if dot < 0.0 {
        pr = [-pr[0], -pr[1], -pr[2], -pr[3]];
    }
    let mut rot = [
        pr[0] + (cr[0] - pr[0]) * a,
        pr[1] + (cr[1] - pr[1]) * a,
        pr[2] + (cr[2] - pr[2]) * a,
        pr[3] + (cr[3] - pr[3]) * a,
    ];
    let len = (rot[0] * rot[0] + rot[1] * rot[1] + rot[2] * rot[2] + rot[3] * rot[3]).sqrt();
    if len > 1e-12 {
        rot = [rot[0] / len, rot[1] / len, rot[2] / len, rot[3] / len];
    } else {
        rot = [0.0, 0.0, 0.0, 1.0];
    }
    let mut scale = [
        prev.scale[0] + (curr.scale[0] - prev.scale[0]) * a,
        prev.scale[1] + (curr.scale[1] - prev.scale[1]) * a,
        prev.scale[2] + (curr.scale[2] - prev.scale[2]) * a,
    ];
    if scale[0] * scale[0] + scale[1] * scale[1] + scale[2] * scale[2] < 1e-12 {
        scale = [1.0, 1.0, 1.0];
    }
    GpuEpochRow {
        pos: [
            prev.pos[0] + (curr.pos[0] - prev.pos[0]) * a,
            prev.pos[1] + (curr.pos[1] - prev.pos[1]) * a,
            prev.pos[2] + (curr.pos[2] - prev.pos[2]) * a,
        ],
        teleport: 0.0,
        rot,
        scale,
        row_id: curr.row_id,
    }
}

/// Create / rewrite storage buffers for Prev/Curr/Out (appearance path only).
pub struct EpochGpuBuffers {
    pub prev: wgpu::Buffer,
    pub curr: wgpu::Buffer,
    pub out: wgpu::Buffer,
    pub params: wgpu::Buffer,
    pub capacity: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InterpParams {
    alpha: f32,
    row_count: u32,
    _pad: [f32; 2],
}

impl EpochGpuBuffers {
    pub fn new(device: &wgpu::Device, capacity: u32) -> Self {
        let size = (capacity as u64) * std::mem::size_of::<GpuEpochRow>() as u64;
        let storage = |label: &str, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(std::mem::size_of::<GpuEpochRow>() as u64),
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            prev: storage(
                "epoch_prev",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            curr: storage(
                "epoch_curr",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            // STORAGE: compute write + vertex read (x0091). VERTEX kept for future MDI.
            out: storage(
                "epoch_out",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
            ),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("epoch_interp_params"),
                size: std::mem::size_of::<InterpParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            capacity,
        }
    }

    /// Upload index-aligned Prev/Curr packs from [`pack_aligned_gpu_faces`]. No readback.
    ///
    /// Panics in debug if `prev.len() != curr.len()` (mismatched row correspondence).
    pub fn upload_faces(
        &self,
        queue: &wgpu::Queue,
        prev: &[GpuEpochRow],
        curr: &[GpuEpochRow],
        alpha: f32,
    ) {
        debug_assert_eq!(
            prev.len(),
            curr.len(),
            "Prev/Curr GPU packs must share the same aligned row_id list"
        );
        debug_assert!(
            prev.iter()
                .zip(curr.iter())
                .all(|(p, c)| p.row_id == c.row_id),
            "Prev/Curr GPU packs must match row_id at each index"
        );
        let n = prev.len().min(self.capacity as usize) as u32;
        if n > 0 {
            let end = n as usize;
            queue.write_buffer(&self.prev, 0, bytemuck::cast_slice(&prev[..end]));
            queue.write_buffer(&self.curr, 0, bytemuck::cast_slice(&curr[..end]));
        }
        let params = InterpParams {
            alpha: alpha.clamp(0.0, 1.0),
            row_count: n,
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
    }
}

/// Build compute pipeline for [`INTERPOLATE_WGSL`].
pub fn create_interpolate_pipeline(
    device: &wgpu::Device,
) -> (wgpu::ComputePipeline, wgpu::BindGroupLayout) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("epoch_interpolate"),
        source: wgpu::ShaderSource::Wgsl(INTERPOLATE_WGSL.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("epoch_interp_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("epoch_interp_pl"),
        bind_group_layouts: &[&layout],
        push_constant_ranges: &[],
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("epoch_interpolate_pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("interpolate"),
        compilation_options: Default::default(),
        cache: None,
    });
    (pipeline, layout)
}

pub fn make_interp_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: &EpochGpuBuffers,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("epoch_interp_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffers.prev.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: buffers.curr.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: buffers.out.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: buffers.params.as_entire_binding(),
            },
        ],
    })
}
