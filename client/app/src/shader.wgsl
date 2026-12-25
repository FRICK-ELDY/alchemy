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
    // xyz = world-space camera position for specular view vector V.
    camera_pos: vec4<f32>,
}

struct MaterialPbsUniform {
    base_color_factor: vec4<f32>,
    emissive_factor: vec4<f32>,
    // x = metallic [0, 1], y = roughness [0.04, 1], z = ao [0, 1],
    // w = normal_scale (reserved in R1-2 for future normal-map pass).
    pbr_params: vec4<f32>,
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
@group(1) @binding(2) var<uniform> material_pbs: MaterialPbsUniform;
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
    // Clamp to f16 max so `v * (a * v + b)` never overflows to `Inf / Inf = NaN`.
    let v = clamp(x, vec3<f32>(0.0), vec3<f32>(65504.0));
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

const PI: f32 = 3.14159265359;

struct SurfacePbr {
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    ao: f32,
    emissive: vec3<f32>,
}

// Trowbridge-Reitz GGX normal distribution function.
fn distribution_ggx(ndoth: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let ndoth2 = ndoth * ndoth;
    let denom = ndoth2 * (a2 - 1.0) + 1.0;
    // Lower bound 1e-12 preserves peak at MIN_ROUGHNESS=0.04 (PI * a^4 ≈ 2.06e-11) without /0.
    return a2 / max(PI * denom * denom, 1e-12);
}

// Schlick-GGX single-direction geometry obstruction term.
fn geometry_schlick_ggx(ndotx: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) / 8.0;
    return ndotx / max(ndotx * (1.0 - k) + k, 1e-6);
}

// Smith's method combining view and light geometry terms.
fn geometry_smith_ggx(ndotv: f32, ndotl: f32, roughness: f32) -> f32 {
    return geometry_schlick_ggx(ndotv, roughness) * geometry_schlick_ggx(ndotl, roughness);
}

// Schlick Fresnel approximation.
fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let m = clamp(1.0 - cos_theta, 0.0, 1.0);
    let m2 = m * m;
    return f0 + (vec3<f32>(1.0) - f0) * (m2 * m2 * m);
}

// Cook-Torrance GGX specular + Lambertian diffuse contribution for one direct light.
fn eval_pbr_direct(
    surface: SurfacePbr,
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    radiance: vec3<f32>,
) -> vec3<f32> {
    let ndotl = max(dot(n, l), 0.0);
    if (ndotl <= 0.0) {
        return vec3<f32>(0.0);
    }
    let ndotv = max(dot(n, v), 1e-4);
    let f0 = mix(vec3<f32>(0.04), surface.base_color, surface.metallic);
    let half_unnorm = v + l;
    let half_len2 = dot(half_unnorm, half_unnorm);
    if (half_len2 < 1e-12) {
        // Grazing opposite view/light: skip specular so we don't fabricate a +Y half-vector.
        let diffuse = (1.0 - surface.metallic) * surface.base_color / PI;
        return diffuse * radiance * ndotl;
    }
    let h = half_unnorm * inverseSqrt(half_len2);
    let ndoth = max(dot(n, h), 0.0);
    let hdotv = max(dot(h, v), 0.0);

    let d = distribution_ggx(ndoth, surface.roughness);
    let g = geometry_smith_ggx(ndotv, ndotl, surface.roughness);
    let f = fresnel_schlick(hdotv, f0);

    let specular = (d * g * f) / max(4.0 * ndotv * ndotl, 1e-5);
    let k_d = (vec3<f32>(1.0) - f) * (1.0 - surface.metallic);
    let diffuse = k_d * surface.base_color / PI;

    return (diffuse + specular) * radiance * ndotl;
}

// Standard PBS lighting evaluation against FrameLights (R1-2).
fn eval_pbr_lighting(
    surface: SurfacePbr,
    n: vec3<f32>,
    v: vec3<f32>,
    world_pos: vec3<f32>,
) -> vec3<f32> {
    let f0 = mix(vec3<f32>(0.04), surface.base_color, surface.metallic);
    let ambient_irrad = eval_ambient_linear(n);
    // Diffuse ambient + minimal metallic environment floor until R3 ReflectionProbe IBL.
    var color = ambient_irrad * (surface.base_color * (1.0 - surface.metallic) + f0 * 0.25) * surface.ao;

    // Primary Directional light.
    let dir_l = safe_normalize(world_lights.dir_direction.xyz);
    let dir_radiance = world_lights.dir_color_intensity.rgb * world_lights.dir_color_intensity.w;
    color = color + eval_pbr_direct(surface, n, v, dir_l, dir_radiance);

    // Local Punctual lights (Point / Spot).
    let light_count = min(world_lights.params.y, arrayLength(&punctual_lights));
    for (var i = 0u; i < light_count; i = i + 1u) {
        let light = punctual_lights[i];
        let to_light = light.pos_range.xyz - world_pos;
        let dist2 = dot(to_light, to_light);
        let range = light.pos_range.w;
        if (dist2 >= range * range) {
            continue;
        }
        let dist = sqrt(max(dist2, 1e-8));
        let l = to_light / dist;
        if (dot(n, l) <= 0.0) {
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
        let radiance = light.color_intensity.rgb * (light.color_intensity.w * atten);
        color = color + eval_pbr_direct(surface, n, v, l, radiance);
    }

    return color + surface.emissive;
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

    let n_raw = safe_normalize(in.world_normal);
    let effective_front = select(is_front, !is_front, uniforms.opacity.w > 0.5);
    let n = select(-n_raw, n_raw, effective_front);
    let v = safe_normalize(uniforms.camera_pos.xyz - in.world_pos);

    var surface: SurfacePbr;
    surface.base_color = uniforms.color.rgb * material_pbs.base_color_factor.rgb * tex_linear;
    surface.metallic = clamp(material_pbs.pbr_params.x, 0.0, 1.0);
    surface.roughness = clamp(material_pbs.pbr_params.y, 0.04, 1.0);
    surface.ao = clamp(material_pbs.pbr_params.z, 0.0, 1.0);
    surface.emissive = max(material_pbs.emissive_factor.rgb, vec3<f32>(0.0));

    let hdr_linear = eval_pbr_lighting(surface, n, v, in.world_pos);

    // Linear HDR → ACES Filmic ToneMap → sRGB (only when render target is non-sRGB).
    var out_rgb = aces_tonemap(hdr_linear);
    if (uniforms.opacity.y > 0.5) {
        out_rgb = linear_to_srgb(out_rgb);
    }
    return vec4<f32>(out_rgb, uniforms.color.a);
}
