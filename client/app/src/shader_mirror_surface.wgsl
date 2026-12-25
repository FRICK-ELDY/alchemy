// Planar mirror quad surface shader (Phase 1):
// Samples the offscreen reflection RTT via projective screen-space coordinates.
// The RTT shares the active swapchain/surface format and has already been tone-mapped
// (and sRGB-encoded when non-sRGB target), so reflected texels are emitted as-is without
// double tone-mapping or double gamma encoding.

struct EpochRow {
    pos: vec3<f32>,
    teleport: f32,
    rot: vec4<f32>,
    scale: vec3<f32>,
    row_id: u32,
}

struct Uniforms {
    view_proj: mat4x4<f32>,
    color: vec4<f32>,
    scale_mul: vec3<f32>,
    pack_index: u32,
    extra_rot: vec4<f32>,
    model_override: mat4x4<f32>,
    opacity: vec4<f32>,
    camera_pos: vec4<f32>,
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> epoch_out: array<EpochRow>;
@group(1) @binding(0) var mirror_tex: texture_2d<f32>;
@group(1) @binding(1) var mirror_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv0: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) proj_clip: vec4<f32>,
    @location(1) uv0: vec2<f32>,
}

fn quat_to_mat3(q: vec4<f32>) -> mat3x3<f32> {
    let len2 = dot(q, q);
    if (len2 < 1e-12) {
        return mat3x3<f32>(
            vec3<f32>(1.0, 0.0, 0.0),
            vec3<f32>(0.0, 1.0, 0.0),
            vec3<f32>(0.0, 0.0, 1.0),
        );
    }
    let n = q * inverseSqrt(len2);
    let x = n.x;
    let y = n.y;
    let z = n.z;
    let w = n.w;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    return mat3x3<f32>(
        vec3<f32>(1.0 - (yy + zz), xy + wz, xz - wy),
        vec3<f32>(xy - wz, 1.0 - (xx + zz), yz + wx),
        vec3<f32>(xz + wy, yz - wx, 1.0 - (xx + yy)),
    );
}

fn trs_model(pos: vec3<f32>, rot: vec4<f32>, scale: vec3<f32>) -> mat4x4<f32> {
    let r = quat_to_mat3(rot);
    return mat4x4<f32>(
        vec4<f32>(r[0] * scale.x, 0.0),
        vec4<f32>(r[1] * scale.y, 0.0),
        vec4<f32>(r[2] * scale.z, 0.0),
        vec4<f32>(pos, 1.0),
    );
}

fn quat_mul(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    );
}

fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_channel(c.r),
        linear_to_srgb_channel(c.g),
        linear_to_srgb_channel(c.b),
    );
}

@vertex
fn vs_main(v: VertexInput) -> VertexOutput {
    var model: mat4x4<f32>;
    if (uniforms.pack_index != 0xFFFFFFFFu && uniforms.pack_index < arrayLength(&epoch_out)) {
        let row = epoch_out[uniforms.pack_index];
        let rot = quat_mul(row.rot, uniforms.extra_rot);
        let row_scale = select(row.scale, vec3<f32>(1.0), dot(row.scale, row.scale) < 1e-12);
        model = trs_model(row.pos, rot, row_scale * uniforms.scale_mul);
    } else {
        model = uniforms.model_override;
    }
    let world_pos = (model * vec4<f32>(v.position, 1.0)).xyz;
    let clip = uniforms.view_proj * vec4<f32>(world_pos, 1.0);

    var out: VertexOutput;
    out.clip_position = clip;
    out.proj_clip = clip;
    out.uv0 = v.uv0;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Pipeline uses `cull_mode: Some(Face::Back)` and `select_active_mirror` only activates
    // front-facing mirrors (back views fall back to the regular `QuadMesh` material pass).
    // Sample in uniform control flow before branching on the metallic border.
    let inv_w = 1.0 / max(in.proj_clip.w, 1e-5);
    let ndc = in.proj_clip.xy * inv_w;
    let uv = clamp(
        vec2<f32>(ndc.x * 0.5 + 0.5, -ndc.y * 0.5 + 0.5),
        vec2<f32>(0.001, 0.001),
        vec2<f32>(0.999, 0.999),
    );
    let reflected = textureSample(mirror_tex, mirror_sampler, uv).rgb;

    // Subtle metallic border on the quad edge.
    let border = 0.018;
    let is_border =
        in.uv0.x < border || in.uv0.x > (1.0 - border) ||
        in.uv0.y < border || in.uv0.y > (1.0 - border);

    if (is_border) {
        var frame_rgb = vec3<f32>(0.16, 0.18, 0.22);
        if (uniforms.opacity.y > 0.5) {
            frame_rgb = linear_to_srgb(frame_rgb);
        }
        return vec4<f32>(frame_rgb, 1.0);
    }

    return vec4<f32>(reflected, 1.0);
}
