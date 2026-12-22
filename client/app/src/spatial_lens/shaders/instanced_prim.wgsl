// Spatial Lens instanced prim (x00f8 S1 / foundation F2).
// 1 prim = 1 quad. Layout matches GpuUiPrim / GpuPanelHeader.
// Entry: vs_prim_quad / fs_prim · vs_panel_plate / fs_lod2 · vs_panel_plate / fs_depth_mask
// LOD1 plate / mip blit live in lod1_plate.wgsl / mip_blit.wgsl (x0104).
// Atlas layout must match alchemy_ui_text (512², cell 32, ASCII 0x20 base; MSDF + raster).
// Board UV: bottom-left origin, y up. Output: premultiplied RGBA.

struct GpuUiPrim {
    rect: vec4<f32>,
    clip_rect: vec4<f32>,
    payload: vec4<u32>,
    panel_and_kind: u32,
    color_rgba: u32,
    border_rgba: u32,
    binding_id: u32,
}

struct GpuPanelHeader {
    world_matrix: mat4x4<f32>,
    dimensions: vec4<f32>, // w_px, h_px, w_m, h_m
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
@group(0) @binding(2) var<storage, read> prims: array<GpuUiPrim>;
@group(0) @binding(3) var msdf_atlas: texture_2d<f32>;
@group(0) @binding(4) var msdf_samp: sampler;
@group(0) @binding(5) var raster_atlas: texture_2d<f32>;
@group(0) @binding(6) var tier2_atlas: texture_2d<f32>;
@group(0) @binding(7) var tier2_dash_atlas: texture_2d<f32>;
@group(0) @binding(8) var thumbnail_atlas: texture_2d<f32>;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) panel_px: vec2<f32>,
    @location(1) local_uv: vec2<f32>,
    @location(2) @interpolate(flat) prim_index: u32,
}

fn unpack_rgba(c: u32) -> vec4<f32> {
    let r = f32(c & 0xffu) / 255.0;
    let g = f32((c >> 8u) & 0xffu) / 255.0;
    let b = f32((c >> 16u) & 0xffu) / 255.0;
    let a = f32((c >> 24u) & 0xffu) / 255.0;
    return vec4(r, g, b, a);
}

fn to_premul(c: vec4<f32>) -> vec4<f32> {
    return vec4(c.rgb * c.a, c.a);
}

fn over_premul(dst: vec4<f32>, src: vec4<f32>) -> vec4<f32> {
    return src + dst * (1.0 - src.a);
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2(r, r);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Exact signed distance to an annular sector centered at origin (Y-up board space · s-869).
// Full-circle threshold (3.14149 rad ~= PI - 1e-4) matches CPU PolarArcHit::contains.
fn sd_outlined_arc(p: vec2<f32>, mid_angle: f32, half_sweep: f32, r_in: f32, r_out: f32) -> f32 {
    let cs_m = vec2(cos(mid_angle), sin(mid_angle));
    let q = vec2(
        p.x * cs_m.x + p.y * cs_m.y,
        abs(-p.x * cs_m.y + p.y * cs_m.x),
    );
    let r = length(q);
    let r_mid = 0.5 * (r_in + r_out);
    let r_half = 0.5 * (r_out - r_in);
    // For solid disk/pie (r_in == 0), omit inner hole boundary so center has no pinhole/border dot.
    let d_radial = select(abs(r - r_mid) - r_half, r - r_out, r_in <= 1e-4);
    if (half_sweep >= 3.14149) {
        return d_radial;
    }
    let sc = vec2(cos(half_sweep), sin(half_sweep));
    let proj = clamp(dot(q, sc), r_in, r_out);
    let dist_to_edge = length(q - sc * proj);
    let in_sector = (q.y * sc.x) <= (q.x * sc.y);
    return select(dist_to_edge, max(d_radial, -dist_to_edge), in_sector);
}

fn median3(a: f32, b: f32, c: f32) -> f32 {
    return max(min(a, b), min(max(a, b), c));
}

const MSDF_ATLAS: f32 = 512.0;
const MSDF_CELL: f32 = 32.0;
const MSDF_PAD: f32 = 2.0;
const MSDF_GRID: u32 = 16u;
const MSDF_ASCII_BASE: u32 = 0x20u;
const MSDF_AA_HALF: f32 = 0.06;

fn sample_msdf(atlas_uv: vec2<f32>) -> f32 {
    let s = textureSampleLevel(msdf_atlas, msdf_samp, atlas_uv, 0.0);
    let sd = median3(s.r, s.g, s.b);
    return smoothstep(0.5 - MSDF_AA_HALF, 0.5 + MSDF_AA_HALF, sd);
}

// Board local_uv is y-up; atlas texels are row-down — flip V once at sample.
fn sample_msdf_rect(uv_rect: vec4<f32>, local_uv: vec2<f32>) -> f32 {
    let uv = vec2(local_uv.x, 1.0 - local_uv.y);
    let atlas_uv = mix(uv_rect.xy, uv_rect.zw, clamp(uv, vec2(0.0), vec2(1.0)));
    return sample_msdf(atlas_uv);
}

fn sample_raster(atlas_uv: vec2<f32>) -> f32 {
    let s = textureSampleLevel(raster_atlas, msdf_samp, atlas_uv, 0.0);
    // Coverage AA aligned with MSDF mid band (grayscale bake is 0..1 coverage).
    return smoothstep(0.5 - MSDF_AA_HALF, 0.5 + MSDF_AA_HALF, s.r);
}

fn sample_raster_rect(uv_rect: vec4<f32>, local_uv: vec2<f32>) -> f32 {
    let uv = vec2(local_uv.x, 1.0 - local_uv.y);
    let atlas_uv = mix(uv_rect.xy, uv_rect.zw, clamp(uv, vec2(0.0), vec2(1.0)));
    return sample_raster(atlas_uv);
}

fn sample_tier2(atlas_uv: vec2<f32>) -> f32 {
    let s = textureSampleLevel(tier2_atlas, msdf_samp, atlas_uv, 0.0);
    return smoothstep(0.5 - MSDF_AA_HALF, 0.5 + MSDF_AA_HALF, s.r);
}

fn sample_tier2_dash(atlas_uv: vec2<f32>) -> f32 {
    let s = textureSampleLevel(tier2_dash_atlas, msdf_samp, atlas_uv, 0.0);
    return smoothstep(0.5 - MSDF_AA_HALF, 0.5 + MSDF_AA_HALF, s.r);
}

fn sample_tier2_rect(uv_rect: vec4<f32>, local_uv: vec2<f32>) -> f32 {
    let uv = vec2(local_uv.x, 1.0 - local_uv.y);
    let atlas_uv = mix(uv_rect.xy, uv_rect.zw, clamp(uv, vec2(0.0), vec2(1.0)));
    return sample_tier2(atlas_uv);
}

fn sample_tier2_dash_rect(uv_rect: vec4<f32>, local_uv: vec2<f32>) -> f32 {
    let uv = vec2(local_uv.x, 1.0 - local_uv.y);
    let atlas_uv = mix(uv_rect.xy, uv_rect.zw, clamp(uv, vec2(0.0), vec2(1.0)));
    return sample_tier2_dash(atlas_uv);
}

fn sample_glyph_rect(uv_rect: vec4<f32>, local_uv: vec2<f32>, flags: u32) -> f32 {
    // bit1 = Tier2 (x00fe); bit2 = Dash atlas vs boards; bit0 = Tier1 resident raster.
    if ((flags & 2u) != 0u) {
        if ((flags & 4u) != 0u) {
            return sample_tier2_dash_rect(uv_rect, local_uv);
        }
        return sample_tier2_rect(uv_rect, local_uv);
    }
    if ((flags & 1u) != 0u) {
        return sample_raster_rect(uv_rect, local_uv);
    }
    return sample_msdf_rect(uv_rect, local_uv);
}

// ATM2 tight UV for DirectNumber codes 0..9 / '-' / '.' (injected from alchemy_ui_text).
const DIRECT_NUMBER_UV: array<vec4<f32>, 12> = array(
// __DIRECT_NUMBER_UV_ARRAY__
);

fn direct_number_code_uv(code: u32) -> vec4<f32> {
    return DIRECT_NUMBER_UV[min(code, 11u)];
}

fn u64_div10(hi: ptr<function, u32>, lo: ptr<function, u32>) -> u32 {
    let h = *hi;
    let l = *lo;
    let q_hi = h / 10u;
    let r_hi = h % 10u;
    let l_q = l / 10u;
    let l_r = l % 10u;
    let rem_raw = r_hi * 6u + l_r;
    let q_lo = r_hi * 429496729u + l_q + rem_raw / 10u;
    let rem = rem_raw % 10u;
    *hi = q_hi;
    *lo = q_lo;
    return rem;
}

// Digits keep ~0.55em width from prim height (no stretch-to-fill across wide fields).
fn sample_direct_number(payload: vec4<u32>, local_uv: vec2<f32>, prim_wh: vec2<f32>) -> f32 {
    let decimals = payload.w & 0xffu;
    let neg = (payload.w >> 8u) & 1u;
    var int_hi = payload.y;
    var int_lo = payload.x;
    var digits: array<u32, 12>;
    var n = 0u;
    if (neg == 1u) {
        digits[n] = 10u;
        n = n + 1u;
    }
    if (int_hi == 0u && int_lo == 0u) {
        digits[n] = 0u;
        n = n + 1u;
    } else {
        var tmp: array<u32, 20>;
        var tn = 0u;
        while ((int_hi != 0u || int_lo != 0u) && tn < 20u) {
            tmp[tn] = u64_div10(&int_hi, &int_lo);
            tn = tn + 1u;
        }
        var i = tn;
        while (i > 0u && n < 12u) {
            i = i - 1u;
            digits[n] = tmp[i];
            n = n + 1u;
        }
    }
    if (decimals > 0u && n < 12u) {
        digits[n] = 11u;
        n = n + 1u;
        var frac = payload.z;
        var place = 1000u;
        var d = 0u;
        while (d < decimals && d < 4u && n < 12u) {
            let dig = frac / place;
            digits[n] = dig;
            n = n + 1u;
            frac = frac % place;
            place = place / 10u;
            d = d + 1u;
        }
    }

    let digit_w_px = prim_wh.y * 0.55;
    let digit_w_uv = digit_w_px / max(prim_wh.x, 1.0);
    let idx_f = floor(local_uv.x / max(digit_w_uv, 1e-5));
    if (idx_f < 0.0 || idx_f >= f32(n)) {
        return 0.0;
    }
    let idx = u32(idx_f);
    let guv = vec2((local_uv.x - f32(idx) * digit_w_uv) / max(digit_w_uv, 1e-5), local_uv.y);
    let code = digits[idx];
    return sample_msdf_rect(direct_number_code_uv(code), clamp(guv, vec2(0.0), vec2(1.0)));
}

fn board_local_from_uv(panel: GpuPanelHeader, uv: vec2<f32>) -> vec4<f32> {
    let c = uv - vec2(0.5, 0.5);
    return vec4(c.x * panel.dimensions.z, c.y * panel.dimensions.w, 0.0, 1.0);
}

fn rounded_box_pad_px(prim: GpuUiPrim) -> f32 {
    let glow = bitcast<f32>(prim.payload.z);
    let border_t = bitcast<f32>(prim.payload.y);
    // glow_w stmt must match glass::shell_glow_extent_wgsl_stmt() (code line, not comment).
    let glow_w = select(0.0, border_t + 6.0 * glow, glow > 0.0);
    return glow_w;
}

@vertex
fn vs_prim_quad(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) instance_index: u32,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0),
        vec2(1.0, 0.0),
        vec2(1.0, 1.0),
        vec2(0.0, 0.0),
        vec2(1.0, 1.0),
        vec2(0.0, 1.0),
    );
    let corner = corners[vid];
    let panel = panels[frame.panel_index];
    let prim_index = panel.prim_start_index + instance_index;
    let prim = prims[prim_index];
    let kind = (prim.panel_and_kind >> 16u) & 0xffu;

    var pad = 0.0;
    if (kind == 0u) {
        pad = rounded_box_pad_px(prim);
    } else if (kind == 6u) {
        pad = max(bitcast<f32>(prim.payload.w), 0.0) + 1.5;
    }
    let x0 = prim.rect.x - pad;
    let y0 = prim.rect.y - pad;
    let x1 = prim.rect.x + prim.rect.z + pad;
    let y1 = prim.rect.y + prim.rect.w + pad;
    let px = mix(vec2(x0, y0), vec2(x1, y1), corner);
    let uv = px / max(panel.dimensions.xy, vec2(1.0));
    let local = board_local_from_uv(panel, uv);
    let world = panel.world_matrix * local;

    var out: VsOut;
    out.clip_pos = frame.view_proj * world;
    out.panel_px = px;
    // UV inside the unpadded prim rect (glow samples outside → local_uv may be outside 0..1).
    out.local_uv = (px - prim.rect.xy) / max(prim.rect.zw, vec2(1.0));
    out.prim_index = prim_index;
    return out;
}

@fragment
fn fs_prim(in: VsOut) -> @location(0) vec4<f32> {
    let prim = prims[in.prim_index];
    let kind = (prim.panel_and_kind >> 16u) & 0xffu;
    let px = in.panel_px;
    let clip = prim.clip_rect;
    // Soft clip factor (no discard / no early-return) so fwidth(d) stays quad-uniform.
    let in_clip = select(
        0.0,
        1.0,
        px.x >= clip.x && px.y >= clip.y && px.x <= clip.z && px.y <= clip.w,
    );

    var color = vec4(0.0);
    if (kind == 0u) {
        let glow = bitcast<f32>(prim.payload.z);
        let border_t = bitcast<f32>(prim.payload.y);
        let glow_w = select(0.0, border_t + 6.0 * glow, glow > 0.0);
        let half = prim.rect.zw * 0.5;
        let center = prim.rect.xy + half;
        let local = px - center;
        let radius = bitcast<f32>(prim.payload.x);
        let d = sd_rounded_box(local, half, radius);
        let aa = max(fwidth(d), 0.75);
        let fill = unpack_rgba(prim.color_rgba);
        let border = unpack_rgba(prim.border_rgba);
        let local_uv = in.local_uv;
        let grad = mix(0.94, 1.06, clamp(local_uv.y, 0.0, 1.0));
        let fill_g = vec4(fill.rgb * grad, fill.a);
        let inside = 1.0 - smoothstep(-aa, aa, d);
        let edge = 1.0 - smoothstep(-aa, aa, abs(d) - border_t);
        let fill_a = fill_g.a * inside;
        var c = vec4(fill_g.rgb * fill_a, fill_a);
        let edge_a = edge * border.a;
        c = over_premul(c, vec4(border.rgb * edge_a, edge_a));
        if (glow > 0.0) {
            let outer = (1.0 - smoothstep(-0.5, glow_w, d)) * (1.0 - inside);
            let glow_a = min(border.a * glow * outer, 1.0);
            c = over_premul(c, vec4(border.rgb * glow_a, glow_a));
        }
        color = c;
    } else if (kind == 1u) {
        let flags = (prim.panel_and_kind >> 24u) & 0xffu;
        let g = sample_glyph_rect(
            vec4(
                bitcast<f32>(prim.payload.x),
                bitcast<f32>(prim.payload.y),
                bitcast<f32>(prim.payload.z),
                bitcast<f32>(prim.payload.w),
            ),
            clamp(in.local_uv, vec2(0.0), vec2(1.0)),
            flags,
        );
        let fill = unpack_rgba(prim.color_rgba);
        let a = fill.a * g;
        color = vec4(fill.rgb * a, a);
    } else if (kind == 2u) {
        let g = sample_direct_number(
            prim.payload,
            clamp(in.local_uv, vec2(0.0), vec2(1.0)),
            prim.rect.zw,
        );
        let fill = unpack_rgba(prim.color_rgba);
        let a = fill.a * g;
        color = vec4(fill.rgb * a, a);
    } else if (kind == 4u) {
        // ImageQuad: flags == 0 -> MSDF atlas (brand mark · x0137), flags == 1 -> thumbnail atlas (s-992).
        let flags = (prim.panel_and_kind >> 24u) & 0xffu;
        let uv_rect = vec4(
            bitcast<f32>(prim.payload.x),
            bitcast<f32>(prim.payload.y),
            bitcast<f32>(prim.payload.z),
            bitcast<f32>(prim.payload.w),
        );
        let uv = vec2(in.local_uv.x, 1.0 - in.local_uv.y);
        let atlas_uv = mix(uv_rect.xy, uv_rect.zw, clamp(uv, vec2(0.0), vec2(1.0)));
        var s: vec4<f32>;
        if (flags == 1u) {
            s = textureSampleLevel(thumbnail_atlas, msdf_samp, atlas_uv, 0.0);
        } else {
            s = textureSampleLevel(msdf_atlas, msdf_samp, atlas_uv, 0.0);
        }
        color = vec4(s.rgb * s.a, s.a);
    } else if (kind == 5u) {
        // Axis-aligned solid fill without rounded SDF / border / glow (#574).
        let fill = unpack_rgba(prim.color_rgba);
        let grad = mix(0.94, 1.06, clamp(in.local_uv.y, 0.0, 1.0));
        let fill_a = fill.a;
        color = vec4(fill.rgb * grad * fill_a, fill_a);
    } else if (kind == 6u) {
        // SDF annular sector (OutlinedArc · 1 sector = 1 quad · s-869).
        let mid_angle = bitcast<f32>(prim.payload.x);
        let half_sweep = bitcast<f32>(prim.payload.y);
        let radii_norm = unpack2x16unorm(prim.payload.z);
        let border_t = max(bitcast<f32>(prim.payload.w), 0.0);
        let half = prim.rect.zw * 0.5;
        let center = prim.rect.xy + half;
        let max_r = min(half.x, half.y);
        let r_in = radii_norm.x * max_r;
        let r_out = radii_norm.y * max_r;
        let local = px - center;
        let valid = half_sweep > 0.0 && r_out > r_in && max_r > 0.0;
        let safe_r_in = select(0.0, r_in, valid);
        let safe_r_out = select(1.0, r_out, valid);
        let safe_half_sweep = select(0.01, half_sweep, valid);
        let d = sd_outlined_arc(local, mid_angle, safe_half_sweep, safe_r_in, safe_r_out);
        let aa = max(fwidth(d), 0.75);
        let fill = unpack_rgba(prim.color_rgba);
        let border = unpack_rgba(prim.border_rgba);
        let inside = select(0.0, 1.0 - smoothstep(-aa, aa, d), valid);
        let edge = select(0.0, 1.0 - smoothstep(-aa, aa, abs(d) - border_t), valid && border_t > 0.0);
        let fill_a = fill.a * inside;
        var c = vec4(fill.rgb * fill_a, fill_a);
        let edge_a = edge * border.a;
        c = over_premul(c, vec4(border.rgb * edge_a, edge_a));
        color = c;
    }
    return color * in_clip;
}

struct PlateOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) panel_uv: vec2<f32>,
}

@vertex
fn vs_panel_plate(
    @builtin(vertex_index) vid: u32,
) -> PlateOut {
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
fn fs_lod2(_in: PlateOut) -> @location(0) vec4<f32> {
    // G0 LOD2: must match glass.rs LOD2_SHELL / lod2_wgsl_vec4_literal(). No blur.
    let lod2 = vec4(0.06, 0.07, 0.09, 0.85);
    return to_premul(lod2);
}

@fragment
fn fs_depth_mask(_in: PlateOut) -> @location(0) vec4<f32> {
    // Color writes disabled on the depth pipeline; return is unused.
    return vec4(0.0);
}
