// 3D instanced MSDF labels sharing Spatial Lens Tier-1 MSDF atlas (s-913).
// Atlas contract matches alchemy_ui_text (y-up quad vs row-down atlas V flip).
// Output: premultiplied RGBA.

struct DualEditorFrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
}

struct GpuLabelGlyphInstance {
    world_pos_pad: vec4<f32>,
    right_width: vec4<f32>,
    up_height: vec4<f32>,
    uv_rect: vec4<f32>,
    color_rgba: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> frame: DualEditorFrameUniforms;
@group(0) @binding(1) var<storage, read> labels: array<GpuLabelGlyphInstance>;
@group(0) @binding(2) var msdf_atlas: texture_2d<f32>;
@group(0) @binding(3) var msdf_samp: sampler;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
    @location(1) @interpolate(flat) instance_idx: u32,
}

const MSDF_AA_HALF: f32 = 0.06;

fn unpack_rgba(c: u32) -> vec4<f32> {
    let r = f32(c & 0xffu) / 255.0;
    let g = f32((c >> 8u) & 0xffu) / 255.0;
    let b = f32((c >> 16u) & 0xffu) / 255.0;
    let a = f32((c >> 24u) & 0xffu) / 255.0;
    return vec4<f32>(r, g, b, a);
}

fn median3(a: f32, b: f32, c: f32) -> f32 {
    return max(min(a, b), min(max(a, b), c));
}

@vertex
fn vs_label(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let uv = corners[vid % 6u];
    let g = labels[iid];
    let center = g.world_pos_pad.xyz;
    let right = g.right_width.xyz;
    let width = g.right_width.w;
    let up = g.up_height.xyz;
    let height = g.up_height.w;

    let world = center
        + right * ((uv.x - 0.5) * width)
        + up * ((uv.y - 0.5) * height);

    var out: VsOut;
    out.clip_pos = frame.view_proj * vec4<f32>(world, 1.0);
    out.local_uv = uv;
    out.instance_idx = iid;
    return out;
}

@fragment
fn fs_label(in: VsOut) -> @location(0) vec4<f32> {
    let g = labels[in.instance_idx];
    let uv = vec2<f32>(in.local_uv.x, 1.0 - in.local_uv.y);
    let atlas_uv = mix(g.uv_rect.xy, g.uv_rect.zw, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)));
    let s = textureSampleLevel(msdf_atlas, msdf_samp, atlas_uv, 0.0);
    let sd = median3(s.r, s.g, s.b);
    let cov = smoothstep(0.5 - MSDF_AA_HALF, 0.5 + MSDF_AA_HALF, sd);
    if (cov <= 0.01) {
        discard;
    }
    let col = unpack_rgba(g.color_rgba);
    let a = col.a * cov;
    return vec4<f32>(col.rgb * a, a);
}
