//! Unit tests for s-1044 lilToon texture slots: WGSL `@group(1)` layout parity,
//! `ToonBindGroupCacheIndex` zero per-frame recreation, GLB `baseColorTexture` Toon routing,
//! 1×1 default fallbacks, and degenerate-tangent non-NaN TBN math.

use std::collections::{BTreeMap, HashSet};

use alchemy_shared_sim::TextureColorSpace;
use glam::{Vec3, Vec4};

use crate::material::{LilToonTextureSlots, TextureCacheKey};

use super::gpu::{
    resolve_toon_bind_group_key, static_mesh_draw_base_color, ToonBindGroupCacheIndex,
};

#[test]
fn toon_shader_group1_bindings_match_all_texture_slots_and_validate() {
    use wgpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
        AddressSpace, ImageDimension, TypeInner,
    };

    let toon = match wgsl::parse_str(include_str!("../shader_toon.wgsl")) {
        Ok(m) => m,
        Err(err) => panic!("shader_toon.wgsl failed to parse: {err}"),
    };
    if let Err(err) = Validator::new(ValidationFlags::all(), Capabilities::all()).validate(&toon) {
        panic!("shader_toon.wgsl failed validation: {err}");
    }

    let mut group1: BTreeMap<u32, String> = BTreeMap::new();
    for (_, gv) in toon.global_variables.iter() {
        let Some(b) = gv.binding.as_ref() else {
            continue;
        };
        if b.group != 1 {
            continue;
        }
        let kind = match (&gv.space, &toon.types[gv.ty].inner) {
            (AddressSpace::Uniform, _) => "uniform".to_string(),
            (AddressSpace::Handle, TypeInner::Sampler { .. }) => "sampler".to_string(),
            (
                AddressSpace::Handle,
                TypeInner::Image {
                    dim: ImageDimension::D2,
                    ..
                },
            ) => "texture_2d".to_string(),
            other => format!("unexpected:{other:?}"),
        };
        group1.insert(b.binding, kind);
    }

    let expected: BTreeMap<u32, String> = [
        (0, "texture_2d"),
        (1, "sampler"),
        (2, "uniform"),
        (3, "texture_2d"),
        (4, "texture_2d"),
        (5, "texture_2d"),
        (6, "texture_2d"),
        (7, "texture_2d"),
        (8, "texture_2d"),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_string()))
    .collect();

    assert_eq!(
        group1, expected,
        "shader_toon.wgsl @group(1) must match toon_pipeline.rs bindings 0..=8"
    );
}

#[test]
fn toon_bind_group_cache_reuses_entries_without_per_frame_recreation() {
    let base_key = TextureCacheKey::new([0x11; 32], TextureColorSpace::Srgb);
    let norm_key = TextureCacheKey::new([0x22; 32], TextureColorSpace::Linear);
    let mut resident = HashSet::new();
    resident.insert(base_key);
    resident.insert(norm_key);

    let slots = LilToonTextureSlots {
        base_color: Some(base_key),
        normal: Some(norm_key),
        ..Default::default()
    };

    let mut cache: ToonBindGroupCacheIndex<&'static str> = ToonBindGroupCacheIndex::new(16);
    for _frame in 0..30 {
        let Some(key) = resolve_toon_bind_group_key(slots, |k| resident.contains(k), 0, 1) else {
            panic!("expected non-default bind group key for resident slots");
        };
        let bg = cache.get_or_insert_with(key, || "bg-1");
        assert_eq!(bg, Some(&"bg-1"));
    }
    assert_eq!(cache.len(), 1);
    assert_eq!(
        cache.create_count(),
        1,
        "steady frames must never recreate cached bind groups"
    );

    // GLB-backed entry coexists and is selectively purged by invalidate_glb_meshes.
    let Some(glb_key) =
        resolve_toon_bind_group_key(LilToonTextureSlots::default(), |_| false, 7, 1)
    else {
        panic!("expected GLB key when glb_base_color_id != 0");
    };
    cache.get_or_insert_with(glb_key, || "bg-glb");
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.create_count(), 2);

    cache.invalidate_glb_meshes();
    assert_eq!(cache.len(), 1);
    assert!(cache.get(&glb_key).is_none());

    // Bumping texture_cache_gen clears stale entries and rebuilds once.
    let Some(gen2_key) = resolve_toon_bind_group_key(slots, |k| resident.contains(k), 0, 2) else {
        panic!("expected gen2 key");
    };
    cache.get_or_insert_with(gen2_key, || "bg-gen2");
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.create_count(), 3);

    // Mid-frame saturation must preserve earlier Phase-1 entries (returns None for overflow)
    // and only clear on the next frame boundary (`begin_frame`).
    let mut small = ToonBindGroupCacheIndex::<&'static str>::new(2);
    let k1 = resolve_toon_bind_group_key(LilToonTextureSlots::default(), |_| false, 1, 0)
        .unwrap_or_else(|| panic!("expected key 1"));
    let k2 = resolve_toon_bind_group_key(LilToonTextureSlots::default(), |_| false, 2, 0)
        .unwrap_or_else(|| panic!("expected key 2"));
    let k3 = resolve_toon_bind_group_key(LilToonTextureSlots::default(), |_| false, 3, 0)
        .unwrap_or_else(|| panic!("expected key 3"));
    assert_eq!(small.get_or_insert_with(k1, || "v1"), Some(&"v1"));
    assert_eq!(small.get_or_insert_with(k2, || "v2"), Some(&"v2"));
    assert_eq!(small.get_or_insert_with(k3, || "v3"), None);
    assert_eq!(small.get(&k1), Some(&"v1"));
    assert_eq!(small.get(&k2), Some(&"v2"));
    small.begin_frame();
    assert_eq!(small.len(), 0);
    assert_eq!(small.get_or_insert_with(k3, || "v3"), Some(&"v3"));
}

#[test]
fn static_mesh_glb_base_color_and_texture2d_priority_and_fallback() {
    let mat_tex = TextureCacheKey::new([0xAA; 32], TextureColorSpace::Srgb);
    let mut resident = HashSet::new();

    // 1) All unset & no GLB texture -> None (hits toon_default_bg directly).
    assert_eq!(
        resolve_toon_bind_group_key(LilToonTextureSlots::default(), |_| false, 0, 0),
        None
    );

    // 2) Unloaded Texture2D & no GLB texture -> None (falls back to 1x1 defaults).
    let with_unloaded = LilToonTextureSlots {
        base_color: Some(mat_tex),
        ..Default::default()
    };
    assert_eq!(
        resolve_toon_bind_group_key(with_unloaded, |k| resident.contains(k), 0, 0),
        None
    );

    // 3) Unset/unloaded BaseColorTex + StaticMesh GLB baseColorTexture -> binds GLB texture.
    let Some(glb_only) =
        resolve_toon_bind_group_key(with_unloaded, |k| resident.contains(k), 42, 0)
    else {
        panic!("expected GLB baseColorTexture key for Toon StaticMesh");
    };
    assert_eq!(glb_only.glb_base_color_id, 42);
    assert_eq!(glb_only.slots.base_color, None);

    // 4) Once Texture2D BaseColorTex is resident, it takes precedence over GLB baseColorTexture.
    resident.insert(mat_tex);
    let Some(mat_wins) =
        resolve_toon_bind_group_key(with_unloaded, |k| resident.contains(k), 42, 1)
    else {
        panic!("expected material BaseColorTex key");
    };
    assert_eq!(mat_wins.glb_base_color_id, 0);
    assert_eq!(mat_wins.slots.base_color, Some(mat_tex));

    // 5) Draw base color override: Toon StaticMesh with GLB texture or resident BaseColorTex uses white.
    let wire = [0.2, 0.4, 0.6, 1.0];
    assert_eq!(
        static_mesh_draw_base_color(false, true, false, wire),
        [1.0, 1.0, 1.0, 1.0]
    );
    assert_eq!(
        static_mesh_draw_base_color(false, false, true, wire),
        [1.0, 1.0, 1.0, 1.0]
    );
    assert_eq!(static_mesh_draw_base_color(true, true, true, wire), wire);
    assert_eq!(static_mesh_draw_base_color(false, false, false, wire), wire);
}

/// CPU mirror of `apply_tangent_normal` in `shader_toon.wgsl` for degenerate-tangent non-NaN tests.
fn apply_tangent_normal_ref(
    geom_n: Vec3,
    world_tangent: Vec4,
    normal_sample: Vec3,
    normal_scale: f32,
) -> Vec3 {
    let safe_normalize = |v: Vec3| -> Vec3 {
        let len2 = v.dot(v);
        if !len2.is_finite() || len2 < 1e-12 {
            Vec3::Y
        } else {
            v * len2.sqrt().recip()
        }
    };
    let n_base = safe_normalize(geom_n);
    let scale = normal_scale.clamp(0.0, 2.0);
    if scale <= 1e-6 || world_tangent.w.abs() < 0.5 {
        return n_base;
    }
    let t_raw = world_tangent.truncate();
    let t_ortho = t_raw - n_base * n_base.dot(t_raw);
    let t_len2 = t_ortho.dot(t_ortho);
    if !t_len2.is_finite() || t_len2 < 1e-12 {
        return n_base;
    }
    let t = t_ortho * t_len2.sqrt().recip();
    let handedness = if world_tangent.w < 0.0 { -1.0 } else { 1.0 };
    let b_raw = n_base.cross(t) * handedness;
    let b_len2 = b_raw.dot(b_raw);
    if !b_len2.is_finite() || b_len2 < 1e-12 {
        return n_base;
    }
    let b = b_raw * b_len2.sqrt().recip();
    let ts_x = (normal_sample.x * 2.0 - 1.0) * scale;
    let ts_y = (normal_sample.y * 2.0 - 1.0) * scale;
    let ts_z = (normal_sample.z * 2.0 - 1.0).max(1e-4);
    safe_normalize(t * ts_x + b * ts_y + n_base * ts_z)
}

#[test]
fn degenerate_tangents_and_flat_normal_never_produce_nan() {
    let flat_normal_sample = Vec3::new(128.0 / 255.0, 128.0 / 255.0, 1.0);
    let tilted_sample = Vec3::new(0.9, 0.2, 0.8);
    let extreme_zero_sample = Vec3::ZERO;

    let cases = [
        // Zero tangent (degenerate)
        (Vec3::Y, Vec4::ZERO, tilted_sample, 1.0, Vec3::Y),
        // Parallel tangent to normal (Gram-Schmidt collapses to zero)
        (
            Vec3::Y,
            Vec4::new(0.0, 1.0, 0.0, 1.0),
            tilted_sample,
            1.5,
            Vec3::Y,
        ),
        // Zero handedness w = 0
        (
            Vec3::Z,
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            tilted_sample,
            1.0,
            Vec3::Z,
        ),
        // Zero normal scale
        (
            Vec3::Z,
            Vec4::new(1.0, 0.0, 0.0, 1.0),
            tilted_sample,
            0.0,
            Vec3::Z,
        ),
        // Zero geometric normal falls back to +Y
        (Vec3::ZERO, Vec4::ZERO, extreme_zero_sample, 2.0, Vec3::Y),
    ];

    for (geom_n, tangent, sample, scale, expected) in cases {
        let out = apply_tangent_normal_ref(geom_n, tangent, sample, scale);
        assert!(
            out.is_finite(),
            "output must be finite for tangent={tangent:?}"
        );
        assert!(
            (out.length() - 1.0).abs() < 1e-5,
            "output must be unit length: {out:?}"
        );
        assert!(
            out.distance(expected) < 1e-5,
            "expected fallback {expected:?}, got {out:?}"
        );
    }

    // Vertex-stage transform_world_tangent mirror: handedness == 0.0 must stay degenerate (w == 0.0).
    let transform_world_tangent_ref = |tangent: Vec4| -> Vec4 {
        let t_raw = tangent.truncate();
        let t_len2 = t_raw.dot(t_raw);
        if t_len2 < 1e-12 || tangent.w.abs() < 0.5 {
            return Vec4::ZERO;
        }
        let handedness = if tangent.w < 0.0 { -1.0 } else { 1.0 };
        (t_raw * t_len2.sqrt().recip()).extend(handedness)
    };
    let zero_w_world = transform_world_tangent_ref(Vec4::new(1.0, 0.0, 0.0, 0.0));
    assert_eq!(zero_w_world, Vec4::ZERO);
    let zero_w_out = apply_tangent_normal_ref(Vec3::Z, zero_w_world, tilted_sample, 1.0);
    assert!(zero_w_out.distance(Vec3::Z) < 1e-5);

    // Valid TBN + 1x1 flat normal [128/255, 128/255, 1.0] preserves geometric normal closely.
    let flat_out = apply_tangent_normal_ref(
        Vec3::Z,
        Vec4::new(1.0, 0.0, 0.0, 1.0),
        flat_normal_sample,
        1.0,
    );
    assert!(flat_out.is_finite());
    assert!(
        flat_out.dot(Vec3::Z) > 0.999,
        "flat normal must preserve geometric normal: {flat_out:?}"
    );

    // Valid TBN + tilted normal perturbs along tangent and remains finite & unit length.
    let perturbed =
        apply_tangent_normal_ref(Vec3::Z, Vec4::new(1.0, 0.0, 0.0, 1.0), tilted_sample, 1.0);
    assert!(perturbed.is_finite());
    assert!((perturbed.length() - 1.0).abs() < 1e-5);
    assert!(perturbed.x > 0.5, "expected +X perturbation: {perturbed:?}");
}

#[test]
fn matcap_texture_slot_routes_through_toon_bind_group_cache() {
    let mc_key = TextureCacheKey::new([0x77; 32], TextureColorSpace::Srgb);
    let mut resident = HashSet::new();
    let slots = LilToonTextureSlots {
        matcap: Some(mc_key),
        ..Default::default()
    };

    // Unloaded MatCapTex falls back cleanly to None (toon_default_bg).
    assert_eq!(
        resolve_toon_bind_group_key(slots, |k| resident.contains(k), 0, 1),
        None
    );

    // Once resident, MatCapTex produces a non-default cached bind group key.
    resident.insert(mc_key);
    let Some(key) = resolve_toon_bind_group_key(slots, |k| resident.contains(k), 0, 1) else {
        panic!("expected non-default bind group key for resident MatCapTex");
    };
    assert_eq!(key.slots.matcap, Some(mc_key));
    assert_eq!(key.glb_base_color_id, 0);
}

#[test]
fn rim_matcap_3modes_and_toon_specular_linear_math_stay_finite_and_distinct() {
    let smoothstep = |edge0: f32, edge1: f32, x: f32| -> f32 {
        let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };

    // Backlight rim mask: backlight (dir_l = -v) yields 1.0; frontlight (dir_l = v) yields 0.0.
    let v = Vec3::Z;
    let backlight_dir = -Vec3::Z;
    let frontlight_dir = Vec3::Z;
    let bl_back = ((-v).dot(backlight_dir) * 0.5 + 0.5).clamp(0.0, 1.0);
    let bl_front = ((-v).dot(frontlight_dir) * 0.5 + 0.5).clamp(0.0, 1.0);
    assert!((bl_back - 1.0).abs() < 1e-6);
    assert!(bl_front.abs() < 1e-6);

    // Rim step with border=0.0, blur=1.0 produces 0 at center (ndotv=1) and 1 at grazing (ndotv=0).
    let rim_center = smoothstep(0.0, 1.0, (1.0_f32 - 1.0).max(0.0).powf(4.0));
    let rim_edge = smoothstep(0.0, 1.0, (1.0_f32 - 0.0).max(0.0).powf(4.0));
    assert_eq!(rim_center, 0.0);
    assert_eq!(rim_edge, 1.0);

    // MatCap 3 blend modes (Add / Multiply / Screen) in Linear space are distinct and HDR-safe.
    let blend_matcap = |color: Vec3, mc: Vec3, mode: f32, strength: f32, mask: f32| -> Vec3 {
        let eff = (strength * mask).clamp(0.0, 2.0);
        let w = eff.clamp(0.0, 1.0);
        let mc_pos = mc.max(Vec3::ZERO);
        if mode > 0.5 && mode < 1.5 {
            color.lerp(color * mc_pos, w)
        } else if (1.5..2.5).contains(&mode) {
            let base_ldr = color.clamp(Vec3::ZERO, Vec3::ONE);
            let hdr_excess = (color - base_ldr).max(Vec3::ZERO);
            let mc_ldr = mc_pos.clamp(Vec3::ZERO, Vec3::ONE);
            let screened = Vec3::ONE - (Vec3::ONE - base_ldr) * (Vec3::ONE - mc_ldr) + hdr_excess;
            color.lerp(screened, w)
        } else {
            color + mc_pos * eff
        }
    };

    let base = Vec3::new(0.4, 0.5, 0.6);
    let mc = Vec3::new(0.5, 0.5, 0.5);
    let add = blend_matcap(base, mc, 0.0, 1.0, 1.0);
    let mul = blend_matcap(base, mc, 1.0, 1.0, 1.0);
    let scr = blend_matcap(base, mc, 2.0, 1.0, 1.0);
    let unknown_fallback = blend_matcap(base, mc, 99.0, 1.0, 1.0);
    assert!((add - Vec3::new(0.9, 1.0, 1.1)).length() < 1e-5);
    assert!((mul - Vec3::new(0.2, 0.25, 0.3)).length() < 1e-5);
    assert!((scr - Vec3::new(0.7, 0.75, 0.8)).length() < 1e-5);
    assert!((unknown_fallback - add).length() < 1e-5);

    // HDR Screen mode never darkens or produces NaN when base > 1.0.
    let hdr_base = Vec3::new(2.5, 0.5, 0.0);
    let hdr_scr = blend_matcap(hdr_base, mc, 2.0, 1.0, 1.0);
    assert!(hdr_scr.is_finite());
    assert!(hdr_scr.x >= hdr_base.x);

    // Toon Specular: degenerate opposite dir_l + v = 0 stays finite via safe_normalize.
    let zero_sum = Vec3::Z + (-Vec3::Z);
    let h = if zero_sum.length_squared() < 1e-12 {
        Vec3::Y
    } else {
        zero_sum.normalize()
    };
    let ndoth = Vec3::Y.dot(h).clamp(0.0, 1.0);
    let spec_step = smoothstep(0.45, 0.55, ndoth);
    assert!(spec_step.is_finite());
    assert_eq!(spec_step, 1.0);
}
