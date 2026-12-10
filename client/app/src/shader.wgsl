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

struct WorldLightsUniform {
    ambient_sky: vec4<f32>,
    ambient_equator: vec4<f32>,
    ambient_ground: vec4<f32>,
    dir_direction: vec4<f32>,
    dir_color_intensity: vec4<f32>,
    // x = ambient_mode (0=Flat, 1=Hemisphere), y = punctual_count.
    params: vec4<u32>,
}

struct PunctualLight {
    // xyz = world position, w = range (> 0).
    pos_range: vec4<f32>,
    // xyz = Linear RGB color, w = intensity (>= 0).
    color_intensity: vec4<f32>,
    // xyz = unit spot emit direction, w = cos(inner_cone).
    dir_inner_cos: vec4<f32>,
    // x = kind (0=Point, 1=Spot), y = cos(outer_cone), z = shadow_index (-1=none).
    params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> epoch_out: array<EpochRow>;
@group(1) @binding(0) var base_color_tex: texture_2d<f32>;
@group(1) @binding(1) var base_color_sampler: sampler;
@group(2) @binding(0) var<uniform> world_lights: WorldLightsUniform;
@group(2) @binding(1) var<storage, read> punctual_lights: array<PunctualLight>;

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
    @location(2) world_pos: vec3<f32>,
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
    let world_p = model * vec4<f32>(in.position, 1.0);
    out.clip_position = uniforms.view_proj * world_p;
    out.world_pos = world_p.xyz;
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

// Evaluate FrameLights ambient (Flat or 3-stop Hemisphere) in Linear space.
fn eval_ambient_linear(n: vec3<f32>) -> vec3<f32> {
    if (world_lights.params.x == 0u) {
        return world_lights.ambient_sky.rgb;
    }
    let up = clamp(n.y, -1.0, 1.0);
    if (up >= 0.0) {
        return mix(world_lights.ambient_equator.rgb, world_lights.ambient_sky.rgb, up);
    }
    return mix(world_lights.ambient_equator.rgb, world_lights.ambient_ground.rgb, -up);
}

// Smooth range-windowed inverse-square attenuation (glTF KHR_lights_punctual style).
fn punctual_attenuation(dist: f32, range: f32) -> f32 {
    let r = max(range, 1e-3);
    let ratio = dist / r;
    let ratio2 = ratio * ratio;
    let window = max(1.0 - ratio2 * ratio2, 0.0);
    return (window * window) / max(dist * dist, 1e-4);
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

    // R1-1 FrameLights evaluation in Linear space (Diffuse Lambert; PBS in R1-2, Toon in R1-3).
    let n_raw = safe_normalize(in.world_normal);
    let n = select(-n_raw, n_raw, is_front);

    var irradiance = eval_ambient_linear(n);

    // Primary Directional light.
    let dir_l = safe_normalize(world_lights.dir_direction.xyz);
    let dir_ndotl = max(dot(n, dir_l), 0.0);
    irradiance = irradiance + world_lights.dir_color_intensity.rgb * (world_lights.dir_color_intensity.w * dir_ndotl);

    // Local Punctual lights (Point / Spot).
    let light_count = min(world_lights.params.y, arrayLength(&punctual_lights));
    for (var i = 0u; i < light_count; i = i + 1u) {
        let light = punctual_lights[i];
        let to_light = light.pos_range.xyz - in.world_pos;
        let dist2 = dot(to_light, to_light);
        let range = light.pos_range.w;
        if (dist2 >= range * range) {
            continue;
        }
        let dist = sqrt(max(dist2, 1e-8));
        let l = to_light / dist;
        let ndotl = max(dot(n, l), 0.0);
        if (ndotl <= 0.0) {
            continue;
        }
        var atten = punctual_attenuation(dist, range);
        if (light.params.x >= 0.5) {
            // Spot cone angular attenuation.
            let spot_dir = safe_normalize(light.dir_inner_cos.xyz);
            let cos_angle = dot(-l, spot_dir);
            let inner_cos = light.dir_inner_cos.w;
            let outer_cos = light.params.y;
            let denom = max(inner_cos - outer_cos, 1e-4);
            let cone = clamp((cos_angle - outer_cos) / denom, 0.0, 1.0);
            atten = atten * cone * cone;
        }
        irradiance = irradiance + light.color_intensity.rgb * (light.color_intensity.w * ndotl * atten);
    }

    let hdr_linear = base_linear * irradiance;

    // Linear HDR → ACES Filmic ToneMap → sRGB (only when render target is non-sRGB).
    var out_rgb = aces_tonemap(hdr_linear);
    if (uniforms.opacity.y > 0.5) {
        out_rgb = linear_to_srgb(out_rgb);
    }
    return vec4<f32>(out_rgb, uniforms.color.a);
}
