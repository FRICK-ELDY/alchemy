//! Bundled WGSL shaders and offline `wgpu::naga` validation for `gateway_scene` (s-981).
//!
//! Guarantees:
//! - Zero external shader files or textures; both dawn sky and simple-shape mesh shaders are
//!   compiled from embedded WGSL and validated via `wgpu::naga` before pipeline creation.
//!
//! Non-guarantees:
//! - PBR textures, shadow maps, or post-processing bloom.

#![forbid(unsafe_code)]

/// WGSL entry point names.
pub const VS_SKY: &str = "vs_sky";
pub const FS_SKY: &str = "fs_sky";
pub const VS_MESH: &str = "vs_mesh";
pub const FS_MESH: &str = "fs_mesh";

/// Embedded WGSL for both the dawn sky backdrop and simple-shape garden geometry.
pub const GARDEN_WGSL: &str = r#"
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
    let zenith  = vec3<f32>(0.05, 0.04, 0.13);
    let horizon = vec3<f32>(0.22, 0.13, 0.32);
    let nadir   = vec3<f32>(0.03, 0.04, 0.09);

    let y = clamp(in.uv.y, 0.0, 1.0);
    let horizon_y = 0.42;
    var col: vec3<f32>;
    if (y >= horizon_y) {
        let t = smoothstep(horizon_y, 1.0, y);
        col = mix(horizon, zenith, t);
    } else {
        let t = smoothstep(0.0, horizon_y, y);
        col = mix(nadir, horizon, t);
    }
    // Gentle dawn glow band around the horizon.
    let glow = exp(-pow((y - horizon_y) * 5.5, 2.0)) * 0.08;
    col = col + vec3<f32>(0.35, 0.22, 0.48) * glow;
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
"#;

/// Parse and validate [`GARDEN_WGSL`] with `wgpu::naga`, verifying all required entry points exist.
pub fn validate_garden_wgsl() -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(GARDEN_WGSL).map_err(|e| e.to_string())?;
    for name in [VS_SKY, FS_SKY, VS_MESH, FS_MESH] {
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
