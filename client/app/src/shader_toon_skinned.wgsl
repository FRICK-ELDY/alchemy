// GPU Linear Blend Skinning + BlendShape + First-Person Head Mask Standard Toon (lilToon core)
// + backface-extruded Outline shader (s-1150).
// Shares `@group(0)` (Uniforms + epoch_out), `@group(1)` (7-slot lilToon material), and `@group(2)`
// (FrameLights) verbatim with `shader_toon.wgsl`. `@group(3)` provides the SoA bone palette and
// sparse BlendShape deltas.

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

struct MaterialToonUniform {
    base_color_factor: vec4<f32>,
    shade_color: vec4<f32>,
    rim_color: vec4<f32>,
    emissive_factor: vec4<f32>,
    outline_color: vec4<f32>,
    toon_params: vec4<f32>,
    matcap_color: vec4<f32>,
    shade_2nd_color: vec4<f32>,
    shade_2nd_params: vec4<f32>,
    lighting_params: vec4<f32>,
    main_uv_st: vec4<f32>,
    rim_params: vec4<f32>,
    specular_color: vec4<f32>,
    specular_params: vec4<f32>,
    alpha_outline_params: vec4<f32>,
}

struct WorldLightsUniform {
    ambient_sky: vec4<f32>,
    ambient_equator: vec4<f32>,
    ambient_ground: vec4<f32>,
    dir_direction: vec4<f32>,
    dir_color_intensity: vec4<f32>,
    params: vec4<u32>,
}

struct PunctualLight {
    pos_range: vec4<f32>,
    color_intensity: vec4<f32>,
    dir_inner_cos: vec4<f32>,
    params: vec4<f32>,
}

struct SkinParamsUniform {
    // x = joint_base, y = joint_count (<= 256), z = vertex_count,
    // w = flags (bit 0 = apply_head_mask, bit 1 = apply_morphs).
    skin_info: vec4<u32>,
    // 256-bit mask of head + descendant joints hidden in local first-person Auto mode.
    head_joint_mask: array<vec4<u32>, 2>,
    // Up to 128 BlendShape weights packed into 32 x vec4<f32>.
    morph_weights: array<vec4<f32>, 32>,
}

struct GpuMorphDelta {
    pos_delta: vec3<f32>,
    target_idx: u32,
    normal_delta: vec3<f32>,
    _pad: u32,
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> epoch_out: array<EpochRow>;
@group(1) @binding(0) var base_color_tex: texture_2d<f32>;
@group(1) @binding(1) var base_color_sampler: sampler;
@group(1) @binding(2) var<uniform> material_toon: MaterialToonUniform;
@group(1) @binding(3) var matcap_tex: texture_2d<f32>;
@group(1) @binding(4) var normal_tex: texture_2d<f32>;
@group(1) @binding(5) var shadow_mask_tex: texture_2d<f32>;
@group(1) @binding(6) var emission_tex: texture_2d<f32>;
@group(1) @binding(7) var alpha_mask_tex: texture_2d<f32>;
@group(1) @binding(8) var outline_width_mask_tex: texture_2d<f32>;
@group(2) @binding(0) var<uniform> world_lights: WorldLightsUniform;
@group(2) @binding(1) var<storage, read> punctual_lights: array<PunctualLight>;
@group(3) @binding(0) var<uniform> skin_params: SkinParamsUniform;
@group(3) @binding(1) var<storage, read> bone_palette: array<mat4x4<f32>>;
@group(3) @binding(2) var<storage, read> morph_ranges: array<vec2<u32>>;
@group(3) @binding(3) var<storage, read> morph_deltas: array<GpuMorphDelta>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv0: vec2<f32>,
    @location(4) joints: vec4<u32>,
    @location(5) weights: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv0: vec2<f32>,
    @location(2) world_pos: vec3<f32>,
    @location(3) world_tangent: vec4<f32>,
    @location(4) head_mask: f32,
}

const IDENTITY_MAT4: mat4x4<f32> = mat4x4<f32>(
    vec4<f32>(1.0, 0.0, 0.0, 0.0),
    vec4<f32>(0.0, 1.0, 0.0, 0.0),
    vec4<f32>(0.0, 0.0, 1.0, 0.0),
    vec4<f32>(0.0, 0.0, 0.0, 1.0),
);

const MAX_OUTLINE_WIDTH: f32 = 0.25;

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

fn resolve_model() -> mat4x4<f32> {
    if (uniforms.pack_index == 0xffffffffu) {
        return uniforms.model_override;
    }
    let row = epoch_out[uniforms.pack_index];
    var scale = row.scale;
    if (dot(scale, scale) < 1e-12) {
        scale = vec3<f32>(1.0, 1.0, 1.0);
    }
    scale = scale * uniforms.scale_mul;
    let rot = quat_mul(row.rot, uniforms.extra_rot);
    return trs_model(row.pos, rot, scale);
}

fn is_joint_head_masked(joint_idx: u32) -> bool {
    if (joint_idx >= 256u) {
        return false;
    }
    let word = joint_idx >> 5u;
    let bit = joint_idx & 31u;
    let vec_idx = word >> 2u;
    let lane_idx = word & 3u;
    let mask_word = skin_params.head_joint_mask[vec_idx][lane_idx];
    return (mask_word & (1u << bit)) != 0u;
}

fn vertex_is_head_masked(joints: vec4<u32>, weights: vec4<f32>) -> bool {
    if ((skin_params.skin_info.w & 1u) == 0u) {
        return false;
    }
    if (weights.x > 0.01 && is_joint_head_masked(joints.x)) {
        return true;
    }
    if (weights.y > 0.01 && is_joint_head_masked(joints.y)) {
        return true;
    }
    if (weights.z > 0.01 && is_joint_head_masked(joints.z)) {
        return true;
    }
    if (weights.w > 0.01 && is_joint_head_masked(joints.w)) {
        return true;
    }
    return false;
}

fn read_morph_weight(target_idx: u32) -> f32 {
    if (target_idx >= 128u) {
        return 0.0;
    }
    return skin_params.morph_weights[target_idx >> 2u][target_idx & 3u];
}

fn compute_skin_matrix(joints: vec4<u32>, weights: vec4<f32>) -> mat4x4<f32> {
    let joint_count = skin_params.skin_info.y;
    let palette_len = arrayLength(&bone_palette);
    if (joint_count == 0u || palette_len == 0u) {
        return IDENTITY_MAT4;
    }
    let w_sum = weights.x + weights.y + weights.z + weights.w;
    if (w_sum < 1e-5) {
        return IDENTITY_MAT4;
    }
    let inv_w = 1.0 / w_sum;
    let w = weights * inv_w;
    let max_j = joint_count - 1u;
    let base = skin_params.skin_info.x;
    let last_valid = palette_len - 1u;

    let i0 = min(base + min(joints.x, max_j), last_valid);
    let i1 = min(base + min(joints.y, max_j), last_valid);
    let i2 = min(base + min(joints.z, max_j), last_valid);
    let i3 = min(base + min(joints.w, max_j), last_valid);

    let m0 = bone_palette[i0];
    let m1 = bone_palette[i1];
    let m2 = bone_palette[i2];
    let m3 = bone_palette[i3];

    return mat4x4<f32>(
        m0[0] * w.x + m1[0] * w.y + m2[0] * w.z + m3[0] * w.w,
        m0[1] * w.x + m1[1] * w.y + m2[1] * w.z + m3[1] * w.w,
        m0[2] * w.x + m1[2] * w.y + m2[2] * w.z + m3[2] * w.w,
        m0[3] * w.x + m1[3] * w.y + m2[3] * w.z + m3[3] * w.w,
    );
}

struct SkinnedLocal {
    position: vec3<f32>,
    normal: vec3<f32>,
    tangent: vec4<f32>,
    skin_det_sign: f32,
}

fn evaluate_skinned_local(in: VertexInput, vid: u32) -> SkinnedLocal {
    var local_pos = in.position;
    var local_norm = in.normal;
    if ((skin_params.skin_info.w & 2u) != 0u && vid < skin_params.skin_info.z && vid < arrayLength(&morph_ranges)) {
        let range = morph_ranges[vid];
        let delta_len = arrayLength(&morph_deltas);
        let end_idx = min(range.x + range.y, delta_len);
        for (var i = range.x; i < end_idx; i = i + 1u) {
            let d = morph_deltas[i];
            let mw = read_morph_weight(d.target_idx);
            if (abs(mw) > 1e-5) {
                local_pos = local_pos + d.pos_delta * mw;
                local_norm = local_norm + d.normal_delta * mw;
            }
        }
    }

    let skin_mat = compute_skin_matrix(in.joints, in.weights);
    let skinned_pos = (skin_mat * vec4<f32>(local_pos, 1.0)).xyz;
    let skinned_norm = safe_normalize(normal_matrix_3x3(skin_mat) * local_norm);
    let skin_det_sign = select(
        1.0,
        -1.0,
        dot(skin_mat[0].xyz, cross(skin_mat[1].xyz, skin_mat[2].xyz)) < 0.0,
    );

    let t_raw = (skin_mat * vec4<f32>(in.tangent.xyz, 0.0)).xyz;
    let t_len2 = dot(t_raw, t_raw);
    var skinned_tangent = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    if (t_len2 >= 1e-12 && abs(in.tangent.w) >= 0.5) {
        let handedness = select(1.0, -1.0, in.tangent.w < 0.0) * skin_det_sign;
        skinned_tangent = vec4<f32>(t_raw * inverseSqrt(t_len2), handedness);
    }

    return SkinnedLocal(skinned_pos, skinned_norm, skinned_tangent, skin_det_sign);
}

fn transform_world_tangent(model: mat4x4<f32>, tangent: vec4<f32>) -> vec4<f32> {
    let t_raw = (model * vec4<f32>(tangent.xyz, 0.0)).xyz;
    let t_len2 = dot(t_raw, t_raw);
    if (t_len2 < 1e-12 || abs(tangent.w) < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let det_sign = select(1.0, -1.0, dot(model[0].xyz, cross(model[1].xyz, model[2].xyz)) < 0.0);
    let handedness = select(1.0, -1.0, tangent.w < 0.0) * det_sign;
    return vec4<f32>(t_raw * inverseSqrt(t_len2), handedness);
}

fn apply_tangent_normal(
    geom_n: vec3<f32>,
    world_tangent: vec4<f32>,
    normal_sample: vec3<f32>,
    normal_scale: f32,
) -> vec3<f32> {
    let n_base = safe_normalize(geom_n);
    let scale = clamp(normal_scale, 0.0, 2.0);
    if (scale <= 1e-6 || abs(world_tangent.w) < 0.5) {
        return n_base;
    }
    let t_ortho = world_tangent.xyz - n_base * dot(n_base, world_tangent.xyz);
    let t_len2 = dot(t_ortho, t_ortho);
    if (t_len2 < 1e-12) {
        return n_base;
    }
    let t = t_ortho * inverseSqrt(t_len2);
    let handedness = select(1.0, -1.0, world_tangent.w < 0.0);
    let b_raw = cross(n_base, t) * handedness;
    let b_len2 = dot(b_raw, b_raw);
    if (b_len2 < 1e-12) {
        return n_base;
    }
    let b = b_raw * inverseSqrt(b_len2);
    let ts_xy = (normal_sample.xy * 2.0 - vec2<f32>(1.0, 1.0)) * scale;
    let ts_z = max(normal_sample.z * 2.0 - 1.0, 1e-4);
    return safe_normalize(t * ts_xy.x + b * ts_xy.y + n_base * ts_z);
}

@vertex
fn vs_main(in: VertexInput, @builtin(vertex_index) vid: u32) -> VertexOutput {
    var out: VertexOutput;
    out.head_mask = select(0.0, 1.0, vertex_is_head_masked(in.joints, in.weights));

    let sk = evaluate_skinned_local(in, vid);
    let model = resolve_model();
    let world_p = model * vec4<f32>(sk.position, 1.0);
    out.clip_position = uniforms.view_proj * world_p;
    out.world_pos = world_p.xyz;
    let n_mat = normal_matrix_3x3(model);
    out.world_normal = safe_normalize(n_mat * sk.normal);
    out.uv0 = in.uv0;
    out.world_tangent = transform_world_tangent(model, sk.tangent);
    return out;
}

@vertex
fn vs_outline(in: VertexInput, @builtin(vertex_index) vid: u32) -> VertexOutput {
    var out: VertexOutput;
    out.head_mask = select(0.0, 1.0, vertex_is_head_masked(in.joints, in.weights));

    let sk = evaluate_skinned_local(in, vid);
    let model = resolve_model();
    let world_p = model * vec4<f32>(sk.position, 1.0);
    let n_mat = normal_matrix_3x3(model);
    let det_sign = select(1.0, -1.0, dot(model[0].xyz, cross(model[1].xyz, model[2].xyz)) < 0.0);
    let world_n = safe_normalize(n_mat * sk.normal) * (det_sign * sk.skin_det_sign);
    let uv = in.uv0 * material_toon.main_uv_st.xy + material_toon.main_uv_st.zw;
    let width_mask = clamp(
        textureSampleLevel(outline_width_mask_tex, base_color_sampler, uv, 0.0).r,
        0.0,
        1.0,
    );
    let base_width = clamp(material_toon.outline_color.w, 0.0, MAX_OUTLINE_WIDTH);
    let cam_dist = length(uniforms.camera_pos.xyz - world_p.xyz);
    let dist_scale = clamp(material_toon.alpha_outline_params.z, 0.0, 1.0);
    let dist_factor = mix(1.0, max(cam_dist, 0.1), dist_scale);
    let material_width = clamp(base_width * width_mask * dist_factor, 0.0, MAX_OUTLINE_WIDTH);
    let presence_mode = uniforms.opacity.z;
    let presence_width = select(0.025, 0.032, presence_mode > 1.5);
    let width = select(
        material_width,
        max(material_width, presence_width),
        presence_mode > 0.5,
    );
    let extruded = world_p.xyz + world_n * width;
    out.clip_position = uniforms.view_proj * vec4<f32>(extruded, 1.0);
    out.world_pos = extruded;
    out.world_normal = world_n;
    out.uv0 = in.uv0;
    out.world_tangent = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    return out;
}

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

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let v = clamp(x, vec3<f32>(0.0), vec3<f32>(65504.0));
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((v * (a * v + b)) / (v * (c * v + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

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

fn punctual_attenuation(dist: f32, range: f32) -> f32 {
    let r = max(range, 1e-3);
    let ratio = dist / r;
    let ratio2 = ratio * ratio;
    let window = max(1.0 - ratio2 * ratio2, 0.0);
    return (window * window) / max(dist * dist, 1e-4);
}

fn toon_ramp(ndotl_signed: f32, border: f32, blur: f32) -> f32 {
    let half_blur = max(blur, 0.001) * 0.5;
    return smoothstep(border - half_blur, border + half_blur, ndotl_signed);
}

fn matcap_uv(n: vec3<f32>, v: vec3<f32>) -> vec2<f32> {
    let up_ref = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(v.y) > 0.99);
    let right = safe_normalize(cross(up_ref, v));
    let up = cross(v, right);
    let nx = dot(n, right);
    let ny = dot(n, up);
    return clamp(vec2<f32>(nx * 0.5 + 0.5, 0.5 - ny * 0.5), vec2<f32>(0.01), vec2<f32>(0.99));
}

struct SurfaceToon {
    base_color: vec3<f32>,
    shade_tint: vec3<f32>,
    shade_strength: f32,
    shade_border: f32,
    shade_blur: f32,
    shade_2nd_tint: vec3<f32>,
    shade_2nd_strength: f32,
    shade_2nd_border: f32,
    shade_2nd_blur: f32,
    as_unlit: f32,
    ambient_strength: f32,
    light_min_limit: f32,
    light_max_limit: f32,
    shadow_main_strength: f32,
    rim_color: vec3<f32>,
    rim_power: f32,
    rim_intensity: f32,
    rim_border: f32,
    rim_blur: f32,
    rim_dir_mask: f32,
    rim_shade_strength: f32,
    matcap_sample: vec3<f32>,
    matcap_intensity: f32,
    matcap_blend_mode: f32,
    matcap_mask_strength: f32,
    specular_color: vec3<f32>,
    specular_strength: f32,
    specular_border: f32,
    specular_blur: f32,
    specular_metallic: f32,
    emissive: vec3<f32>,
}

fn eval_toon_lighting(
    surface: SurfaceToon,
    n: vec3<f32>,
    v: vec3<f32>,
    world_pos: vec3<f32>,
) -> vec3<f32> {
    let shadow_1st = mix(surface.base_color, surface.base_color * surface.shade_tint, surface.shade_strength);
    let shadow_2nd = mix(shadow_1st, surface.base_color * surface.shade_2nd_tint, surface.shade_2nd_strength);

    let dir_l = safe_normalize(world_lights.dir_direction.xyz);
    let ndotl = dot(n, dir_l);
    let ramp_1st = toon_ramp(ndotl, surface.shade_border, surface.shade_blur);
    let ramp_2nd = toon_ramp(ndotl, surface.shade_2nd_border, surface.shade_2nd_blur);
    let shaded_albedo = mix(shadow_2nd, shadow_1st, ramp_2nd);
    let dir_albedo = mix(shaded_albedo, surface.base_color, ramp_1st);

    let dir_rad_raw = max(world_lights.dir_color_intensity.rgb * world_lights.dir_color_intensity.w, vec3<f32>(0.0));
    let dir_luma = dot(dir_rad_raw, vec3<f32>(0.2126, 0.7152, 0.0722));
    let dir_rad_shadow = mix(vec3<f32>(dir_luma), dir_rad_raw, surface.shadow_main_strength);
    let dir_rad = mix(dir_rad_shadow, dir_rad_raw, ramp_1st);
    let ambient_rad = max(eval_ambient_linear(n), vec3<f32>(0.0)) * surface.ambient_strength;

    let light_lo = surface.light_min_limit;
    let light_hi = max(surface.light_max_limit, light_lo);
    let total_light = clamp(dir_rad + ambient_rad, vec3<f32>(light_lo), vec3<f32>(light_hi));
    var lit_color = dir_albedo * total_light;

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
        var atten = punctual_attenuation(dist, range);
        if (light.params.x >= 0.5) {
            let spot_dir = safe_normalize(light.dir_inner_cos.xyz);
            let cos_angle = dot(-l, spot_dir);
            let inner_cos = light.dir_inner_cos.w;
            let outer_cos = light.params.y;
            let denom = max(inner_cos - outer_cos, 1e-4);
            let cone = clamp((cos_angle - outer_cos) / denom, 0.0, 1.0);
            atten = atten * cone * cone;
        }
        let p_ramp = toon_ramp(dot(n, l), surface.shade_border, surface.shade_blur);
        let p_radiance = min(
            max(light.color_intensity.rgb * (light.color_intensity.w * atten * p_ramp), vec3<f32>(0.0)),
            vec3<f32>(light_hi),
        );
        lit_color = lit_color + surface.base_color * p_radiance;
    }

    var color = mix(lit_color, surface.base_color, surface.as_unlit);

    let half_vec = safe_normalize(dir_l + v);
    let ndoth = clamp(dot(n, half_vec), 0.0, 1.0);
    let spec_half_blur = max(surface.specular_blur, 0.001) * 0.5;
    let spec_lo = clamp(surface.specular_border - spec_half_blur, 0.0, 1.0);
    let spec_hi = max(spec_lo + 0.001, surface.specular_border + spec_half_blur);
    let spec_step = smoothstep(spec_lo, spec_hi, ndoth);
    let spec_lit_mask = smoothstep(-0.05, 0.05, ndotl);
    let spec_tint = mix(
        surface.specular_color,
        surface.specular_color * surface.base_color,
        surface.specular_metallic,
    );
    let spec_light = clamp(dir_rad_raw, vec3<f32>(0.0), vec3<f32>(light_hi));
    color = color
        + spec_tint
            * spec_light
            * (spec_step * spec_lit_mask * surface.specular_strength * (1.0 - surface.as_unlit));

    let ndotv = clamp(dot(n, v), 0.0, 1.0);
    let fresnel = pow(max(1.0 - ndotv, 0.0), surface.rim_power);
    let rim_lo = clamp(surface.rim_border, 0.0, 1.0);
    let rim_hi = rim_lo + max(surface.rim_blur, 0.001);
    let rim_step = smoothstep(rim_lo, rim_hi, fresnel);
    let backlight = clamp(dot(-v, dir_l) * 0.5 + 0.5, 0.0, 1.0);
    let rim_dir_factor = mix(1.0, backlight, surface.rim_dir_mask);
    color = mix(color, color * surface.shade_tint, rim_step * surface.rim_shade_strength);
    color = color + surface.rim_color * (rim_step * rim_dir_factor * surface.rim_intensity);

    let mc_strength = clamp(surface.matcap_intensity * surface.matcap_mask_strength, 0.0, 2.0);
    let mc_blend_w = clamp(mc_strength, 0.0, 1.0);
    let mc = max(surface.matcap_sample, vec3<f32>(0.0));
    let mc_mode = surface.matcap_blend_mode;
    if (mc_mode > 0.5 && mc_mode < 1.5) {
        color = mix(color, color * mc, mc_blend_w);
    } else if (mc_mode >= 1.5 && mc_mode < 2.5) {
        let base_ldr = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
        let hdr_excess = max(color - base_ldr, vec3<f32>(0.0));
        let mc_ldr = clamp(mc, vec3<f32>(0.0), vec3<f32>(1.0));
        let screened = vec3<f32>(1.0)
            - (vec3<f32>(1.0) - base_ldr) * (vec3<f32>(1.0) - mc_ldr)
            + hdr_excess;
        color = mix(color, screened, mc_blend_w);
    } else {
        color = color + mc * mc_strength;
    }

    return color + surface.emissive;
}

@fragment
fn fs_toon(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let uv = in.uv0 * material_toon.main_uv_st.xy + material_toon.main_uv_st.zw;
    let base_sample = textureSample(base_color_tex, base_color_sampler, uv);
    let normal_sample = textureSample(normal_tex, base_color_sampler, uv).xyz;
    let shadow_mask_sample = clamp(textureSample(shadow_mask_tex, base_color_sampler, uv).r, 0.0, 1.0);
    let emission_sample = max(textureSample(emission_tex, base_color_sampler, uv).rgb, vec3<f32>(0.0));
    let alpha_mask_sample = clamp(textureSample(alpha_mask_tex, base_color_sampler, uv).r, 0.0, 1.0);

    let n_raw = safe_normalize(in.world_normal);
    let effective_front = select(is_front, !is_front, uniforms.opacity.w > 0.5);
    let n_geom = select(-n_raw, n_raw, effective_front);
    let n = apply_tangent_normal(
        n_geom,
        in.world_tangent,
        normal_sample,
        material_toon.lighting_params.w,
    );
    let v = safe_normalize(uniforms.camera_pos.xyz - in.world_pos);
    let mc_uv = matcap_uv(n, v);
    let matcap_linear = textureSample(matcap_tex, base_color_sampler, mc_uv).rgb * material_toon.matcap_color.rgb;

    if (in.head_mask > 0.001) {
        discard;
    }

    let opacity = uniforms.opacity.x;
    if (opacity < 1.0) {
        let p = vec2<u32>(u32(in.clip_position.x), u32(in.clip_position.y));
        if (opacity <= bayer4(p)) {
            discard;
        }
    }

    let out_alpha = clamp(
        uniforms.color.a * material_toon.base_color_factor.a * base_sample.a * alpha_mask_sample,
        0.0,
        1.0,
    );
    let render_mode = material_toon.alpha_outline_params.y;
    let alpha_cutoff = clamp(material_toon.alpha_outline_params.x, 0.0, 1.0);
    if (render_mode > 0.5 && render_mode < 1.5 && out_alpha < alpha_cutoff) {
        discard;
    }

    var surface: SurfaceToon;
    surface.base_color = uniforms.color.rgb * material_toon.base_color_factor.rgb * base_sample.rgb;
    surface.shade_tint = clamp(material_toon.shade_color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    surface.shade_strength = clamp(material_toon.shade_color.w, 0.0, 1.0) * shadow_mask_sample;
    surface.shade_border = clamp(material_toon.toon_params.x, -1.0, 1.0);
    surface.shade_blur = clamp(material_toon.toon_params.y, 0.001, 1.0);
    surface.shade_2nd_tint = clamp(material_toon.shade_2nd_color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    surface.shade_2nd_strength = clamp(material_toon.shade_2nd_color.w, 0.0, 1.0) * shadow_mask_sample;
    surface.shade_2nd_border = clamp(material_toon.shade_2nd_params.x, -1.0, 1.0);
    surface.shade_2nd_blur = clamp(material_toon.shade_2nd_params.y, 0.001, 1.0);
    surface.as_unlit = clamp(material_toon.shade_2nd_params.z, 0.0, 1.0);
    surface.ambient_strength = clamp(material_toon.shade_2nd_params.w, 0.0, 1.0);
    surface.light_min_limit = clamp(material_toon.lighting_params.x, 0.0, 1.0);
    surface.light_max_limit = clamp(material_toon.lighting_params.y, surface.light_min_limit, 10.0);
    surface.shadow_main_strength = clamp(material_toon.lighting_params.z, 0.0, 1.0);
    surface.rim_color = max(material_toon.rim_color.rgb, vec3<f32>(0.0));
    surface.rim_power = clamp(material_toon.rim_color.w, 0.5, 32.0);
    surface.rim_intensity = clamp(material_toon.toon_params.z, 0.0, 4.0);
    surface.rim_border = clamp(material_toon.rim_params.x, 0.0, 1.0);
    surface.rim_blur = clamp(material_toon.rim_params.y, 0.001, 1.0);
    surface.rim_dir_mask = clamp(material_toon.rim_params.z, 0.0, 1.0);
    surface.rim_shade_strength = clamp(material_toon.rim_params.w, 0.0, 1.0);
    surface.matcap_sample = matcap_linear;
    surface.matcap_intensity = clamp(material_toon.toon_params.w, 0.0, 2.0);
    surface.matcap_blend_mode = material_toon.matcap_color.w;
    surface.matcap_mask_strength = clamp(material_toon.specular_params.w, 0.0, 1.0);
    surface.specular_color = clamp(material_toon.specular_color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    surface.specular_strength = clamp(material_toon.specular_color.w, 0.0, 4.0);
    surface.specular_border = clamp(material_toon.specular_params.x, 0.0, 1.0);
    surface.specular_blur = clamp(material_toon.specular_params.y, 0.001, 1.0);
    surface.specular_metallic = clamp(material_toon.specular_params.z, 0.0, 1.0);
    surface.emissive = max(material_toon.emissive_factor.rgb, vec3<f32>(0.0)) * emission_sample;

    let hdr_linear = eval_toon_lighting(surface, n, v, in.world_pos);
    var out_rgb = aces_tonemap(hdr_linear);
    if (uniforms.opacity.y > 0.5) {
        out_rgb = linear_to_srgb(out_rgb);
    }
    let final_alpha = select(1.0, out_alpha, render_mode >= 1.5);
    return vec4<f32>(out_rgb, final_alpha);
}

@fragment
fn fs_outline(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv = in.uv0 * material_toon.main_uv_st.xy + material_toon.main_uv_st.zw;
    let base_sample = textureSample(base_color_tex, base_color_sampler, uv);
    let alpha_mask_sample = clamp(textureSample(alpha_mask_tex, base_color_sampler, uv).r, 0.0, 1.0);

    if (in.head_mask > 0.001) {
        discard;
    }

    let presence_mode = uniforms.opacity.z;
    if (presence_mode <= 0.5 && material_toon.outline_color.w <= 0.0) {
        discard;
    }
    let opacity = uniforms.opacity.x;
    if (opacity < 1.0) {
        let p = vec2<u32>(u32(in.clip_position.x), u32(in.clip_position.y));
        if (opacity <= bayer4(p)) {
            discard;
        }
    }
    let out_alpha = clamp(
        uniforms.color.a * material_toon.base_color_factor.a * base_sample.a * alpha_mask_sample,
        0.0,
        1.0,
    );
    let render_mode = material_toon.alpha_outline_params.y;
    let alpha_cutoff = clamp(material_toon.alpha_outline_params.x, 0.0, 1.0);
    if (presence_mode <= 0.5 && render_mode > 0.5 && render_mode < 1.5 && out_alpha < alpha_cutoff) {
        discard;
    }

    let surface_base = uniforms.color.rgb * material_toon.base_color_factor.rgb * base_sample.rgb;
    let outline_rgb = max(material_toon.outline_color.rgb, vec3<f32>(0.0));
    let base_mix = clamp(material_toon.alpha_outline_params.w, 0.0, 1.0);
    let base_rgb = mix(outline_rgb, outline_rgb * surface_base, base_mix);
    let presence_rgb = select(
        vec3<f32>(0.10, 0.72, 1.0),
        vec3<f32>(1.0, 0.55, 0.08),
        presence_mode > 1.5,
    );
    let raw_rgb = select(base_rgb, presence_rgb, presence_mode > 0.5);
    var out_rgb = aces_tonemap(raw_rgb);
    if (uniforms.opacity.y > 0.5) {
        out_rgb = linear_to_srgb(out_rgb);
    }
    let final_alpha = select(1.0, out_alpha, render_mode >= 1.5 && presence_mode <= 0.5);
    return vec4<f32>(out_rgb, final_alpha);
}
