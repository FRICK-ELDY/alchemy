// SimArena SimFace interpolate compute kernel (s-1122).
// Layout matches crate::sync::epoch_view::GpuEpochRow (packed from SimFace).

struct SimFaceRow {
    pos: vec3<f32>,
    teleport: f32,
    rot: vec4<f32>,
    scale: vec3<f32>,
    row_id: u32,
};

struct InterpUniforms {
    /// SimFace cell origin - Camera cell origin (CPU f64 subtract -> f32).
    cell_rel_offset: vec3<f32>,
    interp_alpha: f32,
    entity_count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<storage, read> state_prev: array<SimFaceRow>;
@group(0) @binding(1) var<storage, read> state_curr: array<SimFaceRow>;
@group(0) @binding(2) var<storage, read_write> out_matrices: array<mat4x4<f32>>;
@group(0) @binding(3) var<uniform> uniforms: InterpUniforms;

fn safe_normalize_quat(q: vec4<f32>) -> vec4<f32> {
    let len_sq = dot(q, q);
    if (len_sq < 1e-12) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return q * inverseSqrt(len_sq);
}

fn trs_to_mat4(pos: vec3<f32>, q: vec4<f32>, sc: vec3<f32>) -> mat4x4<f32> {
    let x2 = q.x + q.x;
    let y2 = q.y + q.y;
    let z2 = q.z + q.z;
    let xx = q.x * x2;
    let xy = q.x * y2;
    let xz = q.x * z2;
    let yy = q.y * y2;
    let yz = q.y * z2;
    let zz = q.z * z2;
    let wx = q.w * x2;
    let wy = q.w * y2;
    let wz = q.w * z2;

    return mat4x4<f32>(
        vec4<f32>((1.0 - (yy + zz)) * sc.x, (xy + wz) * sc.x, (xz - wy) * sc.x, 0.0),
        vec4<f32>((xy - wz) * sc.y, (1.0 - (xx + zz)) * sc.y, (yz + wx) * sc.y, 0.0),
        vec4<f32>((xz + wy) * sc.z, (yz - wx) * sc.z, (1.0 - (xx + yy)) * sc.z, 0.0),
        vec4<f32>(pos.x, pos.y, pos.z, 1.0)
    );
}

@compute @workgroup_size(64)
fn cs_interpolate_entities(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= uniforms.entity_count) {
        return;
    }

    let p = state_prev[idx];
    let c = state_curr[idx];

    // STATE_TELEPORT_THIS_TICK contract: snap directly to Curr without lerp/slerp.
    if (c.teleport != 0.0) {
        var sc = c.scale;
        if (dot(sc, sc) < 1e-12) {
            sc = vec3<f32>(1.0, 1.0, 1.0);
        }
        out_matrices[idx] = trs_to_mat4(
            c.pos + uniforms.cell_rel_offset,
            safe_normalize_quat(c.rot),
            sc,
        );
        return;
    }

    let alpha = clamp(uniforms.interp_alpha, 0.0, 1.0);
    let camera_rel_pos = mix(p.pos, c.pos, alpha) + uniforms.cell_rel_offset;

    var q1 = c.rot;
    if (dot(p.rot, q1) < 0.0) {
        q1 = -q1;
    }
    let rot = safe_normalize_quat(mix(p.rot, q1, alpha));

    var sc = mix(p.scale, c.scale, alpha);
    if (dot(sc, sc) < 1e-12) {
        sc = vec3<f32>(1.0, 1.0, 1.0);
    }

    out_matrices[idx] = trs_to_mat4(camera_rel_pos, rot, sc);
}
