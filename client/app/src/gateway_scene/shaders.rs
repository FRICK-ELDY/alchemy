//! Bundled WGSL shaders and offline `wgpu::naga` validation for `gateway_scene` (s-981 / s-985).
//!
//! Guarantees:
//! - Zero external shader files or textures; dawn sky (static + optional multi-band gradient),
//!   simple-shape mesh, and instanced dawn particle shaders are compiled from embedded WGSL and
//!   validated via `wgpu::naga` before pipeline creation.
//!
//! Non-guarantees:
//! - Real-time backdrop blur, PBR textures, shadow maps, or post-processing bloom.

#![forbid(unsafe_code)]

/// WGSL entry point names.
pub const VS_SKY: &str = "vs_sky";
pub const FS_SKY: &str = "fs_sky";
pub const VS_SKY_XR: &str = "vs_sky_xr";
pub const FS_SKY_XR: &str = "fs_sky_xr";
pub const VS_MESH: &str = "vs_mesh";
pub const FS_MESH: &str = "fs_mesh";
pub const VS_PARTICLE: &str = "vs_particle";
pub const FS_PARTICLE: &str = "fs_particle";

/// Embedded WGSL for the dawn sky backdrop, simple-shape garden geometry, and optional particles.
pub const GARDEN_WGSL: &str = r#"
struct SkyUniform {
    richness: f32,
    time_sec: f32,
    horizon_shift: f32,
    glow_strength: f32,
    aurora_color: vec4<f32>,
    zenith_tint: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> sky_u: SkyUniform;

struct SkyOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vid: u32) -> SkyOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let p = pos[vid];
    var out: SkyOut;
    out.clip_pos = vec4<f32>(p, 0.9999, 1.0);
    // uv.y = 0 at bottom, 1 at top.
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, p.y * 0.5 + 0.5);
    return out;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let base_zenith = vec3<f32>(0.05, 0.04, 0.13);
    let zenith  = mix(base_zenith, sky_u.zenith_tint.rgb, sky_u.richness);
    let horizon = vec3<f32>(0.22, 0.13, 0.32);
    let nadir   = vec3<f32>(0.03, 0.04, 0.09);

    let y = clamp(in.uv.y, 0.0, 1.0);
    let horizon_y = clamp(0.42 + sky_u.horizon_shift * sky_u.richness, 0.25, 0.65);
    var col: vec3<f32>;
    if (y >= horizon_y) {
        let t = smoothstep(horizon_y, 1.0, y);
        col = mix(horizon, zenith, t);
    } else {
        let t = smoothstep(0.0, horizon_y, y);
        col = mix(nadir, horizon, t);
    }
    // Gentle dawn glow band around the horizon (identical to s-981 when richness == 0.0).
    let glow_amp = mix(0.08, sky_u.glow_strength, sky_u.richness);
    let glow = exp(-pow((y - horizon_y) * 5.5, 2.0)) * glow_amp;
    col = col + mix(vec3<f32>(0.35, 0.22, 0.48), sky_u.aurora_color.rgb, sky_u.richness) * glow;

    // Optional upper-atmosphere dawn veil (strictly 0 when richness == 0.0).
    if (sky_u.richness > 0.001) {
        let wave = sin(in.uv.x * 4.5 + sky_u.time_sec * 0.12) * 0.025;
        let veil_band = exp(-pow((y - (horizon_y + 0.18 + wave)) * 7.0, 2.0));
        col = col + sky_u.aurora_color.rgb * veil_band * 0.09 * sky_u.richness;
    }
    return vec4<f32>(col, 1.0);
}

struct XrSkyUniform {
    inv_view_proj: mat4x4<f32>,
};

@group(1) @binding(0)
var<uniform> xr_sky_u: XrSkyUniform;

struct XrSkyOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky_xr(@builtin(vertex_index) vid: u32) -> XrSkyOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let p = pos[vid];
    var out: XrSkyOut;
    out.clip_pos = vec4<f32>(p, 0.9999, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_sky_xr(in: XrSkyOut) -> @location(0) vec4<f32> {
    // Reconstruct stage-space view ray so the horizon stays locked to stage world space
    // regardless of HMD head pitch/yaw/roll (prevents VR motion sickness).
    let near_h = xr_sky_u.inv_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let far_h  = xr_sky_u.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let near_p = near_h.xyz / max(abs(near_h.w), 1e-5) * sign(near_h.w);
    let far_p  = far_h.xyz / max(abs(far_h.w), 1e-5) * sign(far_h.w);
    let dir = normalize(far_p - near_p);

    let base_zenith = vec3<f32>(0.05, 0.04, 0.13);
    let zenith  = mix(base_zenith, sky_u.zenith_tint.rgb, sky_u.richness);
    let horizon = vec3<f32>(0.22, 0.13, 0.32);
    let nadir   = vec3<f32>(0.03, 0.04, 0.09);

    let y = clamp(dir.y * 0.5 + 0.5, 0.0, 1.0);
    let horizon_y = clamp(0.50 + sky_u.horizon_shift * sky_u.richness, 0.30, 0.70);
    var col: vec3<f32>;
    if (y >= horizon_y) {
        let t = smoothstep(horizon_y, 1.0, y);
        col = mix(horizon, zenith, t);
    } else {
        let t = smoothstep(0.0, horizon_y, y);
        col = mix(nadir, horizon, t);
    }
    let glow_amp = mix(0.08, sky_u.glow_strength, sky_u.richness);
    let glow = exp(-pow((y - horizon_y) * 5.5, 2.0)) * glow_amp;
    col = col + mix(vec3<f32>(0.35, 0.22, 0.48), sky_u.aurora_color.rgb, sky_u.richness) * glow;

    if (sky_u.richness > 0.001) {
        let az = atan2(dir.x, -dir.z);
        let wave = sin(az * 2.0 + sky_u.time_sec * 0.12) * 0.025;
        let veil_band = exp(-pow((y - (horizon_y + 0.18 + wave)) * 7.0, 2.0));
        col = col + sky_u.aurora_color.rgb * veil_band * 0.09 * sky_u.richness;
    }
    return vec4<f32>(col, 1.0);
}

struct GardenDrawUniform {
    mvp: mat4x4<f32>,
    normal_mat: mat4x4<f32>,
    base_color: vec4<f32>,
    emissive: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> draw_u: GardenDrawUniform;

struct MeshIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

struct MeshOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
};

@vertex
fn vs_mesh(in: MeshIn) -> MeshOut {
    var out: MeshOut;
    out.clip_pos = draw_u.mvp * vec4<f32>(in.position, 1.0);
    out.world_normal = (draw_u.normal_mat * vec4<f32>(in.normal, 0.0)).xyz;
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let key_dir = normalize(vec3<f32>(0.45, 0.78, 0.44));
    let rim_dir = normalize(vec3<f32>(-0.40, 0.30, -0.86));

    let ndl = max(dot(n, key_dir), 0.0);
    let rim = max(dot(n, rim_dir), 0.0);
    let hemi = n.y * 0.5 + 0.5;
    let ambient = mix(vec3<f32>(0.10, 0.11, 0.20), vec3<f32>(0.30, 0.22, 0.42), hemi);

    let lit = draw_u.base_color.rgb * (ambient + vec3<f32>(0.88, 0.84, 0.96) * ndl * 0.78)
        + vec3<f32>(0.32, 0.26, 0.54) * rim * 0.22
        + draw_u.emissive.rgb;
    return vec4<f32>(lit, 1.0);
}

struct ParticlePassUniform {
    view_proj: mat4x4<f32>,
    time_sec: f32,
    opacity_scale: f32,
    inv_aspect: f32,
    _pad1: f32,
};

@group(0) @binding(0)
var<uniform> particle_u: ParticlePassUniform;

struct ParticleIn {
    @location(0) base_pos_size: vec4<f32>,
    @location(1) drift_phase: vec4<f32>,
    @location(2) color_alpha: vec4<f32>,
};

struct ParticleOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
    @location(1) color_alpha: vec4<f32>,
};

@vertex
fn vs_particle(@builtin(vertex_index) vid: u32, inst: ParticleIn) -> ParticleOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let corner = corners[vid % 6u];
    let t = particle_u.time_sec;
    let dy = sin(t * inst.drift_phase.y + inst.drift_phase.z) * inst.drift_phase.x;
    let dx = cos(t * inst.drift_phase.y * 0.6 + inst.drift_phase.z) * (inst.drift_phase.x * 0.45);
    let world_center = inst.base_pos_size.xyz + vec3<f32>(dx, dy, 0.0);
    let clip_center = particle_u.view_proj * vec4<f32>(world_center, 1.0);
    let radius = inst.base_pos_size.w;

    let twinkle = 0.65 + 0.35 * sin(t * inst.drift_phase.w + inst.drift_phase.z);
    var out: ParticleOut;
    out.clip_pos = vec4<f32>(
        clip_center.x + corner.x * radius * particle_u.inv_aspect,
        clip_center.y + corner.y * radius,
        clip_center.z,
        clip_center.w,
    );
    out.local_uv = corner;
    out.color_alpha = vec4<f32>(
        inst.color_alpha.rgb,
        inst.color_alpha.a * twinkle * particle_u.opacity_scale,
    );
    return out;
}

@fragment
fn fs_particle(in: ParticleOut) -> @location(0) vec4<f32> {
    let dist_sq = dot(in.local_uv, in.local_uv);
    let falloff = clamp(1.0 - dist_sq, 0.0, 1.0);
    let glow = falloff * falloff;
    return vec4<f32>(in.color_alpha.rgb, in.color_alpha.a * glow);
}
"#;

/// Parse and validate [`GARDEN_WGSL`] with `wgpu::naga`, verifying all required entry points exist.
pub fn validate_garden_wgsl() -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(GARDEN_WGSL).map_err(|e| e.to_string())?;
    for name in [
        VS_SKY,
        FS_SKY,
        VS_SKY_XR,
        FS_SKY_XR,
        VS_MESH,
        FS_MESH,
        VS_PARTICLE,
        FS_PARTICLE,
    ] {
        if !module.entry_points.iter().any(|ep| ep.name == name) {
            return Err(format!("missing WGSL entry point `{name}`"));
        }
    }
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::empty(),
    );
    validator.validate(&module).map_err(|e| e.to_string())?;
    Ok(())
}
