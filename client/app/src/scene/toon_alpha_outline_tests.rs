//! s-1046 tests: `(RenderMode, CullMode)` 9 pipeline variants, Transparent back-to-front
//! sorting, Outline draw-call skip, distance scaling clamp (`MAX_OUTLINE_WIDTH`),
//! Cutout `AlphaCutoff` boundaries, and `OutlineWidthMaskTex` bind-group cache routing.

use std::collections::HashSet;

use alchemy_shared_sim::{LilToonCullMode, LilToonRenderMode, TextureColorSpace};

use crate::material::{
    LilToonTextureSlots, TextureCacheKey, ToonPipelineVariant, MAX_OUTLINE_WIDTH,
};

use super::gpu::{
    resolve_toon_bind_group_key, should_draw_toon_outline, sort_back_to_front_by_dist_sq,
    toon_pipeline_variant_desc, toon_pipeline_variant_index, ALL_CULL_MODES, ALL_RENDER_MODES,
    TOON_PIPELINE_VARIANT_COUNT,
};

#[test]
fn toon_pipeline_variants_cover_all_9_render_and_cull_modes() {
    let mut seen_indices = HashSet::new();
    for render_mode in ALL_RENDER_MODES {
        for cull_mode in ALL_CULL_MODES {
            let variant = ToonPipelineVariant {
                render_mode,
                cull_mode,
            };
            let idx = toon_pipeline_variant_index(variant);
            assert!(idx < TOON_PIPELINE_VARIANT_COUNT);
            assert!(
                seen_indices.insert(idx),
                "duplicate pipeline variant index {idx}"
            );

            let desc = toon_pipeline_variant_desc(render_mode, cull_mode);
            match render_mode {
                LilToonRenderMode::Opaque | LilToonRenderMode::Cutout => {
                    assert_eq!(desc.blend, wgpu::BlendState::REPLACE);
                    assert!(desc.depth_write_enabled);
                }
                LilToonRenderMode::Transparent => {
                    assert_eq!(desc.blend, wgpu::BlendState::ALPHA_BLENDING);
                    assert!(!desc.depth_write_enabled);
                }
            }
            let expected_cull = match cull_mode {
                LilToonCullMode::Back => Some(wgpu::Face::Back),
                LilToonCullMode::Front => Some(wgpu::Face::Front),
                LilToonCullMode::Off => None,
            };
            assert_eq!(desc.wgpu_cull_mode, expected_cull);
        }
    }
    assert_eq!(seen_indices.len(), TOON_PIPELINE_VARIANT_COUNT);
}

#[test]
fn transparent_pass_sorts_back_to_front_and_handles_non_finite() {
    let mut draws = vec![
        ("near", 4.0_f32),
        ("far", 100.0_f32),
        ("mid", 25.0_f32),
        ("nan", f32::NAN),
        ("equal_a", 25.0_f32),
    ];
    sort_back_to_front_by_dist_sq(&mut draws, |(_, d)| *d);
    let names: Vec<&str> = draws.iter().map(|(n, _)| *n).collect();
    // Descending distance (far -> mid/equal_a preserving relative order -> near -> non-finite last).
    assert_eq!(names, vec!["far", "mid", "equal_a", "near", "nan"]);
}

#[test]
fn outline_skip_distance_scale_clamp_and_alpha_cutoff_boundaries() {
    // 1) Outline draw call skip when width == 0 and co-editing presence is inactive.
    assert!(!should_draw_toon_outline(0.0, 0.0));
    assert!(!should_draw_toon_outline(-0.01, 0.0));
    assert!(!should_draw_toon_outline(f32::NAN, 0.0));
    // Active outline width or active co-editing presence (SelfEditing=1.0, PeerEditing=2.0) draws.
    assert!(should_draw_toon_outline(0.005, 0.0));
    assert!(should_draw_toon_outline(0.0, 1.0));
    assert!(should_draw_toon_outline(0.0, 2.0));

    // 2) Production shader_toon.wgsl contracts:
    //    - MAX_OUTLINE_WIDTH constant matches Rust MAX_OUTLINE_WIDTH (0.25)
    //    - vs_outline samples outline_width_mask_tex with textureSampleLevel and clamps to MAX_OUTLINE_WIDTH
    //    - fs_toon and fs_outline sample all textures BEFORE Cutout `discard` (uniform control flow)
    //    - fs_outline outputs alpha 1.0 in Opaque/Cutout mode (matching fs_toon)
    let wgsl = include_str!("../shader_toon.wgsl");
    assert!(
        wgsl.contains("const MAX_OUTLINE_WIDTH: f32 = 0.25;"),
        "shader_toon.wgsl must define MAX_OUTLINE_WIDTH = 0.25 matching Rust constant ({MAX_OUTLINE_WIDTH})"
    );
    let Some(vs_outline_start) = wgsl.find("fn vs_outline(") else {
        panic!("missing vs_outline in shader_toon.wgsl");
    };
    let Some(fs_toon_start) = wgsl.find("fn fs_toon(") else {
        panic!("missing fs_toon in shader_toon.wgsl");
    };
    let Some(fs_outline_start) = wgsl.find("fn fs_outline(") else {
        panic!("missing fs_outline in shader_toon.wgsl");
    };
    let vs_outline_src = &wgsl[vs_outline_start..fs_toon_start];
    assert!(vs_outline_src.contains("textureSampleLevel(outline_width_mask_tex"));
    assert!(vs_outline_src
        .contains("clamp(base_width * width_mask * dist_factor, 0.0, MAX_OUTLINE_WIDTH)"));

    let fs_toon_src = &wgsl[fs_toon_start..fs_outline_start];
    let Some(fs_toon_last_sample) = fs_toon_src.rfind("textureSample(") else {
        panic!("expected textureSample in fs_toon");
    };
    let Some(fs_toon_discard) = fs_toon_src.find("discard;") else {
        panic!("expected Cutout discard in fs_toon");
    };
    assert!(
        fs_toon_last_sample < fs_toon_discard,
        "fs_toon must evaluate all textureSample calls before Cutout discard"
    );

    let fs_outline_src = &wgsl[fs_outline_start..];
    let Some(fs_outline_last_sample) = fs_outline_src.rfind("textureSample(") else {
        panic!("expected textureSample in fs_outline");
    };
    let Some(fs_outline_discard) = fs_outline_src.find("discard;") else {
        panic!("expected Cutout discard in fs_outline");
    };
    assert!(
        fs_outline_last_sample < fs_outline_discard,
        "fs_outline must evaluate all textureSample calls before Cutout discard"
    );
    assert!(fs_outline_src.contains("let final_alpha = select(1.0, out_alpha,"));

    // 3) Transparent pass draws back-face outline BEFORE front-facing body (depth_write = false).
    let draw_pass_src = include_str!("gpu/draw_pass.rs");
    let Some(pass_b_start) = draw_pass_src.find("for draw in &self.draw_cache.transparent_draws")
    else {
        panic!("missing transparent_draws loop in draw_pass.rs");
    };
    let pass_b_src = &draw_pass_src[pass_b_start..];
    let Some(outline_pos) = pass_b_src.find("toon_outline_transparent_pipeline") else {
        panic!("missing toon_outline_transparent_pipeline in Pass B");
    };
    let Some(body_pos) = pass_b_src.find("self.toon_pipelines[toon_pipeline_variant_index") else {
        panic!("missing toon_pipelines body draw in Pass B");
    };
    assert!(
        outline_pos < body_pos,
        "Transparent pass must draw back-face outline before body so alpha blending does not occlude the front surface"
    );

    // 4) OutlineWidthMaskTex slot routes through ToonBindGroupCache when resident.
    let mask_key = TextureCacheKey::new([0x88; 32], TextureColorSpace::Linear);
    let mut resident = HashSet::new();
    let slots = LilToonTextureSlots {
        outline_width_mask: Some(mask_key),
        ..Default::default()
    };
    assert_eq!(
        resolve_toon_bind_group_key(slots, |k| resident.contains(k), 0, 1),
        None
    );
    resident.insert(mask_key);
    let Some(key) = resolve_toon_bind_group_key(slots, |k| resident.contains(k), 0, 1) else {
        panic!("expected non-default bind group key for resident OutlineWidthMaskTex");
    };
    assert_eq!(key.slots.outline_width_mask, Some(mask_key));
}
