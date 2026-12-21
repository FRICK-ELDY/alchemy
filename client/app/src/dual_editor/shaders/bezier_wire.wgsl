// Non-coplanar 3D cubic Bezier wire ribbons (s-913).
// 1 instance = 16 segments * 6 vertices = 96 vertices, camera-billboarded in 3D.
// Output: premultiplied RGBA.

struct DualEditorFrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
}

struct GpuWireInstance {
    p0_width: vec4<f32>,
    p1_lane: vec4<f32>,
    p2_warn: vec4<f32>,
    p3_pad: vec4<f32>,
    color_rgba: u32,
    accent_rgba: u32,
    segments: u32,
    flags: u32,
}

@group(0) @binding(0) var<uniform> frame: DualEditorFrameUniforms;
@group(0) @binding(1) var<storage, read> wires: array<GpuWireInstance>;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) wire_t: f32,
    @location(1) across: f32,
    @location(2) @interpolate(flat) instance_idx: u32,
}

fn unpack_rgba(c: u32) -> vec4<f32> {
    let r = f32(c & 0xffu) / 255.0;
    let g = f32((c >> 8u) & 0xffu) / 255.0;
    let b = f32((c >> 16u) & 0xffu) / 255.0;
    let a = f32((c >> 24u) & 0xffu) / 255.0;
    return vec4<f32>(r, g, b, a);
}

fn to_premul(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb * c.a, c.a);
}

fn eval_cubic(p0: vec3<f32>, p1: vec3<f32>, p2: vec3<f32>, p3: vec3<f32>, t: f32) -> vec3<f32> {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    return p0 * (uu * u) + p1 * (3.0 * uu * t) + p2 * (3.0 * u * tt) + p3 * (tt * t);
}

fn eval_cubic_tangent(p0: vec3<f32>, p1: vec3<f32>, p2: vec3<f32>, p3: vec3<f32>, t: f32) -> vec3<f32> {
    let u = 1.0 - t;
    let d = (p1 - p0) * (3.0 * u * u)
        + (p2 - p1) * (6.0 * u * t)
        + (p3 - p2) * (3.0 * t * t);
    let len = length(d);
    if (len > 1e-5) {
        return d / len;
    }
    return vec3<f32>(1.0, 0.0, 0.0);
}

fn ribbon_side(pos: vec3<f32>, tangent: vec3<f32>, cam_pos: vec3<f32>) -> vec3<f32> {
    let to_cam = cam_pos - pos;
    let to_cam_len = length(to_cam);
    let view_dir = select(vec3<f32>(0.0, 0.0, 1.0), to_cam / to_cam_len, to_cam_len > 1e-5);
    let c = cross(tangent, view_dir);
    let clen = length(c);
    if (clen > 1e-4) {
        return c / clen;
    }
    let fallback = cross(tangent, vec3<f32>(0.0, 1.0, 0.0));
    let flen = length(fallback);
    if (flen > 1e-4) {
        return fallback / flen;
    }
    return vec3<f32>(1.0, 0.0, 0.0);
}

@vertex
fn vs_wire(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> VsOut {
    let wire = wires[iid];
    let segs = max(wire.segments, 1u);
    let seg_idx = min(vid / 6u, segs - 1u);
    let tri_v = vid % 6u;

    var seg_t_off = array<u32, 6>(0u, 1u, 1u, 0u, 1u, 0u);
    var side_signs = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);

    let t = f32(seg_idx + seg_t_off[tri_v]) / f32(segs);
    let side_sign = side_signs[tri_v];

    let p0 = wire.p0_width.xyz;
    let p1 = wire.p1_lane.xyz;
    let p2 = wire.p2_warn.xyz;
    let p3 = wire.p3_pad.xyz;
    let half_w = wire.p0_width.w;

    let pos = eval_cubic(p0, p1, p2, p3, t);
    let tangent = eval_cubic_tangent(p0, p1, p2, p3, t);
    let side = ribbon_side(pos, tangent, frame.camera_pos.xyz);
    let world = pos + side * (side_sign * half_w);

    var out: VsOut;
    out.clip_pos = frame.view_proj * vec4<f32>(world, 1.0);
    out.wire_t = t;
    out.across = side_sign;
    out.instance_idx = iid;
    return out;
}

@fragment
fn fs_wire(in: VsOut) -> @location(0) vec4<f32> {
    let wire = wires[in.instance_idx];
    let base_col = unpack_rgba(wire.color_rgba);
    let accent_col = unpack_rgba(wire.accent_rgba);

    let dist_edge = abs(in.across);
    let aa = max(fwidth(dist_edge), 0.04);
    let edge_alpha = 1.0 - smoothstep(1.0 - aa, 1.0, dist_edge);
    if (edge_alpha <= 0.001) {
        discard;
    }

    // Core highlight along ribbon center for 3D depth readability.
    let core = 1.0 - smoothstep(0.0, 0.55, dist_edge);
    var rgb = mix(base_col.rgb, accent_col.rgb, core * 0.45);
    var alpha = base_col.a * edge_alpha;

    // Impulse / Feedback lane: dashed high-contrast emphasis pattern.
    let is_impulse = (wire.flags & 1u) != 0u;
    if (is_impulse) {
        let phase = fract(in.wire_t * 10.0);
        let dash = 1.0 - smoothstep(0.62, 0.72, phase);
        rgb = mix(base_col.rgb * 0.45, accent_col.rgb, dash);
        alpha = alpha * mix(0.45, 1.0, dash);
    }

    // Warning flag: red-orange outer rim.
    let is_warn = (wire.flags & 4u) != 0u;
    if (is_warn) {
        let rim = smoothstep(0.45, 0.85, dist_edge);
        rgb = mix(rgb, vec3<f32>(1.0, 0.25, 0.15), rim * 0.85);
    }

    return to_premul(vec4<f32>(rgb, alpha));
}
