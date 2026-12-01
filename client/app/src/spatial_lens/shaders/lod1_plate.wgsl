// LOD1 textured plate (x0104 F5.2). Own bind group layout (group0).
// Layout matches GpuPanelHeader / FrameUniforms from instanced_prim.wgsl.

struct GpuPanelHeader {
    world_matrix: mat4x4<f32>,
    dimensions: vec4<f32>,
    prim_start_index: u32,
    prim_count: u32,
    lod_level: u32,
    _pad: u32,
}

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    panel_index: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> panels: array<GpuPanelHeader>;
@group(0) @binding(2) var bake: texture_2d<f32>;
@group(0) @binding(3) var bake_samp: sampler;

struct PlateOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) panel_uv: vec2<f32>,
}

@vertex
fn vs_lod1_plate(@builtin(vertex_index) vid: u32) -> PlateOut {
    var corners = array<vec2<f32>, 6>(
        vec2(-0.5, -0.5),
        vec2(0.5, -0.5),
        vec2(0.5, 0.5),
        vec2(-0.5, -0.5),
        vec2(0.5, 0.5),
        vec2(-0.5, 0.5),
    );
    let c = corners[vid];
    let panel = panels[frame.panel_index];
    let local = vec4(c.x * panel.dimensions.z, c.y * panel.dimensions.w, 0.0, 1.0);
    let world = panel.world_matrix * local;
    var out: PlateOut;
    out.clip_pos = frame.view_proj * world;
    out.panel_uv = c + vec2(0.5, 0.5);
    return out;
}

@fragment
fn fs_lod1(in: PlateOut) -> @location(0) vec4<f32> {
    // Board UV is y-up; texture V is down. Filtered sample picks mips.
    let uv = vec2(in.panel_uv.x, 1.0 - in.panel_uv.y);
    return textureSample(bake, bake_samp, uv);
}
