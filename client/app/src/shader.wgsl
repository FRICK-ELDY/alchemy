// SceneGpu world pass (x0091): mesh/box TRS from epoch_out storage when pack_index
// is valid; floor / fallback use model_override. No GPU→CPU readback.

struct EpochRow {
    pos: vec3<f32>,
    // Layout twin of GpuEpochRow.teleport (vertex path ignores the value).
    teleport: f32,
    rot: vec4<f32>,
    scale: vec3<f32>,
    row_id: u32,
}

struct Uniforms {
    view_proj: mat4x4<f32>,
    // Linear RGB + alpha (converted from sRGB on CPU in `Uniforms::with_*`).
    color: vec4<f32>,
    scale_mul: vec3<f32>,
    // 0xFFFFFFFFu → use model_override (floor / pre-epoch fallback).
    pack_index: u32,
    extra_rot: vec4<f32>,
    model_override: mat4x4<f32>,
    // x = draw opacity 0..1 (screen-door dither below; no alpha blending in this pipeline).
    // y = 1.0 when shader must encode Linear→sRGB (non-sRGB target), 0.0 for hardware sRGB target.
    opacity: vec4<f32>,
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> epoch_out: array<EpochRow>;
@group(1) @binding(0) var base_color_tex: texture_2d<f32>;
@group(1) @binding(1) var base_color_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv0: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv0: vec2<f32>,
}

// Scale-normalized cofactor matrix of upper-left 3x3 so normals stay perpendicular under
// non-uniform scale and survive tiny scales (e.g. mm→m). Under reflection (det < 0), the
// cofactor sign flips along with triangle winding, so `fs_main`'s `is_front` flip restores
// the outward normal consistently.
fn normal_matrix_3x3(m: mat4x4<f32>) -> mat3x3<f32> {
    let raw0 = m[0].xyz;
    let raw1 = m[1].xyz;
    let raw2 = m[2].xyz;
    let max_len2 = max(dot(raw0, raw0), max(dot(raw1, raw1), dot(raw2, raw2)));
    if (max_len2 < 1e-24) {
        return mat3x3<f32>(
            vec3<f32>(1.0, 0.0, 0.0),
            vec3<f32>(0.0, 1.0, 0.0),
            vec3<f32>(0.0, 0.0, 1.0),
        );
    }
    let inv_scale = inverseSqrt(max_len2);
    let c0 = raw0 * inv_scale;
    let c1 = raw1 * inv_scale;
    let c2 = raw2 * inv_scale;
    return mat3x3<f32>(cross(c1, c2), cross(c2, c0), cross(c0, c1));
}

fn safe_normalize(v: vec3<f32>) -> vec3<f32> {
    let len2 = dot(v, v);
    if (len2 < 1e-12) {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    return v * inverseSqrt(len2);
}

fn quat_to_mat3(q: vec4<f32>) -> mat3x3<f32> {
    // glam/xyzw; tolerate near-zero as identity.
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
    let sx = scale.x;
    let sy = scale.y;
    let sz = scale.z;
    return mat4x4<f32>(
        vec4<f32>(r[0] * sx, 0.0),
        vec4<f32>(r[1] * sy, 0.0),
        vec4<f32>(r[2] * sz, 0.0),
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

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    var model: mat4x4<f32>;
    if (uniforms.pack_index == 0xffffffffu) {
        model = uniforms.model_override;
    } else {
        let row = epoch_out[uniforms.pack_index];
        // Mirror / EntityPose treat near-zero scale as identity, then apply scale_mul.
        var scale = row.scale;
        if (dot(scale, scale) < 1e-12) {
            scale = vec3<f32>(1.0, 1.0, 1.0);
        }
        scale = scale * uniforms.scale_mul;
        let rot = quat_mul(row.rot, uniforms.extra_rot);
        model = trs_model(row.pos, rot, scale);
    }
    out.clip_position = uniforms.view_proj * model * vec4<f32>(in.position, 1.0);
    let n_mat = normal_matrix_3x3(model);
    out.world_normal = safe_normalize(n_mat * in.normal);
    out.uv0 = in.uv0;
    return out;
}

// 4x4 Bayer thresholds in (0,1): a pixel survives when opacity exceeds its threshold, so the
// fraction of surviving pixels tracks `opacity` and 1.0 keeps every pixel.
fn bayer4(p: vec2<u32>) -> f32 {
    let x = p.x & 3u;
    let y = p.y & 3u;
    var m = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    return (m[y * 4u + x] + 0.5) / 16.0;
}

// Pre-normalized fixed directional light (normalize(0.45, 0.85, 0.35)) for R0-1 placeholder
// shading (replaced by FrameLights in R1).
const PLACEHOLDER_LIGHT_DIR: vec3<f32> = vec3<f32>(0.439679, 0.830504, 0.341972);

// IEC 61966-2-1 Linear → sRGB (clamped to [0, 1]).
fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_channel(rgb.r),
        linear_to_srgb_channel(rgb.g),
        linear_to_srgb_channel(rgb.b),
    );
}

// Narkowicz 2015 ACES Filmic tone mapping (Linear HDR → Linear [0, 1]).
fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let v = max(x, vec3<f32>(0.0));
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((v * (a * v + b)) / (v * (c * v + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    // Sample in uniform control flow BEFORE non-uniform screen-door discard (WGSL uniformity rule).
    // BaseColor texture is Rgba8UnormSrgb (hardware-decoded to Linear); uniforms.color is Linear.
    let tex_linear = textureSample(base_color_tex, base_color_sampler, in.uv0).rgb;

    let opacity = uniforms.opacity.x;
    if (opacity < 1.0) {
        let p = vec2<u32>(u32(in.clip_position.x), u32(in.clip_position.y));
        if (opacity <= bayer4(p)) {
            discard;
        }
    }
    let base_linear = uniforms.color.rgb * tex_linear;

    // R0-1/R0-2 placeholder lighting in Linear space (replaced by FrameLights in R1).
    let n_raw = safe_normalize(in.world_normal);
    let n = select(-n_raw, n_raw, is_front);
    let ndotl = max(dot(n, PLACEHOLDER_LIGHT_DIR), 0.0);
    let hemi = 0.5 * n.y + 0.5;
    let ambient = mix(0.18, 0.35, hemi);
    let hdr_linear = base_linear * (ambient + 1.15 * ndotl);

    // Linear HDR → ACES Filmic ToneMap → sRGB (only when render target is non-sRGB).
    var out_rgb = aces_tonemap(hdr_linear);
    if (uniforms.opacity.y > 0.5) {
        out_rgb = linear_to_srgb(out_rgb);
    }
    return vec4<f32>(out_rgb, uniforms.color.a);
}
