use glam::{Mat4, Vec3};

use super::super::prim::{GpuPanelHeader, GpuUiPrim};
use super::super::shaders::instanced_prim_wgsl;
use super::draw::{sort_back_to_front_view_z, view_space_z};
use super::lod1_bake::{bake_frame_dynamic_offset, bake_view_proj, lod1_should_rebake, BAKE_POOL};
use super::pipeline_builders::{FrameUniforms, PanelDraw, FRAME_DYNAMIC_ALIGN, FRAME_UNIFORM_SIZE};
use super::surface_cache::{
    clamp_surface_cache_dims, surface_cache_slot_matches, SURFACE_CACHE_MAX_EDGE,
};
use super::upload_plan::MAX_PARTIAL_PRIM_RUNS;
use super::*;

#[test]
fn instanced_prim_wgsl_naga_validates() {
    validate_instanced_prim_wgsl().expect("instanced_prim.wgsl must parse under naga");
}

#[test]
fn lod1_and_mip_wgsl_naga_validate() {
    validate_lod1_plate_wgsl().expect("lod1_plate.wgsl must parse under naga");
    validate_mip_blit_wgsl().expect("mip_blit.wgsl must parse under naga");
}

#[test]
fn bake_view_proj_maps_panel_center_to_ndc_origin() {
    // Panel at z=-5 facing +Z; board-local origin must land at NDC (0,0).
    let h = GpuPanelHeader {
        world_matrix: Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0)).to_cols_array_2d(),
        dimensions: [420.0, 520.0, 0.84, 1.04],
        ..Default::default()
    };
    let vp = bake_view_proj(&h).expect("finite pose");
    let world = Mat4::from_cols_array_2d(&h.world_matrix);
    let clip = vp * world * Vec3::ZERO.extend(1.0);
    assert!(
        clip.x.abs() < 1e-4 && clip.y.abs() < 1e-4,
        "center clip={clip:?}"
    );
    // Corner of board local (+0.5w_m, +0.5h_m) → NDC (+1,+1) before perspective divide.
    let corner = vp * world * Vec3::new(0.42, 0.52, 0.0).extend(1.0);
    assert!((corner.x - 1.0).abs() < 1e-3 && (corner.y - 1.0).abs() < 1e-3);
}

#[test]
fn bake_view_proj_rejects_singular_world() {
    // Zero scale → singular.
    let mut h = GpuPanelHeader {
        world_matrix: Mat4::from_scale(Vec3::ZERO).to_cols_array_2d(),
        dimensions: [100.0, 100.0, 1.0, 1.0],
        ..Default::default()
    };
    assert!(bake_view_proj(&h).is_none());
    // NaN pose.
    h.world_matrix[0][0] = f32::NAN;
    assert!(bake_view_proj(&h).is_none());
}

#[test]
fn bake_view_proj_ignores_camera_translation() {
    // Same panel geometry → same bake VP regardless of where a camera would be.
    let h = GpuPanelHeader {
        world_matrix: Mat4::from_translation(Vec3::new(1.0, 2.0, -3.0)).to_cols_array_2d(),
        dimensions: [100.0, 100.0, 1.0, 1.0],
        ..Default::default()
    };
    let a = bake_view_proj(&h).expect("finite");
    let b = bake_view_proj(&h).expect("finite");
    assert_eq!(a, b);
    let clip = a * Mat4::from_cols_array_2d(&h.world_matrix) * Vec3::ZERO.extend(1.0);
    assert!(clip.x.abs() < 1e-4 && clip.y.abs() < 1e-4);
}

#[test]
fn bake_frame_offset_uses_pool_slot_not_storage_index() {
    // bake_frame_buf is sized for BAKE_POOL slots; offsets must stay inside that,
    // independent of panel storage_index (display frame_buf is a different buffer).
    assert_eq!(BAKE_POOL, 4);
    let bake_bytes = BAKE_POOL * FRAME_DYNAMIC_ALIGN as usize;
    for slot_i in 0..BAKE_POOL {
        let off = bake_frame_dynamic_offset(slot_i) as usize;
        assert!(off + FRAME_UNIFORM_SIZE as usize <= bake_bytes);
    }
    // storage_index-style offset for a high panel index would miss the bake buffer.
    let storage_style = 99u32 * (FRAME_DYNAMIC_ALIGN as u32);
    assert!(
        (storage_style as usize) >= bake_bytes,
        "regression: using storage_index as bake offset would write past bake_frame_buf"
    );
    // Pool slot 0 must not collide with a high storage_index-style offset.
    assert_ne!(bake_frame_dynamic_offset(0), storage_style);
    assert_eq!(
        bake_frame_dynamic_offset(3),
        3 * (FRAME_DYNAMIC_ALIGN as u32)
    );
}

#[test]
fn lod1_rebake_policy_enter_and_dims_only() {
    let mut h = GpuPanelHeader {
        lod_level: 1,
        dimensions: [100.0, 100.0, 1.0, 1.0],
        ..GpuPanelHeader::default()
    };
    // Enter LOD1 from 0.
    assert!(lod1_should_rebake(0, Some([100.0, 100.0, 1.0, 1.0]), &h));
    // Stay LOD1, same dims — no rebake (prims_dirty must not be OR'd here).
    assert!(!lod1_should_rebake(1, Some([100.0, 100.0, 1.0, 1.0]), &h));
    // Dimensions change while LOD1.
    assert!(lod1_should_rebake(1, Some([200.0, 100.0, 1.0, 1.0]), &h));
    // Leave / non-LOD1.
    h.lod_level = 0;
    assert!(!lod1_should_rebake(1, Some([100.0, 100.0, 1.0, 1.0]), &h));
    h.lod_level = 2;
    assert!(!lod1_should_rebake(1, Some([100.0, 100.0, 1.0, 1.0]), &h));
    // First header at LOD1 with no prior dims still counts as enter.
    h.lod_level = 1;
    assert!(lod1_should_rebake(0, None, &h));
    assert!(!lod1_should_rebake(1, None, &h)); // stay, no old dims → no dims_changed
}

#[test]
fn plan_prim_upload_skips_identical() {
    let a = [GpuUiPrim::default(), GpuUiPrim::default()];
    assert_eq!(plan_prim_upload(&a, &a), PrimUploadPlan::Skip);
}

#[test]
fn plan_prim_upload_partial_single_run() {
    let prev = [GpuUiPrim::default(); 4];
    let mut next = prev;
    next[1].color_rgba = 1;
    next[2].color_rgba = 2;
    assert_eq!(
        plan_prim_upload(&prev, &next),
        PrimUploadPlan::Partial(vec![(1, 2)])
    );
}

#[test]
fn plan_prim_upload_full_on_len_change() {
    let prev = [GpuUiPrim::default(); 2];
    let next = [GpuUiPrim::default(); 3];
    assert_eq!(plan_prim_upload(&prev, &next), PrimUploadPlan::Full);
}

#[test]
fn plan_prim_upload_full_when_majority_dirty() {
    let prev = [GpuUiPrim::default(); 4];
    let mut next = prev;
    for p in &mut next {
        p.color_rgba = 9;
    }
    assert_eq!(plan_prim_upload(&prev, &next), PrimUploadPlan::Full);
}

#[test]
fn plan_prim_upload_half_dirty_stays_partial() {
    // dirty*2 == n → not strict majority → Partial.
    let prev = [GpuUiPrim::default(); 4];
    let mut next = prev;
    next[0].color_rgba = 1;
    next[1].color_rgba = 1;
    assert_eq!(
        plan_prim_upload(&prev, &next),
        PrimUploadPlan::Partial(vec![(0, 2)])
    );
}

#[test]
fn plan_prim_upload_full_when_too_many_runs() {
    let n = (MAX_PARTIAL_PRIM_RUNS + 1) * 2;
    let prev = vec![GpuUiPrim::default(); n];
    let mut next = prev.clone();
    for i in 0..=MAX_PARTIAL_PRIM_RUNS {
        next[i * 2].color_rgba = 1;
    }
    assert_eq!(plan_prim_upload(&prev, &next), PrimUploadPlan::Full);
}

#[test]
fn decide_upload_identical_is_zero_transfer() {
    let headers = [GpuPanelHeader::default()];
    let prims = [GpuUiPrim::default(); 3];
    let (report, plan) = decide_upload(&headers, &prims, &headers, &prims, false);
    assert_eq!(report, UploadReport::default());
    assert_eq!(plan, PrimUploadPlan::Skip);
    assert!(!report.headers_written);
    assert_eq!(report.prim_bytes_written, 0);
}

#[test]
fn decide_upload_caps_rebuilt_forces_full() {
    let headers = [GpuPanelHeader::default()];
    let prims = [GpuUiPrim::default(); 2];
    // Even when CPU mirrors already match, rebuilt storage must rewrite.
    let (report, plan) = decide_upload(&headers, &prims, &headers, &prims, true);
    assert!(report.headers_written);
    assert!(report.prim_full_rewrite);
    assert_eq!(plan, PrimUploadPlan::Full);
    assert_eq!(
        report.prim_bytes_written,
        (std::mem::size_of::<GpuUiPrim>() * 2) as u64
    );
}

#[test]
fn legacy_uber_sdf_artifact_gone() {
    assert!(
        !instanced_prim_wgsl().contains("fs_uber_sdf"),
        "instanced path must not keep uber entry"
    );
    assert!(
        !instanced_prim_wgsl().contains("vs_panel_quad"),
        "legacy vs_panel_quad must be deleted with uber_sdf"
    );
    let uber_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/spatial_lens/shaders/uber_sdf.wgsl");
    assert!(
        !uber_path.exists(),
        "DoD: uber_sdf.wgsl must be absent (found {})",
        uber_path.display()
    );
}

#[test]
fn frame_uniforms_size_matches_buffer() {
    assert_eq!(
        std::mem::size_of::<FrameUniforms>() as u64,
        FRAME_UNIFORM_SIZE
    );
}

#[test]
fn instanced_prim_mentions_contract() {
    assert!(instanced_prim_wgsl().contains("GpuUiPrim"));
    assert!(instanced_prim_wgsl().contains("GpuPanelHeader"));
    assert!(instanced_prim_wgsl().contains(VS_PRIM));
    assert!(instanced_prim_wgsl().contains(FS_PRIM));
    assert!(instanced_prim_wgsl().contains(VS_PLATE));
    assert!(instanced_prim_wgsl().contains(FS_LOD2));
    assert!(instanced_prim_wgsl().contains(FS_DEPTH));
    assert!(instanced_prim_wgsl().contains("sample_direct_number"));
    assert!(instanced_prim_wgsl().contains("digit_w_px"));
    assert!(instanced_prim_wgsl().contains("u64_div10"));
    assert!(instanced_prim_wgsl().contains("fwidth(d)"));
    assert!(
        instanced_prim_wgsl().contains("mix(0.94, 1.06, clamp(local_uv.y, 0.0, 1.0))"),
        "G0 vertical gradient must brighten toward board top (y-up)"
    );
    let lod2 = crate::spatial_lens::glass::lod2_wgsl_vec4_literal();
    assert!(
        instanced_prim_wgsl().contains(&lod2),
        "instanced LOD2 must match glass::LOD2_SHELL literal {lod2}"
    );
    let glow_stmt = crate::spatial_lens::glass::shell_glow_extent_wgsl_stmt();
    assert!(
        instanced_prim_wgsl().contains(&glow_stmt),
        "instanced soft-edge stmt must match glass::shell_glow_extent_wgsl_stmt `{glow_stmt}`"
    );
    assert!(instanced_prim_wgsl().contains("fn to_premul("));
    assert!(instanced_prim_wgsl().contains("fn over_premul("));
    assert!(
        instanced_prim_wgsl().contains("return to_premul(lod2)"),
        "LOD2 must return premul (not straight RGBA)"
    );
    assert!(instanced_prim_wgsl().contains("let fill_a = fill_g.a * inside;"));
    assert!(
        !instanced_prim_wgsl().contains("to_premul(c)"),
        "RoundedBox must not to_premul after coverage-scaled RGB"
    );
    assert!(instanced_prim_wgsl().contains("sample_msdf"));
    assert!(instanced_prim_wgsl().contains("msdf_atlas"));
    assert!(instanced_prim_wgsl().contains("raster_atlas"));
    assert!(instanced_prim_wgsl().contains("tier2_atlas"));
    assert!(instanced_prim_wgsl().contains("tier2_dash_atlas"));
    assert!(instanced_prim_wgsl().contains("sample_tier2"));
    assert!(instanced_prim_wgsl().contains("sample_tier2_dash"));
    assert!(instanced_prim_wgsl().contains("sample_glyph_rect"));
    assert!(instanced_prim_wgsl().contains("@binding(3)"));
    assert!(instanced_prim_wgsl().contains("@binding(4)"));
    assert!(instanced_prim_wgsl().contains("@binding(5)"));
    assert!(instanced_prim_wgsl().contains("@binding(6)"));
    assert!(instanced_prim_wgsl().contains("@binding(7)"));
    assert!(instanced_prim_wgsl().contains("kind == 1u"));
    assert!(
        instanced_prim_wgsl().contains("kind == 4u"),
        "ImageQuad brand mark path (x0137)"
    );
    assert!(instanced_prim_wgsl().contains("direct_number_code_uv"));
    assert!(instanced_prim_wgsl().contains("DIRECT_NUMBER_UV"));
    assert!(
        !instanced_prim_wgsl().contains("atlas_uv_for_slot"),
        "DirectNumber must use ATM2 tight UV, not CELL+/-PAD slot rect"
    );
    assert!(
        !instanced_prim_wgsl().contains("__DIRECT_NUMBER_UV_ARRAY__"),
        "UV marker must be replaced with bake metrics"
    );
    {
        use alchemy_ui_text::direct_number_code_uv;
        let uv0 = direct_number_code_uv(0);
        let lit = format!("{:.8}", uv0[0]);
        assert!(
            instanced_prim_wgsl().contains(&lit),
            "injected DirectNumber UV must match ATM2 digit 0"
        );
    }
    // No pixel-loop over prims (P5): fs_prim shades one prim_index only.
    let fs_prim = {
        let start = instanced_prim_wgsl()
            .find("fn fs_prim(")
            .expect("fs_prim fn");
        let rest = &instanced_prim_wgsl()[start..];
        let end = rest.find("\nfn ").unwrap_or(rest.len());
        &rest[..end]
    };
    assert!(
        !fs_prim.contains("prim_count") && !fs_prim.contains("loop {"),
        "fs_prim must not walk panel prims"
    );
    let sample_msdf_rect_fn = {
        let start = instanced_prim_wgsl()
            .find("fn sample_msdf_rect(")
            .expect("sample_msdf_rect fn");
        let rest = &instanced_prim_wgsl()[start..];
        let end = rest.find("\nfn ").unwrap_or(rest.len());
        &rest[..end]
    };
    assert!(
        sample_msdf_rect_fn.contains("vec2(local_uv.x, 1.0 - local_uv.y)"),
        "sample_msdf_rect must flip V for board y-up"
    );
    assert!(instanced_prim_wgsl().contains("textureSampleLevel"));
    assert!(
        !instanced_prim_wgsl().contains("textureSample(msdf_atlas"),
        "msdf must use textureSampleLevel, not textureSample"
    );
    let sample_msdf_fn = {
        let start = instanced_prim_wgsl()
            .find("fn sample_msdf(")
            .expect("sample_msdf fn");
        let rest = &instanced_prim_wgsl()[start..];
        let end = rest.find("\nfn ").unwrap_or(rest.len());
        &rest[..end]
    };
    assert!(
        !sample_msdf_fn.contains("fwidth("),
        "sample_msdf must not call fwidth (keep atlas AA contract; RoundedBox uses fwidth(d))"
    );
    use crate::spatial_lens::msdf::{
        atlas_aa_half_wgsl_const, atlas_ascii_base_wgsl_const, atlas_cell_wgsl_const,
        atlas_grid_wgsl_const, atlas_pad_wgsl_const, atlas_size_wgsl_const,
    };
    for lit in [
        atlas_size_wgsl_const(),
        atlas_cell_wgsl_const(),
        atlas_pad_wgsl_const(),
        atlas_grid_wgsl_const(),
        atlas_ascii_base_wgsl_const(),
        atlas_aa_half_wgsl_const(),
    ] {
        assert!(
            instanced_prim_wgsl().contains(&lit),
            "instanced_prim missing atlas contract literal `{lit}`"
        );
    }
    assert!(
        instanced_prim_wgsl().contains("fn sd_outlined_arc(")
            && instanced_prim_wgsl().contains("kind == 6u")
            && instanced_prim_wgsl().contains("unpack2x16unorm(prim.payload.z)"),
        "instanced_prim missing OutlinedArc (kind == 6u) SDF contract"
    );
}

#[test]
fn empty_lod0_skips_color_and_depth() {
    let empty = PanelDraw {
        storage_index: 0,
        lod_level: 0,
        prim_count: 0,
        world_pos: [0.0; 3],
        bake_slot: None,
    };
    assert!(!empty.draws_color());
    let lod2 = PanelDraw {
        storage_index: 1,
        lod_level: 2,
        prim_count: 0,
        world_pos: [0.0; 3],
        bake_slot: None,
    };
    assert!(lod2.draws_color());
    let lod1_ready = PanelDraw {
        storage_index: 2,
        lod_level: 1,
        prim_count: 0,
        world_pos: [0.0; 3],
        bake_slot: Some(0),
    };
    assert!(lod1_ready.draws_color());
    let lod1_empty = PanelDraw {
        storage_index: 3,
        lod_level: 1,
        prim_count: 0,
        world_pos: [0.0; 3],
        bake_slot: None,
    };
    assert!(!lod1_empty.draws_color());
}

#[test]
fn back_to_front_orders_far_first() {
    // Identity view: world Z == view Z; more negative = farther.
    let view = Mat4::IDENTITY;
    let panels = [
        PanelDraw {
            storage_index: 0,
            lod_level: 0,
            prim_count: 1,
            world_pos: [0.0, 0.0, -1.0], // near
            bake_slot: None,
        },
        PanelDraw {
            storage_index: 1,
            lod_level: 0,
            prim_count: 1,
            world_pos: [5.0, 0.0, -10.0], // far, offset on X (euclidean would still work;
            // view-Z is what we assert)
            bake_slot: None,
        },
        PanelDraw {
            storage_index: 2,
            lod_level: 0,
            prim_count: 1,
            world_pos: [0.0, 0.0, -4.0], // mid
            bake_slot: None,
        },
    ];
    let mut order = vec![0usize, 1, 2];
    sort_back_to_front_view_z(view, &panels, &mut order, &[]);
    assert_eq!(
        order,
        vec![1, 2, 0],
        "expected far(-10) → mid(-4) → near(-1) by view-space Z"
    );
    assert!(
        view_space_z(view, panels[order[0]].world_pos)
            < view_space_z(view, panels[order[1]].world_pos)
    );
    assert!(
        view_space_z(view, panels[order[1]].world_pos)
            < view_space_z(view, panels[order[2]].world_pos)
    );
}

#[test]
fn screen_space_override_sorts_nearest() {
    let view = Mat4::IDENTITY;
    // Screen-space must draw last even when its world_pos is farther than the other panel.
    let panels = [
        PanelDraw {
            storage_index: 0,
            lod_level: 0,
            prim_count: 1,
            world_pos: [0.0, 0.0, -20.0],
            bake_slot: None,
        },
        PanelDraw {
            storage_index: 1,
            lod_level: 0,
            prim_count: 1,
            world_pos: [0.0, 0.0, -1.0],
            bake_slot: None,
        },
    ];
    let screen = [true, false];
    let mut order = vec![0usize, 1];
    sort_back_to_front_view_z(view, &panels, &mut order, &screen);
    assert_eq!(
        order,
        vec![1, 0],
        "screen-space draws after world even if world_pos is farther"
    );
}

#[test]
fn screen_space_panels_sort_explicitly_by_storage_index() {
    let view = Mat4::IDENTITY;
    // Static layer (storage 1) must draw before HUD overlay (storage 2) even if world_pos differs.
    let panels = [
        PanelDraw {
            storage_index: 2,
            lod_level: 0,
            prim_count: 10,
            world_pos: [0.0, 0.0, -50.0],
            bake_slot: None,
        },
        PanelDraw {
            storage_index: 0,
            lod_level: 0,
            prim_count: 1,
            world_pos: [0.0, 0.0, -1.0],
            bake_slot: None,
        },
        PanelDraw {
            storage_index: 1,
            lod_level: 0,
            prim_count: 0,
            world_pos: [0.0, 0.0, -2.0],
            bake_slot: None,
        },
    ];
    let screen = [false, true, true];
    let mut order = vec![0usize, 1, 2];
    sort_back_to_front_view_z(view, &panels, &mut order, &screen);
    let storage_order: Vec<u32> = order.iter().map(|&i| panels[i].storage_index).collect();
    assert_eq!(
        storage_order,
        vec![0, 1, 2],
        "world (0) first, then screen panels in ascending storage_index (1 -> 2)"
    );
}

#[test]
fn surface_cache_dims_and_key_matching_cover_boundaries() {
    assert_eq!(clamp_surface_cache_dims(0, 540), None);
    assert_eq!(clamp_surface_cache_dims(960, 0), None);
    assert_eq!(clamp_surface_cache_dims(960, 540), Some((960, 540)));
    assert_eq!(
        clamp_surface_cache_dims(8192, 5000),
        Some((SURFACE_CACHE_MAX_EDGE, SURFACE_CACHE_MAX_EDGE))
    );

    let key = SurfaceCacheKey {
        content_id: 1,
        epoch_a: 2,
        epoch_b: 3,
        width: 960,
        height: 540,
    };
    assert!(
        !surface_cache_slot_matches(None, key),
        "invalidated / empty cache never hits"
    );
    assert!(surface_cache_slot_matches(Some((key, 960, 540)), key));
    assert!(
        !surface_cache_slot_matches(Some((key, 1920, 1080)), key),
        "backing texture size mismatch must miss"
    );
    assert!(
        !surface_cache_slot_matches(
            Some((key, 960, 540)),
            SurfaceCacheKey { epoch_a: 99, ..key }
        ),
        "epoch change must miss"
    );
    let oversized = SurfaceCacheKey {
        width: 8192,
        height: 5000,
        ..key
    };
    assert!(surface_cache_slot_matches(
        Some((oversized, SURFACE_CACHE_MAX_EDGE, SURFACE_CACHE_MAX_EDGE)),
        oversized
    ));
    let zero_w = SurfaceCacheKey { width: 0, ..key };
    assert!(!surface_cache_slot_matches(Some((zero_w, 0, 540)), zero_w));
}
