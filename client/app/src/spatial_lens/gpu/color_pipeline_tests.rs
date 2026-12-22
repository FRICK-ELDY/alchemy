//! Color-swatch verification across sRGB/Linear conversion, premultiplied alpha compositing,
//! Dash static `surface_cache`, and direct draw pipelines (s-986).
//!
//! Guarantees tested here:
//! - `instanced_prim.wgsl` (`unpack_rgba`, premul output, vertical `grad` 0.94..1.06) and
//!   `lod1_plate.wgsl` (`textureSample` from sRGB `surface_cache`) match the IEC 61966-2-1
//!   Linear/sRGB pipeline model with no double gamma conversion.
//! - Direct draw (`color_pipeline` -> sRGB target) and Dash static cache (`surface_bake_pipeline`
//!   -> sRGB `surface_cache` -> `lod1_pipeline` -> sRGB target) agree within ±1/255 sRGB LSB
//!   across known color swatches on both dark `(0,0,0)` and light `(1,1,1)` backdrops.
//! - `Theme::GATEWAY` text/control contrast stays >= 4.5:1 even under the vertical shader
//!   gradient (`grad = 0.94` and `grad = 1.06`) on both dark and light backdrops.

use alchemy_ui_core::{linear_to_srgb_channel, srgb_to_linear_channel, Color, Theme};

use super::super::shaders::{instanced_prim_wgsl, lod1_plate_wgsl};

/// Premultiplied Linear RGBA tuple `[r*a, g*a, b*a, a]`.
type PremulLinear = [f32; 4];

/// Simulate `instanced_prim.wgsl::unpack_rgba` + `to_premul` with optional vertical `grad`.
fn simulate_fs_prim_premul(color: Color, grad: f32) -> PremulLinear {
    let q = Color::unpack_rgba8(color.packed());
    let a = q.rgba[3];
    [
        (q.rgba[0] * grad).clamp(0.0, 1.0) * a,
        (q.rgba[1] * grad).clamp(0.0, 1.0) * a,
        (q.rgba[2] * grad).clamp(0.0, 1.0) * a,
        a,
    ]
}

/// Hardware `PREMULTIPLIED_ALPHA_BLENDING`: `src + dst * (1 - src.a)` in Linear space.
fn blend_premul_linear(src: PremulLinear, dst: PremulLinear) -> PremulLinear {
    let inv = 1.0 - src[3];
    [
        (src[0] + dst[0] * inv).clamp(0.0, 1.0),
        (src[1] + dst[1] * inv).clamp(0.0, 1.0),
        (src[2] + dst[2] * inv).clamp(0.0, 1.0),
        (src[3] + dst[3] * inv).clamp(0.0, 1.0),
    ]
}

/// Hardware store to an 8-bit sRGB render target (`Bgra8UnormSrgb` / `Rgba8UnormSrgb`).
/// RGB channels undergo Linear -> sRGB encoding; alpha stays linear.
fn store_srgb8(linear_rgba: PremulLinear) -> [u8; 4] {
    [
        (linear_to_srgb_channel(linear_rgba[0]) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
        (linear_to_srgb_channel(linear_rgba[1]) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
        (linear_to_srgb_channel(linear_rgba[2]) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
        (linear_rgba[3] * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Hardware `textureSample` from an 8-bit sRGB texture (`lod1_plate.wgsl::fs_lod1`).
/// RGB channels undergo sRGB -> Linear decoding; alpha stays linear.
fn sample_srgb8(texel: [u8; 4]) -> PremulLinear {
    [
        srgb_to_linear_channel(f32::from(texel[0]) / 255.0),
        srgb_to_linear_channel(f32::from(texel[1]) / 255.0),
        srgb_to_linear_channel(f32::from(texel[2]) / 255.0),
        f32::from(texel[3]) / 255.0,
    ]
}

/// Direct draw path (`color_pipeline` on sRGB swapchain): composite `layers` back-to-front over `backdrop`.
fn render_direct_srgb8(backdrop: Color, layers: &[(Color, f32)]) -> [u8; 4] {
    let mut dst: PremulLinear = [
        backdrop.rgba[0] * backdrop.rgba[3],
        backdrop.rgba[1] * backdrop.rgba[3],
        backdrop.rgba[2] * backdrop.rgba[3],
        backdrop.rgba[3],
    ];
    for &(c, grad) in layers {
        let src = simulate_fs_prim_premul(c, grad);
        dst = blend_premul_linear(src, dst);
    }
    store_srgb8(dst)
}

/// Dash static cache path (`surface_bake_pipeline` -> sRGB `surface_cache` -> `lod1_pipeline` -> sRGB swapchain).
fn render_surface_cache_srgb8(backdrop: Color, layers: &[(Color, f32)]) -> [u8; 4] {
    // Pass 1: bake onto transparent sRGB surface_cache texture (`LoadOp::Clear(TRANSPARENT)`).
    let mut cache_linear: PremulLinear = [0.0, 0.0, 0.0, 0.0];
    for &(c, grad) in layers {
        let src = simulate_fs_prim_premul(c, grad);
        cache_linear = blend_premul_linear(src, cache_linear);
    }
    let cache_texel = store_srgb8(cache_linear);

    // Pass 2: sample sRGB surface_cache (hardware sRGB -> Linear) and blend onto sRGB swapchain.
    let sampled = sample_srgb8(cache_texel);
    let dst: PremulLinear = [
        backdrop.rgba[0] * backdrop.rgba[3],
        backdrop.rgba[1] * backdrop.rgba[3],
        backdrop.rgba[2] * backdrop.rgba[3],
        backdrop.rgba[3],
    ];
    store_srgb8(blend_premul_linear(sampled, dst))
}

/// Convert an opaque 8-bit sRGB framebuffer pixel back to Linear `Color` for WCAG luminance measurement.
fn srgb8_to_linear_color(px: [u8; 4]) -> Color {
    Color::new(
        srgb_to_linear_channel(f32::from(px[0]) / 255.0),
        srgb_to_linear_channel(f32::from(px[1]) / 255.0),
        srgb_to_linear_channel(f32::from(px[2]) / 255.0),
        1.0,
    )
}

#[test]
fn wgsl_shaders_match_linear_premul_and_srgb_cache_contract() {
    let prim_src = instanced_prim_wgsl();
    assert!(prim_src.contains("fn unpack_rgba(c: u32) -> vec4<f32>"));
    assert!(prim_src.contains("let grad = mix(0.94, 1.06, clamp(local_uv.y, 0.0, 1.0));"));
    assert!(prim_src.contains("fn over_premul(dst: vec4<f32>, src: vec4<f32>) -> vec4<f32>"));

    let lod1_src = lod1_plate_wgsl();
    assert!(lod1_src.contains("return textureSample(bake, bake_samp, uv);"));
}

#[test]
fn direct_draw_and_surface_cache_match_within_one_srgb_lsb() {
    let g = &Theme::GATEWAY.colors;
    let dark = Color::new(0.0, 0.0, 0.0, 1.0);
    let light = Color::new(1.0, 1.0, 1.0, 1.0);
    let mid = Color::from_srgb_u8(0x80, 0x80, 0x80, 0xFF);

    let swatches: &[(&str, &[(Color, f32)])] = &[
        ("gateway_surface", &[(g.surface, 1.0)]),
        ("gateway_surface_top", &[(g.surface, 1.06)]),
        ("gateway_surface_bottom", &[(g.surface, 0.94)]),
        ("gateway_accent_cta", &[(g.accent, 1.0)]),
        ("gateway_on_accent", &[(g.on_accent, 1.0)]),
        (
            "gateway_surface_then_card",
            &[(g.surface, 1.0), (g.card_fill, 1.0)],
        ),
        (
            "gateway_surface_then_primary_cta",
            &[(g.surface, 1.0), (g.accent, 1.0)],
        ),
        (
            "translucent_shell_then_disabled",
            &[
                (Theme::DEFAULT.colors.shell_fill, 1.0),
                (g.disabled_fill, 1.0),
            ],
        ),
    ];

    for (bg_name, backdrop) in [("dark", dark), ("mid", mid), ("light", light)] {
        for &(swatch_name, layers) in swatches {
            let direct = render_direct_srgb8(backdrop, layers);
            let cached = render_surface_cache_srgb8(backdrop, layers);
            for ch in 0..4 {
                assert!(
                    direct[ch].abs_diff(cached[ch]) <= 1,
                    "[{bg_name}/{swatch_name}] ch={ch}: direct={direct:?} cached={cached:?}"
                );
            }
        }
    }
}

#[test]
fn design_hex_4fd1c5_renders_to_expected_srgb_without_double_gamma() {
    let dark = Color::new(0.0, 0.0, 0.0, 1.0);
    let cta = Theme::GATEWAY.colors.accent;
    let direct = render_direct_srgb8(dark, &[(cta, 1.0)]);
    let cached = render_surface_cache_srgb8(dark, &[(cta, 1.0)]);

    // Expected sRGB #4FD1C5 = (79, 209, 197, 255). Allow ±2 LSB for 8-bit Linear pack quantization.
    let expected = [0x4Fu8, 0xD1u8, 0xC5u8, 0xFFu8];
    for ch in 0..4 {
        assert!(
            direct[ch].abs_diff(expected[ch]) <= 2,
            "direct ch={ch}: got={} expected={}",
            direct[ch],
            expected[ch]
        );
        assert!(
            cached[ch].abs_diff(expected[ch]) <= 2,
            "cached ch={ch}: got={} expected={}",
            cached[ch],
            expected[ch]
        );
    }
}

#[test]
fn gateway_rendered_srgb_output_keeps_wcag_aa_under_shader_gradient() {
    let g = &Theme::GATEWAY.colors;
    let dark = Color::new(0.0, 0.0, 0.0, 1.0);
    let light = Color::new(1.0, 1.0, 1.0, 1.0);

    // Check bottom (grad=0.94), center (grad=1.0), and top (grad=1.06) of RoundedBox/FlatRect.
    for grad in [0.94_f32, 1.0, 1.06] {
        for (bg_name, backdrop) in [("dark", dark), ("light", light)] {
            let surf =
                srgb8_to_linear_color(render_surface_cache_srgb8(backdrop, &[(g.surface, grad)]));
            let card = srgb8_to_linear_color(render_surface_cache_srgb8(
                backdrop,
                &[(g.surface, grad), (g.card_fill, grad)],
            ));
            let text = srgb8_to_linear_color(render_direct_srgb8(backdrop, &[(g.text, 1.0)]));
            let muted = srgb8_to_linear_color(render_direct_srgb8(backdrop, &[(g.muted, 1.0)]));
            let danger = srgb8_to_linear_color(render_direct_srgb8(backdrop, &[(g.danger, 1.0)]));
            let on_accent =
                srgb8_to_linear_color(render_direct_srgb8(backdrop, &[(g.on_accent, 1.0)]));
            let focus_ring =
                srgb8_to_linear_color(render_direct_srgb8(backdrop, &[(g.focus_ring, 1.0)]));

            for (label, fg, bg, min_ratio) in [
                ("text on surface", text, surf, 4.5),
                ("muted on surface", muted, surf, 4.5),
                ("danger on surface", danger, surf, 4.5),
                ("text on card_fill", text, card, 4.5),
                ("muted on card_fill", muted, card, 4.5),
                ("focus_ring on surface", focus_ring, surf, 3.0),
            ] {
                let ratio = Color::contrast_ratio(fg, bg);
                assert!(
                    ratio >= min_ratio,
                    "[{bg_name} grad={grad}] {label}: {ratio:.2}:1 < {min_ratio:.1}:1"
                );
            }

            for (cta_name, cta_fill) in [
                ("accent", g.accent),
                ("accent_hot", g.accent_hot),
                ("accent_press", g.accent_press),
            ] {
                let cta = srgb8_to_linear_color(render_surface_cache_srgb8(
                    backdrop,
                    &[(g.surface, grad), (cta_fill, grad)],
                ));
                let ratio = Color::contrast_ratio(on_accent, cta);
                assert!(
                    ratio >= 4.5,
                    "[{bg_name} grad={grad}] on_accent on {cta_name}: {ratio:.2}:1 < 4.5:1"
                );
            }

            for (btn_name, btn_fill) in [
                ("control_idle", g.control_idle),
                ("control_hot", g.control_hot),
                ("control_press", g.control_press),
                ("control_danger", g.control_danger),
            ] {
                let btn = srgb8_to_linear_color(render_surface_cache_srgb8(
                    backdrop,
                    &[(g.surface, grad), (btn_fill, grad)],
                ));
                let ratio = Color::contrast_ratio(text, btn);
                assert!(
                    ratio >= 4.5,
                    "[{bg_name} grad={grad}] text on {btn_name}: {ratio:.2}:1 < 4.5:1"
                );
                if btn_name == "control_idle" {
                    let ring_ratio = Color::contrast_ratio(focus_ring, btn);
                    assert!(
                        ring_ratio >= 3.0,
                        "[{bg_name} grad={grad}] focus_ring on control_idle: {ring_ratio:.2}:1 < 3.0:1"
                    );
                }
            }
        }
    }
}
