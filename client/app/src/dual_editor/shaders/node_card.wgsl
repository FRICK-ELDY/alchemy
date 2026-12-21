// 3D instanced FormulaNode cards, port dots, and warning badges (s-913).
// 1 instance = 1 oriented 3D quad (6 vertices). Output: premultiplied RGBA.

struct DualEditorFrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
}

struct GpuNodeCardInstance {
    world_pos_radius: vec4<f32>,
    right_width: vec4<f32>,
    up_height: vec4<f32>,
    color_rgba: u32,
    border_rgba: u32,
    kind_flags: u32,
    header_rgba: u32,
}

@group(0) @binding(0) var<uniform> frame: DualEditorFrameUniforms;
@group(0) @binding(1) var<storage, read> cards: array<GpuNodeCardInstance>;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
    @location(1) @interpolate(flat) instance_idx: u32,
}

fn unpack_rgba(c: u32) -> vec4<f32> {
    let r = f32(c & 0xffu) / 255.0;
    let g = f32((c >> 8u) & 0xffu) / 255.0;
    let b = f32((c >> 16u) & 0xffu) / 255.0;
    let a = f32((c >> 24u) & 0xffu) / 255.0;
    return vec4<f32>(r, g, b, a);
}

fn to_premul(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb * c.a, c.a);
}

fn sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@vertex
fn vs_card(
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
    let card = cards[iid];
    let center = card.world_pos_radius.xyz;
    let right = card.right_width.xyz;
    let width = card.right_width.w;
    let up = card.up_height.xyz;
    let height = card.up_height.w;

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
fn fs_card(in: VsOut) -> @location(0) vec4<f32> {
    let card = cards[in.instance_idx];
    let width = max(card.right_width.w, 1e-4);
    let height = max(card.up_height.w, 1e-4);
    let p = (in.local_uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(width, height);
    let half_size = vec2<f32>(width * 0.5, height * 0.5);

    let fill_col = unpack_rgba(card.color_rgba);
    let border_col = unpack_rgba(card.border_rgba);

    if (card.kind_flags == 1u) {
        // PortDot: crisp circular SDF with subtle ring border.
        let r = min(half_size.x, half_size.y);
        let d = length(p) - r;
        let aa = max(fwidth(d), 1e-4);
        let alpha = 1.0 - smoothstep(-aa, aa, d);
        if (alpha <= 0.001) {
            discard;
        }
        let ring = smoothstep(-r * 0.28 - aa, -r * 0.28 + aa, d);
        let rgb = mix(fill_col.rgb, border_col.rgb, ring * 0.85);
        return to_premul(vec4<f32>(rgb, fill_col.a * alpha));
    }

    let radius = card.world_pos_radius.w;
    let d = sd_rounded_box(p, half_size, radius);
    let aa = max(fwidth(d), 1e-4);
    let alpha = 1.0 - smoothstep(-aa, aa, d);
    if (alpha <= 0.001) {
        discard;
    }

    let border_w = select(0.0035, 0.0022, card.kind_flags == 2u);
    let border_mask = smoothstep(-border_w - aa, -border_w + aa, d);

    var body_rgb = fill_col.rgb;
    if (card.kind_flags == 0u) {
        // Subtle vertical gradient + colored header band in top 26%.
        let grad = mix(0.92, 1.08, clamp(in.local_uv.y, 0.0, 1.0));
        body_rgb = body_rgb * grad;
        let header_col = unpack_rgba(card.header_rgba);
        let header_mask = smoothstep(0.72, 0.75, in.local_uv.y);
        body_rgb = mix(body_rgb, header_col.rgb * 0.85, header_mask * 0.9);
    }

    let final_rgb = mix(body_rgb, border_col.rgb, border_mask * border_col.a);
    return to_premul(vec4<f32>(final_rgb, fill_col.a * alpha));
}
