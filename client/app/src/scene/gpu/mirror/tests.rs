use alchemy_shared_sim::{LilToonCullMode, PlanarMirrorLayerMode, PlanarMirrorView};
use glam::{Mat4, Quat, Vec3};

use crate::scene::EntityPose;

use super::gpu::SHADER_MIRROR_SURFACE_WGSL;
use super::math::{
    compute_mirror_rtt_dims, distance_sq_to_quad, invert_cull_mode, oblique_near_plane_proj_wgpu,
    plane_reflection_matrix, quad_in_view_frustum, select_active_mirror, MirrorCandidate,
    MIRROR_MAX_RTT_DIM, MIRROR_MIN_RTT_DIM,
};

fn standing_mirror_pose(pos: Vec3) -> EntityPose {
    let rot = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    EntityPose {
        x: pos.x,
        y: pos.y,
        z: pos.z,
        qx: rot.x,
        qy: rot.y,
        qz: rot.z,
        qw: rot.w,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        ..Default::default()
    }
}

fn default_mirror_view() -> PlanarMirrorView {
    PlanarMirrorView {
        max_distance: 10.0,
        resolution_scale: 0.5,
        layer_mode: PlanarMirrorLayerMode::AvatarsOnly,
    }
}

#[test]
fn mirror_surface_wgsl_passes_naga_validation() -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(SHADER_MIRROR_SURFACE_WGSL).map_err(|err| {
        format!(
            "WGSL parse failed: {}",
            err.emit_to_string(SHADER_MIRROR_SURFACE_WGSL)
        )
    })?;
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .map_err(|err| format!("WGSL naga validation failed: {err}"))?;
    for entry in ["vs_main", "fs_main"] {
        if !module.entry_points.iter().any(|ep| ep.name == entry) {
            return Err(format!("missing entry point `{entry}`"));
        }
    }
    Ok(())
}

#[test]
fn householder_reflection_is_involutory_with_negative_determinant() {
    let origin = Vec3::new(-2.4, 1.25, 3.0);
    let normal = Vec3::new(0.0, 0.0, 1.0);
    let r = match plane_reflection_matrix(origin, normal) {
        Some(m) => m,
        None => panic!("expected valid reflection matrix"),
    };

    assert!((r.determinant() + 1.0).abs() < 1e-5);
    let rr = r * r;
    for col in 0..4 {
        let diff = (rr.col(col) - Mat4::IDENTITY.col(col)).length();
        assert!(diff < 1e-5, "R*R != I at col {col}: diff={diff}");
    }

    // Point on plane stays fixed.
    let on_plane = Vec3::new(-1.0, 2.0, 3.0);
    assert!(((r * on_plane.extend(1.0)).truncate() - on_plane).length() < 1e-5);

    // Point 2m in front of z=3 reflects to z=1.
    let in_front = Vec3::new(0.5, 1.6, 5.0);
    let reflected = (r * in_front.extend(1.0)).truncate();
    assert!((reflected - Vec3::new(0.5, 1.6, 1.0)).length() < 1e-5);
}

#[test]
fn oblique_near_plane_clips_behind_mirror_and_preserves_front_reflection() {
    let cam = Vec3::new(0.0, 1.6, 6.0);
    let main_view = Mat4::look_at_rh(cam, Vec3::new(0.0, 1.6, 0.0), Vec3::Y);
    let main_proj = Mat4::perspective_rh(70.0_f32.to_radians(), 16.0 / 9.0, 0.05, 1000.0);
    let plane_origin = Vec3::new(0.0, 1.25, 3.0);
    let plane_normal = Vec3::Z;

    let reflection = match plane_reflection_matrix(plane_origin, plane_normal) {
        Some(m) => m,
        None => panic!("expected valid reflection matrix"),
    };
    let mirror_view = main_view * reflection;
    let mirror_proj =
        oblique_near_plane_proj_wgpu(main_proj, main_view, plane_origin, plane_normal);
    let mirror_vp = mirror_proj * mirror_view;

    // Point on the mirror plane maps to wgpu near plane z_ndc == 0.
    let on_plane_clip = mirror_vp * Vec3::new(0.0, 1.6, 3.0).extend(1.0);
    let on_plane_ndc_z = on_plane_clip.z / on_plane_clip.w;
    assert!(
        on_plane_ndc_z.abs() < 1e-4,
        "mirror plane must sit at z_ndc=0, got {on_plane_ndc_z}"
    );

    // Avatar in front of mirror (z=5) reflects behind mirror (z=1) → strictly inside [0, 1].
    let front_clip = mirror_vp * Vec3::new(0.0, 1.6, 5.0).extend(1.0);
    let front_ndc_z = front_clip.z / front_clip.w;
    assert!(
        front_ndc_z > 0.0 && front_ndc_z < 1.0,
        "front avatar must survive oblique clip, got z_ndc={front_ndc_z}"
    );

    // Object behind the mirror (z=2) reflects in front of mirror (z=4) → clipped (z_ndc < 0).
    let behind_clip = mirror_vp * Vec3::new(0.0, 1.6, 2.0).extend(1.0);
    let behind_ndc_z = behind_clip.z / behind_clip.w;
    assert!(
        behind_ndc_z < 0.0,
        "behind-mirror object must be clipped (z_ndc < 0), got {behind_ndc_z}"
    );

    // Screen-space projection of a point on the mirror plane matches main camera NDC exactly.
    let main_vp = main_proj * main_view;
    let sample_pt = Vec3::new(-0.5, 1.4, 3.0).extend(1.0);
    let main_clip = main_vp * sample_pt;
    let mir_clip = mirror_vp * sample_pt;
    let main_xy = Vec3::new(main_clip.x / main_clip.w, main_clip.y / main_clip.w, 0.0);
    let mir_xy = Vec3::new(mir_clip.x / mir_clip.w, mir_clip.y / mir_clip.w, 0.0);
    assert!(
        (main_xy - mir_xy).length() < 1e-5,
        "mirror plane NDC must match main camera NDC: main={main_xy:?}, mir={mir_xy:?}"
    );
}

#[test]
fn invert_cull_mode_swaps_front_and_back_only() {
    assert_eq!(invert_cull_mode(LilToonCullMode::Off), LilToonCullMode::Off);
    assert_eq!(
        invert_cull_mode(LilToonCullMode::Back),
        LilToonCullMode::Front
    );
    assert_eq!(
        invert_cull_mode(LilToonCullMode::Front),
        LilToonCullMode::Back
    );
}

#[test]
fn rtt_dimensions_respect_scale_and_hard_caps() {
    assert_eq!(compute_mirror_rtt_dims(1920, 1080, 0.5), (960, 540));
    assert_eq!(
        compute_mirror_rtt_dims(3840, 2160, 1.0),
        (MIRROR_MAX_RTT_DIM, 576)
    );
    assert_eq!(
        compute_mirror_rtt_dims(100, 100, 0.125),
        (MIRROR_MIN_RTT_DIM, MIRROR_MIN_RTT_DIM)
    );
    assert_eq!(compute_mirror_rtt_dims(1280, 720, f32::NAN), (640, 360));
}

#[test]
fn select_active_mirror_culls_backface_distance_frustum_and_picks_nearest_one() {
    let cam = Vec3::new(0.0, 1.6, 6.0);
    let main_view = Mat4::look_at_rh(cam, Vec3::new(0.0, 1.6, 0.0), Vec3::Y);
    let main_proj = Mat4::perspective_rh(70.0_f32.to_radians(), 16.0 / 9.0, 0.05, 1000.0);

    let near = MirrorCandidate {
        entity_id: 22,
        pose: standing_mirror_pose(Vec3::new(-2.4, 1.25, 3.0)),
        width: 2.2,
        depth: 2.5,
        view: default_mirror_view(),
    };
    let far = MirrorCandidate {
        entity_id: 23,
        pose: standing_mirror_pose(Vec3::new(0.0, 1.25, 0.5)),
        width: 2.2,
        depth: 2.5,
        view: default_mirror_view(),
    };
    let selected = match select_active_mirror(&[far, near], main_view, main_proj, cam, (1920, 1080))
    {
        Some(a) => a,
        None => panic!("expected nearest visible mirror to be selected"),
    };
    assert_eq!(selected.entity_id, 22);
    assert_eq!((selected.rtt_width, selected.rtt_height), (960, 540));

    // Back-facing camera (behind z=3.0) must deactivate the mirror.
    let behind_cam = Vec3::new(-2.4, 1.6, 1.0);
    let behind_view = Mat4::look_at_rh(behind_cam, Vec3::new(-2.4, 1.6, 5.0), Vec3::Y);
    assert!(
        select_active_mirror(&[near], behind_view, main_proj, behind_cam, (1920, 1080)).is_none()
    );

    // Beyond max_distance must deactivate.
    let distant_cam = Vec3::new(-2.4, 1.6, 20.0);
    let distant_view = Mat4::look_at_rh(distant_cam, Vec3::new(-2.4, 1.6, 3.0), Vec3::Y);
    assert!(
        select_active_mirror(&[near], distant_view, main_proj, distant_cam, (1920, 1080)).is_none()
    );

    // Looking away (frustum cull) must deactivate.
    let away_view = Mat4::look_at_rh(cam, Vec3::new(0.0, 1.6, 20.0), Vec3::Y);
    assert!(select_active_mirror(&[near], away_view, main_proj, cam, (1920, 1080)).is_none());

    // Oversized quad dimensions (exceeding `DRAW_SAFE_MAX_ABS_SCALE`) must be rejected so they
    // never steal the single active mirror slot from a valid mirror.
    let oversized = MirrorCandidate {
        entity_id: 21,
        pose: standing_mirror_pose(Vec3::new(-2.4, 1.25, 4.0)),
        width: 1.0e4,
        depth: 2.5,
        view: default_mirror_view(),
    };
    // Single-axis negative scale flips quad winding and must also be rejected fail-closed.
    let mut flipped_pose = standing_mirror_pose(Vec3::new(-2.4, 1.25, 4.2));
    flipped_pose.sx = -1.0;
    let flipped = MirrorCandidate {
        entity_id: 20,
        pose: flipped_pose,
        width: 2.2,
        depth: 2.5,
        view: default_mirror_view(),
    };
    let fallback = match select_active_mirror(
        &[oversized, flipped, near],
        main_view,
        main_proj,
        cam,
        (1920, 1080),
    ) {
        Some(a) => a,
        None => panic!("valid mirror must still be selected when invalid candidates are closer"),
    };
    assert_eq!(fallback.entity_id, 22);
}

#[test]
fn distance_sq_and_frustum_helpers_handle_edges() {
    let pose = standing_mirror_pose(Vec3::new(0.0, 1.25, 3.0));
    // Point directly in front of the right edge (x = +1.1, y = 1.25, z = 4.0) is 1.0m away.
    let d_sq = distance_sq_to_quad(Vec3::new(1.1, 1.25, 4.0), pose, 2.2, 2.5);
    assert!((d_sq - 1.0).abs() < 1e-5);

    let view = Mat4::look_at_rh(Vec3::new(0.0, 1.6, 6.0), Vec3::new(0.0, 1.6, 0.0), Vec3::Y);
    let proj = Mat4::perspective_rh(70.0_f32.to_radians(), 16.0 / 9.0, 0.05, 1000.0);
    let model = Mat4::from_scale_rotation_translation(
        Vec3::new(2.2, 1.0, 2.5),
        pose.rotation(),
        pose.position(),
    );
    assert!(quad_in_view_frustum(proj * view, model));
    // Non-finite clip coordinates must fail closed (never treated as visible).
    assert!(!quad_in_view_frustum(
        Mat4::from_cols_array(&[f32::NAN; 16]),
        model
    ));

    let srgb_clear = super::math::mirror_clear_color(wgpu::TextureFormat::Bgra8UnormSrgb);
    let linear_clear = super::math::mirror_clear_color(wgpu::TextureFormat::Bgra8Unorm);
    assert!(linear_clear.r > srgb_clear.r && linear_clear.g > srgb_clear.g);
}
