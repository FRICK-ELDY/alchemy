use super::mesh_gpu::*;
use super::pose_uniforms::*;
use super::shared_state::*;
use super::*;

#[cfg(test)]
mod uniforms_layout_tests {
    use super::Uniforms;

    #[test]
    fn uniforms_match_wgsl_uniform_stride() {
        // view_proj(64)+color(16)+scale_mul+pack(16)+extra_rot(16)+model(64)+opacity(16)+camera_pos(16)
        assert_eq!(std::mem::size_of::<Uniforms>(), 208);
        assert_eq!(std::mem::align_of::<Uniforms>(), 4);
        assert_eq!(std::mem::offset_of!(Uniforms, camera_pos), 192);
    }

    #[test]
    fn camera_pos_falls_back_to_origin_on_non_finite() {
        let u_valid = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_camera_pos(glam::Vec3::new(1.0, 2.0, -3.0));
        assert_eq!(u_valid.camera_pos, [1.0, 2.0, -3.0, 0.0]);

        let u_nan = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_camera_pos(glam::Vec3::new(f32::NAN, 1.0, 0.0));
        assert_eq!(u_nan.camera_pos, [0.0, 0.0, 0.0, 0.0]);

        let u_inf = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_camera_pos(glam::Vec3::new(0.0, f32::INFINITY, 0.0));
        assert_eq!(u_inf.camera_pos, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn mesh_vertex_layout_matches_wgsl_attributes() {
        // position(12) + normal(12) + tangent(16) + uv0(8) = 48 bytes
        assert_eq!(std::mem::size_of::<super::MeshVertex>(), 48);
        assert_eq!(std::mem::align_of::<super::MeshVertex>(), 4);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, position), 0);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, normal), 12);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, tangent), 24);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, uv0), 40);
    }

    #[test]
    fn unit_cube_mesh_has_per_face_normals() {
        let (verts, indices) = super::unit_cube_mesh();
        assert_eq!(verts.len(), 24);
        assert_eq!(indices.len(), 36);
        for v in &verts {
            let n = v.normal;
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-5, "non-unit normal: {n:?}");
        }
    }

    #[test]
    fn encode_srgb_and_opacity_flags_are_independent() {
        let u = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_encode_srgb(true)
            .with_opacity(0.4);
        assert!((u.opacity[0] - 0.4).abs() < 1e-6);
        assert!((u.opacity[1] - 1.0).abs() < 1e-6);

        let u2 = u.with_encode_srgb(false);
        assert!((u2.opacity[0] - 0.4).abs() < 1e-6);
        assert!((u2.opacity[1] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn srgb_rgba_to_linear_handles_boundaries_and_non_finite() {
        let black = super::srgb_rgba_to_linear([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(black, [0.0, 0.0, 0.0, 1.0]);

        let white = super::srgb_rgba_to_linear([1.0, 1.0, 1.0, 0.5]);
        assert!((white[0] - 1.0).abs() < 1e-6);
        assert!((white[1] - 1.0).abs() < 1e-6);
        assert!((white[2] - 1.0).abs() < 1e-6);
        assert!((white[3] - 0.5).abs() < 1e-6);

        // Mid-gray 0.5 in sRGB is ~0.214041 in Linear (not 0.5).
        let mid = super::srgb_rgba_to_linear([0.5, 0.5, 0.5, 1.0]);
        assert!((mid[0] - 0.214_041_14).abs() < 1e-5);

        let bad = super::srgb_rgba_to_linear([f32::NAN, -1.0, 2.0, f32::INFINITY]);
        assert_eq!(bad[0], 0.0);
        assert_eq!(bad[1], 0.0);
        assert!((bad[2] - 1.0).abs() < 1e-6);
        assert_eq!(bad[3], 1.0);
    }

    /// The world shader must stay valid WGSL (no device needed): catches layout / syntax slips in
    /// the `opacity` dither without a GPU.
    #[test]
    fn world_shader_parses_and_validates() {
        use wgpu::naga::{
            front::wgsl,
            valid::{Capabilities, ValidationFlags, Validator},
        };
        let module = wgsl::parse_str(include_str!("../shader.wgsl")).expect("shader.wgsl parses");
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("shader.wgsl validates");
    }

    /// Standard Toon + Outline shader (R1-3) must stay valid WGSL and share `@group(0)` and
    /// `@group(2)` (`FrameLights`) bindings verbatim with PBS (`shader.wgsl`).
    #[test]
    fn toon_shader_parses_and_shares_frame_lights_bindings() {
        use std::collections::BTreeSet;
        use wgpu::naga::{
            front::wgsl,
            valid::{Capabilities, ValidationFlags, Validator},
        };
        let pbs = wgsl::parse_str(include_str!("../shader.wgsl")).expect("shader.wgsl parses");
        let toon =
            wgsl::parse_str(include_str!("../shader_toon.wgsl")).expect("shader_toon.wgsl parses");
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&toon)
            .expect("shader_toon.wgsl validates");

        let entry_names: BTreeSet<&str> =
            toon.entry_points.iter().map(|e| e.name.as_str()).collect();
        for expected in ["vs_main", "fs_toon", "vs_outline", "fs_outline"] {
            assert!(
                entry_names.contains(expected),
                "shader_toon.wgsl missing entry point `{expected}`"
            );
        }

        let shared_bindings = |m: &wgpu::naga::Module| -> BTreeSet<(u32, u32, String)> {
            m.global_variables
                .iter()
                .filter_map(|(_, gv)| {
                    let b = gv.binding.as_ref()?;
                    if b.group == 0 || b.group == 2 {
                        Some((b.group, b.binding, format!("{:?}", gv.space)))
                    } else {
                        None
                    }
                })
                .collect()
        };
        assert_eq!(
            shared_bindings(&pbs),
            shared_bindings(&toon),
            "PBS and Toon must share @group(0) and @group(2) (FrameLights) bindings & address spaces"
        );
    }

    #[test]
    fn opacity_defaults_to_opaque_and_is_clamped_fail_closed() {
        use glam::Mat4;
        let base = Uniforms::with_model(Mat4::IDENTITY, Mat4::IDENTITY, [1.0; 4]);
        assert_eq!(base.opacity[0], 1.0);
        assert_eq!(base.with_opacity(0.25).opacity[0], 0.25);
        assert_eq!(base.with_opacity(7.0).opacity[0], 1.0);
        assert_eq!(base.with_opacity(-1.0).opacity[0], 0.0);
        assert_eq!(base.with_opacity(f32::NAN).opacity[0], 0.0, "NaN hides");
    }
}

#[cfg(test)]
mod draw_safe_pose_tests {
    use glam::Vec3;

    use super::{scale_mul_draw_safe, EntityPose};

    #[test]
    fn default_pose_is_draw_safe() {
        assert!(EntityPose::default().is_draw_safe());
    }

    #[test]
    fn rejects_non_finite_translation() {
        let mut p = EntityPose {
            y: f32::NAN,
            ..Default::default()
        };
        assert!(!p.is_draw_safe());
        p.y = f32::INFINITY;
        assert!(!p.is_draw_safe());
    }

    #[test]
    fn rejects_non_finite_rotation_or_scale() {
        let p = EntityPose {
            qw: f32::NAN,
            ..Default::default()
        };
        assert!(!p.is_draw_safe());
        let p = EntityPose {
            sx: f32::NAN,
            ..Default::default()
        };
        assert!(!p.is_draw_safe());
    }

    #[test]
    fn rejects_runaway_translation_and_scale() {
        let p = EntityPose {
            x: 1.0e5,
            ..Default::default()
        };
        assert!(!p.is_draw_safe());
        let p = EntityPose {
            sx: 1.0e4,
            ..Default::default()
        };
        assert!(!p.is_draw_safe());
    }

    #[test]
    fn zero_wire_scale_is_treated_as_identity_and_safe() {
        let p = EntityPose {
            sx: 0.0,
            sy: 0.0,
            sz: 0.0,
            ..Default::default()
        };
        assert!(p.is_draw_safe());
    }

    #[test]
    fn scale_mul_gate_rejects_non_finite_non_positive_and_runaway() {
        assert!(scale_mul_draw_safe(Vec3::splat(0.5)));
        assert!(!scale_mul_draw_safe(Vec3::ZERO));
        assert!(!scale_mul_draw_safe(Vec3::new(0.5, -0.5, 0.5)));
        assert!(!scale_mul_draw_safe(Vec3::splat(f32::NAN)));
        assert!(!scale_mul_draw_safe(Vec3::splat(1.0e4)));
    }
}

#[cfg(test)]
mod pending_world_mesh_tests {
    use super::PendingWorldMeshState;
    use crate::mesh::CpuMesh;

    fn tiny_mesh(radius: f32) -> CpuMesh {
        CpuMesh {
            positions: vec![[0.0, 0.0, 0.0]],
            normals: vec![crate::mesh::DEFAULT_NORMAL],
            tangents: vec![crate::mesh::DEFAULT_TANGENT],
            uv0: vec![[0.0, 0.0]],
            indices: vec![0, 0, 0],
            base_color: None,
            submeshes: Vec::new(),
            radius,
        }
    }

    #[test]
    fn upsert_keeps_sibling_blake3() {
        let mut state = PendingWorldMeshState::empty_shell();
        assert!(state.empty_shell);
        state.upsert("aa".into(), tiny_mesh(1.0));
        state.upsert("bb".into(), tiny_mesh(2.0));
        assert!(!state.empty_shell);
        assert_eq!(state.meshes.len(), 2);
        assert!((state.meshes["aa"].radius - 1.0).abs() < 1e-6);
        assert!((state.meshes["bb"].radius - 2.0).abs() < 1e-6);
    }

    #[test]
    fn clear_to_empty_shell_drops_all() {
        let mut state = PendingWorldMeshState::default();
        state.upsert("aa".into(), tiny_mesh(1.0));
        state.clear_to_empty_shell();
        assert!(state.empty_shell);
        assert!(state.meshes.is_empty());
    }

    #[test]
    fn clear_meshes_keep_session_shows_floor_path() {
        let mut state = PendingWorldMeshState::empty_shell();
        state.upsert("aa".into(), tiny_mesh(1.0));
        state.clear_meshes_keep_session();
        assert!(!state.empty_shell);
        assert!(state.meshes.is_empty());
    }

    #[test]
    fn s16_pending_world_mesh_over_budget_falls_back_to_cube() {
        let mut state = PendingWorldMeshState::empty_shell();
        state.budget = crate::asset_decode_budget::RoomAssetBudgetTracker::with_caps(
            10, 100, 1_000_000, 1_000_000,
        );
        // Tiny mesh (1 vertex <= 10) is accepted as-is.
        assert!(state
            .upsert_with_budget("ok".into(), tiny_mesh(1.5))
            .is_none());
        assert_eq!(state.meshes["ok"].positions.len(), 1);

        // Oversized mesh (20 vertices > 10) falls back to the placeholder unit cube.
        let mut heavy = tiny_mesh(2.0);
        heavy.positions = vec![[0.0; 3]; 20];
        let fallback_reason = state.upsert_with_budget("heavy".into(), heavy);
        assert!(fallback_reason.is_some());
        let fallback = &state.meshes["heavy"];
        let cube = crate::mesh::placeholder_error_mesh();
        assert_eq!(fallback.positions.len(), cube.positions.len());
        assert_eq!(fallback.indices.len(), cube.indices.len());
    }
}

#[cfg(test)]
mod eye_display_tests {
    use std::sync::Arc;

    use alchemy_shared_sim::bridge::EpochFaces;
    use alchemy_shared_sim::{EpochSheet, WorldTransformf64};

    use super::{
        default_eye_pose, desktop_camera_position, desktop_display_eye, eye_cache_hit,
        resolve_user_root_display_pose, CameraLook, DesktopPov, EntityPose, SceneGpu,
        DEFAULT_EYE_Y, DESKTOP_THIRD_PERSON_BACK, DESKTOP_THIRD_PERSON_UP, LOCAL_USER_ROOT_UNSET,
    };
    use crate::sync::epoch_mirror::{published_instant, EPOCH_FRAME_PERIOD};
    use crate::sync::epoch_view::build_display_frame;
    use glam::Vec3;

    fn mid_alpha_frame(entity_id: u32) -> Arc<crate::sync::epoch_view::DisplayFrame> {
        let mut prev = EpochSheet::with_capacity(1);
        let h = prev.alloc_row();
        prev.owner_scope[h.row_id as usize] = entity_id;
        prev.set_transform(h.row_id, WorldTransformf64::identity_at([0.0, 1.6, 0.0]))
            .unwrap();
        let mut curr = prev.clone();
        curr.set_transform(h.row_id, WorldTransformf64::identity_at([10.0, 1.6, 0.0]))
            .unwrap();

        let published_at_ns = 10_000_000u64;
        let faces = Arc::new(EpochFaces {
            prev: Arc::new(prev),
            curr: Arc::new(curr),
            published_at_ns,
        });
        let now = published_instant(published_at_ns).unwrap() + EPOCH_FRAME_PERIOD / 2;
        let frame = build_display_frame(faces, now);
        assert!((frame.alpha - 0.5).abs() < 0.05, "alpha={}", frame.alpha);
        frame
    }

    #[test]
    fn eye_trs_follows_display_lerp_not_wire_curr() {
        let frame = mid_alpha_frame(7);
        let wire = EntityPose {
            x: 10.0,
            y: 1.6,
            z: 0.0,
            r: 0.25,
            ..Default::default()
        };
        let eye = resolve_user_root_display_pose(7, wire, Some(&frame));
        assert!(
            (eye.x - 5.0).abs() < 0.15,
            "eye should be mid Prev/Curr, got {}",
            eye.x
        );
        assert!(
            (eye.x - wire.x).abs() > 1.0,
            "eye must not equal wire Curr alone"
        );
        assert_eq!(eye.r, wire.r, "color stays on wire");
    }

    #[test]
    fn unset_local_user_root_keeps_default_eye_wire() {
        let frame = mid_alpha_frame(7);
        let wire = default_eye_pose();
        let eye = resolve_user_root_display_pose(LOCAL_USER_ROOT_UNSET, wire, Some(&frame));
        assert_eq!(eye, wire);
        assert!((eye.y - 1.6).abs() < 1e-5);
        assert!((eye.z - 6.0).abs() < 1e-5);
    }

    #[test]
    fn missing_display_row_falls_back_to_wire() {
        let frame = mid_alpha_frame(7);
        let wire = EntityPose {
            x: 3.0,
            y: 1.6,
            z: 9.0,
            ..Default::default()
        };
        let eye = resolve_user_root_display_pose(99, wire, Some(&frame));
        assert_eq!(eye, wire);
    }

    #[test]
    fn no_frame_falls_back_to_wire() {
        let wire = EntityPose {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            ..Default::default()
        };
        let eye = resolve_user_root_display_pose(7, wire, None);
        assert_eq!(eye, wire);
    }

    #[test]
    fn eye_cache_hit_requires_matching_anchor_id() {
        let pose = EntityPose {
            x: 4.0,
            y: 1.6,
            z: 2.0,
            ..Default::default()
        };
        assert_eq!(eye_cache_hit(Some((7, pose)), 7), Some(pose));
        assert_eq!(eye_cache_hit(Some((7, pose)), 8), None);
        assert_eq!(eye_cache_hit(None, 7), None);
    }

    /// XR / Desktop contract: freeze before reading eye (regression lock on source order).
    /// x0120: display freeze lives in `XrFrameCore::step` (not OpenXR I/O).
    #[test]
    fn xr_session_freezes_before_user_root_pose() {
        let src = include_str!("../surface/xr/core/frame/step.rs");
        let freeze = src
            .find("shared.begin_display_frame();")
            .expect("begin_display_frame call");
        let eye = src
            .find("shared.user_root_pose();")
            .expect("user_root_pose call");
        assert!(
            freeze < eye,
            "begin_display_frame must precede user_root_pose (x0092 floor/Grab same snap)"
        );
    }

    /// Leave helper must clear yaw/pitch so re-Join starts at default facing (#327).
    #[test]
    fn reset_camera_look_clears_yaw_pitch() {
        use std::sync::Mutex;

        use super::{reset_camera_look, CameraLook};

        let look = Mutex::new(CameraLook {
            yaw: 1.25,
            pitch: -0.4,
        });
        reset_camera_look(&look);
        let cleared = look.lock().expect("look lock");
        assert_eq!(cleared.yaw, 0.0);
        assert_eq!(cleared.pitch, 0.0);
    }

    /// Wiring: `leave_room_local` must call the helper (behavior covered above).
    #[test]
    fn leave_room_local_calls_reset_camera_look() {
        let src = include_str!("shared_state/room_lifecycle.rs");
        let leave = src
            .find("pub fn leave_room_local(&self)")
            .expect("leave_room_local");
        let call = src[leave..]
            .find("reset_camera_look(&self.look)")
            .expect("reset_camera_look call inside leave_room_local");
        let next_fn = src[leave + 1..].find("\n    pub fn ").unwrap_or(usize::MAX);
        assert!(
            call < next_fn,
            "leave_room_local must call reset_camera_look(&self.look) (#327)"
        );
    }

    /// Wiring (x0151): Leave stops the voice threads and frees the report ring
    /// (`VoiceRuntime::on_room_left` behavior is covered in `voice::control` / `bus::audio`).
    #[test]
    fn leave_room_local_ends_voice() {
        let src = include_str!("shared_state/room_lifecycle.rs");
        let leave = src
            .find("pub fn leave_room_local(&self)")
            .expect("leave_room_local");
        let call = src[leave..]
            .find("self.voice.on_room_left()")
            .expect("voice.on_room_left call inside leave_room_local");
        let next_fn = src[leave + 1..].find("\n    pub fn ").unwrap_or(usize::MAX);
        assert!(
            call < next_fn,
            "leave_room_local must call self.voice.on_room_left() (x0151)"
        );
    }

    /// Wiring (x0151): the rotation flag that keeps voice unarmed between the Manifest accepting
    /// a new host generation and the Intent session renewal is lowered by the reset and by Leave,
    /// and raised by the Manifest apply.
    #[test]
    fn host_rotation_flag_is_raised_by_manifest_and_lowered_by_reset_and_leave() {
        let scene = include_str!("shared_state/room_lifecycle.rs");
        for (name, marker) in [
            (
                "reset_for_host_generation",
                "pub fn reset_for_host_generation(&self)",
            ),
            ("leave_room_local", "pub fn leave_room_local(&self)"),
        ] {
            let start = scene.find(marker).expect(name);
            let end = scene[start + 1..]
                .find("\n    pub fn ")
                .map_or(scene.len(), |n| start + 1 + n);
            assert!(
                scene[start..end].contains("host_rotation_in_flight"),
                "{name} must lower host_rotation_in_flight (x0151)"
            );
        }
        let manifest = include_str!("../bus/manifest/subscriber.rs");
        assert!(
            manifest.contains("host_rotation_in_flight"),
            "Manifest apply must raise host_rotation_in_flight on a generation change (x0151)"
        );
    }

    /// s-699: feet-pivot elevates Y; s=1 is identity; bad scale falls back to 1.
    #[test]
    fn desktop_display_eye_feet_pivot_elevates_y() {
        let root = EntityPose {
            x: 1.0,
            y: DEFAULT_EYE_Y,
            z: -2.0,
            r: 0.5,
            ..Default::default()
        };
        let s1 = desktop_display_eye(root, 1.0);
        assert!((s1.y - root.y).abs() < 1e-6);
        assert_eq!(s1.x, root.x);
        assert_eq!(s1.z, root.z);
        assert_eq!(s1.r, root.r);

        let s2 = desktop_display_eye(root, 2.0);
        assert!((s2.y - (root.y + DEFAULT_EYE_Y)).abs() < 1e-5);

        let half = desktop_display_eye(root, 0.5);
        assert!((half.y - (root.y - 0.5 * DEFAULT_EYE_Y)).abs() < 1e-5);

        assert!((desktop_display_eye(root, f32::NAN).y - root.y).abs() < 1e-6);
        assert!((desktop_display_eye(root, 0.0).y - root.y).abs() < 1e-6);
        assert!((desktop_display_eye(root, -1.0).y - root.y).abs() < 1e-6);
    }

    /// s-699: view camera follows display_eye height (no eye-centered S(1/s)*view).
    #[test]
    fn desktop_view_proj_follows_feet_pivot_eye_height() {
        let root = EntityPose {
            x: 0.0,
            y: DEFAULT_EYE_Y,
            z: 0.0,
            ..Default::default()
        };
        let look = CameraLook {
            yaw: 0.0,
            pitch: 0.0,
        };
        let eye1 = desktop_display_eye(root, 1.0);
        let eye2 = desktop_display_eye(root, 2.0);
        let (view1, _) = SceneGpu::desktop_view_proj(eye1, look, 1.0, DesktopPov::FirstPerson);
        let (view2, _) = SceneGpu::desktop_view_proj(eye2, look, 1.0, DesktopPov::FirstPerson);
        let cam1 = view1.inverse().transform_point3(Vec3::ZERO);
        let cam2 = view2.inverse().transform_point3(Vec3::ZERO);
        assert!(
            (cam1.y - DEFAULT_EYE_Y).abs() < 1e-4,
            "s=1 cam y={}",
            cam1.y
        );
        assert!(
            (cam2.y - 2.0 * DEFAULT_EYE_Y).abs() < 1e-4,
            "s=2 cam y={}",
            cam2.y
        );
        // Old eye-centered scale kept cam Y fixed; feet-pivot must raise it by DEFAULT_EYE_Y.
        assert!((cam2.y - cam1.y - DEFAULT_EYE_Y).abs() < 1e-4);
    }

    /// s-700: ThirdPerson backs along yaw and raises by documented constants.
    #[test]
    fn desktop_camera_position_third_person_offset_is_documented() {
        let anchor = Vec3::new(0.0, DEFAULT_EYE_Y, 0.0);
        let look = CameraLook {
            yaw: 0.0,
            pitch: 0.4,
        };
        let fp = desktop_camera_position(anchor, look, DesktopPov::FirstPerson);
        assert_eq!(fp, anchor);

        let tp = desktop_camera_position(anchor, look, DesktopPov::ThirdPerson);
        // yaw=0 → horizontal forward (0,0,-1); camera = anchor + (0, UP, BACK)
        assert!((tp.x - anchor.x).abs() < 1e-5);
        assert!((tp.y - (anchor.y + DESKTOP_THIRD_PERSON_UP)).abs() < 1e-5);
        assert!((tp.z - (anchor.z + DESKTOP_THIRD_PERSON_BACK)).abs() < 1e-5);

        let look_yaw = CameraLook {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0,
        };
        let tp_yaw = desktop_camera_position(anchor, look_yaw, DesktopPov::ThirdPerson);
        // yaw=+90° → forward (+1,0,0); camera = anchor + (-BACK, UP, 0)
        assert!((tp_yaw.x - (anchor.x - DESKTOP_THIRD_PERSON_BACK)).abs() < 1e-5);
        assert!((tp_yaw.y - (anchor.y + DESKTOP_THIRD_PERSON_UP)).abs() < 1e-5);
        assert!((tp_yaw.z - anchor.z).abs() < 1e-5);

        let (view, _) = SceneGpu::desktop_view_proj(
            EntityPose {
                x: anchor.x,
                y: anchor.y,
                z: anchor.z,
                ..Default::default()
            },
            look,
            1.0,
            DesktopPov::ThirdPerson,
        );
        let cam = view.inverse().transform_point3(Vec3::ZERO);
        assert!(
            (cam - tp).length() < 1e-4,
            "view cam={cam:?} expected={tp:?}"
        );
    }

    /// Wiring: Desktop `eye_and_look` must route through `desktop_display_eye`.
    #[test]
    fn desktop_session_wires_feet_pivot_display_eye() {
        let src = include_str!("../surface/desktop/app_frame/look_cursor.rs");
        let eye_fn = src.find("fn eye_and_look(").expect("eye_and_look");
        let call_in_eye = src[eye_fn..]
            .find("desktop_display_eye(")
            .expect("eye_and_look must call desktop_display_eye");
        let next_fn = src[eye_fn + 1..].find("\n    fn ").unwrap_or(usize::MAX);
        assert!(
            call_in_eye < next_fn,
            "eye_and_look must call desktop_display_eye (s-699 feet-pivot)"
        );
    }
}

#[cfg(test)]
mod refresh_aead_tests {
    use super::{
        clear_pending_unless_newer, commit_pending_into_live, refresh_aead_action,
        take_pending_if_grace_expired, PendingRoomAead, RefreshAeadAction,
    };
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn epoch_zero_to_one_prepares_pending() {
        assert_eq!(
            refresh_aead_action(0, 1, false),
            RefreshAeadAction::PreparePending
        );
    }

    #[test]
    fn epoch_gap_greater_than_one_is_key_stale() {
        assert_eq!(
            refresh_aead_action(0, 2, false),
            RefreshAeadAction::KeyStale
        );
        assert_eq!(
            refresh_aead_action(3, 5, false),
            RefreshAeadAction::KeyStale
        );
    }

    #[test]
    fn epoch_advance_while_hard_stale_stays_key_stale() {
        assert_eq!(refresh_aead_action(0, 1, true), RefreshAeadAction::KeyStale);
    }

    #[test]
    fn same_epoch_commits_when_not_stale() {
        assert_eq!(refresh_aead_action(3, 3, false), RefreshAeadAction::Commit);
    }

    #[test]
    fn same_epoch_does_not_clear_stale() {
        assert_eq!(
            refresh_aead_action(3, 3, true),
            RefreshAeadAction::IgnoreWhileStale
        );
    }

    #[test]
    fn backward_epoch_is_ignored() {
        assert_eq!(
            refresh_aead_action(5, 4, false),
            RefreshAeadAction::IgnoreBackward
        );
    }

    #[test]
    fn commit_pending_requires_bus_and_live_key() {
        let key = Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]);
        let mut pending = Some(PendingRoomAead {
            key: Arc::clone(&key),
            epoch: 4,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        let mut live = None;
        assert!(
            commit_pending_into_live(&mut live, &mut pending, 4, true).is_none(),
            "Refuse write-back after Leave cleared live"
        );
        assert!(pending.is_some(), "pending must survive failed commit");

        live = Some(Arc::new([1u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]));
        assert!(
            commit_pending_into_live(&mut live, &mut pending, 4, false).is_none(),
            "Refuse when room bus is down"
        );
        assert!(pending.is_some());
    }

    #[test]
    fn commit_pending_clears_only_after_live_update() {
        let new_key = Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]);
        let mut live = Some(Arc::new([1u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]));
        let mut pending = Some(PendingRoomAead {
            key: Arc::clone(&new_key),
            epoch: 4,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        let (installed, epoch) =
            commit_pending_into_live(&mut live, &mut pending, 4, true).expect("commit");
        assert_eq!(epoch, 4);
        assert_eq!(installed.as_ref(), new_key.as_ref());
        assert_eq!(live.as_ref().map(|k| k.as_ref()), Some(new_key.as_ref()));
        assert!(pending.is_none());
    }

    #[test]
    fn commit_pending_rejects_epoch_mismatch_without_clearing() {
        let mut live = Some(Arc::new([1u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]));
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 4,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        assert!(commit_pending_into_live(&mut live, &mut pending, 3, true).is_none());
        assert!(pending.is_some());
    }

    #[test]
    fn same_epoch_commit_keeps_newer_pending() {
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 5,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        clear_pending_unless_newer(&mut pending, 4);
        assert_eq!(
            pending.as_ref().map(|p| p.epoch),
            Some(5),
            "same-epoch Commit must not wipe pending ahead of live (x00d5 §8)"
        );

        clear_pending_unless_newer(&mut pending, 5);
        assert!(
            pending.is_none(),
            "equal epoch may clear (stash already applied)"
        );

        pending = Some(PendingRoomAead {
            key: Arc::new([8u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 3,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        clear_pending_unless_newer(&mut pending, 4);
        assert!(
            pending.is_none(),
            "stale pending behind commit epoch is cleared"
        );
    }

    #[test]
    fn grace_expired_takes_pending_once() {
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 7,
            deadline: Instant::now() - Duration::from_secs(1),
        });
        assert_eq!(
            take_pending_if_grace_expired(&mut pending, Instant::now()),
            Some(7)
        );
        assert!(pending.is_none());
        assert_eq!(
            take_pending_if_grace_expired(&mut pending, Instant::now()),
            None,
            "second poll must not KeyStale after commit already cleared pending"
        );
    }

    #[test]
    fn grace_not_expired_keeps_pending() {
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 7,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        assert_eq!(
            take_pending_if_grace_expired(&mut pending, Instant::now()),
            None
        );
        assert!(pending.is_some());
    }

    #[test]
    fn entity_holder_for_user_root_maps_valid_slots_and_rejects_unset_or_oob() {
        use super::{entity_holder_for_user_root, LOCAL_USER_ROOT_UNSET};
        use alchemy_protocol::{
            entity_holder_from_slot, USER_ROOT_ENTITY_FIRST, USER_ROOT_SLOTS_MAX,
        };
        assert_eq!(entity_holder_for_user_root(LOCAL_USER_ROOT_UNSET), None);
        assert_eq!(entity_holder_for_user_root(0), None);
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST - 1),
            None
        );
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST),
            Some(entity_holder_from_slot(0))
        );
        let last_slot = (USER_ROOT_SLOTS_MAX - 1) as u8;
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST + u32::from(last_slot)),
            Some(entity_holder_from_slot(last_slot))
        );
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST + USER_ROOT_SLOTS_MAX as u32),
            None
        );
    }

    #[test]
    fn reconcile_held_step_wires_local_root_holders_tick_dedup_and_pending_local() {
        use super::{
            apply_pending_local_reconcile_action, entity_holder_for_user_root, reconcile_held_step,
            PendingLocalReconcileAction,
        };
        use crate::sync::epoch_mirror::KinematicPose;
        use crate::sync::owned_prediction::{OwnedPrediction, PredictionPose};
        use crate::sync::pending_local_ops::PendingLocalGate;
        use alchemy_protocol::{
            entity_holder_from_slot, ENTITY_HOLDER_NONE, USER_ROOT_ENTITY_FIRST,
        };

        let local_holder = entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST + 2);
        let mine = entity_holder_from_slot(2);
        let other = entity_holder_from_slot(5);
        assert_eq!(local_holder, Some(mine));

        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 1;
        let pending = PendingLocalGate::new();

        let pred = PredictionPose::xyz(4.0, 1.0, 0.0);
        assert!(owned.begin_held(42, pred));
        pending.push_pose(42, pred);

        let auth = std::collections::HashMap::from([(
            42,
            KinematicPose {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
            },
        )]);

        // Same net tick arriving across 5 cells while wire_holder == NONE consumes only 1 grace frame.
        let unheld_holders = std::collections::HashMap::from([(42, ENTITY_HOLDER_NONE)]);
        for _ in 0..5 {
            owned.predict_held(42, pred);
            let act = reconcile_held_step(
                &mut owned,
                &auth,
                &unheld_holders,
                local_holder,
                Some(10),
                None,
            );
            assert_eq!(act, PendingLocalReconcileAction::Push(42, pred));
            apply_pending_local_reconcile_action(&pending, act);
            assert!(pending.display_override(42).is_some());
            assert!(!owned.has_pending_reject());
        }
        assert_eq!(owned.held_auth_frames, 1);

        // Subsequent ticks far from authority while wire holder == mine -> Keep + pending_local kept.
        let mine_holders = std::collections::HashMap::from([(42, mine)]);
        for tick in 11..=14 {
            owned.predict_held(42, pred);
            let act = reconcile_held_step(
                &mut owned,
                &auth,
                &mine_holders,
                local_holder,
                Some(tick),
                None,
            );
            assert_eq!(act, PendingLocalReconcileAction::Push(42, pred));
            apply_pending_local_reconcile_action(&pending, act);
            assert!(pending.display_override(42).is_some());
            assert!(!owned.has_pending_reject());
        }

        // Another slot takes ownership -> Snap + Clear pending_local immediately.
        let other_holders = std::collections::HashMap::from([(42, other)]);
        let act = reconcile_held_step(
            &mut owned,
            &auth,
            &other_holders,
            local_holder,
            Some(15),
            None,
        );
        assert_eq!(act, PendingLocalReconcileAction::Clear(42));
        apply_pending_local_reconcile_action(&pending, act);
        assert!(pending.display_override(42).is_none());
        assert!(owned.take_grab_rejected());

        // Missing authority entity -> force_reject + Clear pending_local.
        assert!(owned.begin_held(99, pred));
        pending.push_pose(99, pred);
        let act = reconcile_held_step(
            &mut owned,
            &auth,
            &mine_holders,
            local_holder,
            Some(16),
            None,
        );
        assert_eq!(act, PendingLocalReconcileAction::Clear(99));
        apply_pending_local_reconcile_action(&pending, act);
        assert!(pending.display_override(99).is_none());
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn grab_release_queue_merges_evicts_and_excludes_active_entity() {
        use super::{drain_grab_release_commits_except_in, queue_grab_release_commit_into};
        let mut q = Vec::new();
        // Unmoved delta within epsilon is ignored.
        queue_grab_release_commit_into(&mut q, 10, [1.0, 2.0, 3.0], [1.0, 2.0 + 1e-5, 3.0]);
        assert!(q.is_empty());

        // Same entity overwrite updates end_xyz; active entity stays queued during drain.
        queue_grab_release_commit_into(&mut q, 10, [1.0, 2.0, 3.0], [2.0, 2.0, 3.0]);
        queue_grab_release_commit_into(&mut q, 10, [2.0, 2.0, 3.0], [3.0, 2.0, 3.0]);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].end_xyz, [3.0, 2.0, 3.0]);
        assert!(drain_grab_release_commits_except_in(&mut q, 10).is_empty());
        assert_eq!(q.len(), 1);

        // Moving back to original start_xyz removes the pending entry.
        queue_grab_release_commit_into(&mut q, 10, [3.0, 2.0, 3.0], [1.0, 2.0, 3.0]);
        assert!(q.is_empty(), "returning to start_xyz removes entry");

        // Capacity cap (16) evicts oldest FIFO.
        for id in 1..=20u32 {
            queue_grab_release_commit_into(&mut q, id, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        }
        let all = drain_grab_release_commits_except_in(&mut q, 0);
        assert_eq!(all.len(), 16);
        assert_eq!(all.first().map(|r| r.entity_id), Some(5));
        assert_eq!(all.last().map(|r| r.entity_id), Some(20));
    }

    #[test]
    fn room_acked_intent_seq_zero_carries_over_to_cell_frames() {
        use super::{resolve_local_acked_intent_seq, ACKED_INTENT_SEQ_UNSET};
        let mine = Some(alchemy_protocol::entity_holder_from_slot(0));
        // Before any Room ack: unset -> None.
        assert_eq!(
            resolve_local_acked_intent_seq(std::iter::empty(), ACKED_INTENT_SEQ_UNSET, mine),
            None
        );
        // After Room ack == 0: Cell frame (empty) carries over Some(0).
        assert_eq!(
            resolve_local_acked_intent_seq(std::iter::empty(), 0, mine),
            Some(0)
        );
        // Without local_holder: always None even if cached.
        assert_eq!(resolve_local_acked_intent_seq([5], 5, None), None);
    }

    #[test]
    fn presence_outline_mode_maps_self_and_peer_to_uniform_z() {
        use super::{presence_outline_mode, Uniforms};
        use crate::sync::soft_lease_hint::CoeditPresenceKind;

        assert_eq!(presence_outline_mode(None), 0.0);
        assert_eq!(
            presence_outline_mode(Some(CoeditPresenceKind::SelfEditing)),
            1.0
        );
        assert_eq!(
            presence_outline_mode(Some(CoeditPresenceKind::PeerEditing)),
            2.0
        );

        let u_peer = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_presence_outline(presence_outline_mode(Some(CoeditPresenceKind::PeerEditing)));
        assert_eq!(u_peer.opacity[2], 2.0);
        assert_eq!(u_peer.opacity[0], 1.0);

        let u_nan = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_presence_outline(f32::NAN);
        assert_eq!(u_nan.opacity[2], 0.0);
    }

    #[test]
    fn scene_store_projection_restores_late_join_duplicates_and_omits_trashed() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::{edit_field_id, SCENE_FLAG_GRABBABLE};
        use alchemy_shared_sim::{CrdtOp, OpTimestamp, PropValue, RoomSnapshot, SceneStore};

        let mut host_store = SceneStore::new();
        assert!(host_store.seed_node(10, None));
        let ts1 = OpTimestamp::new(1, 0);
        let _ = host_store.apply_sparse(CrdtOp::SetProperty {
            ts: ts1,
            node: 10,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_GRABBABLE),
        });
        let _ = host_store.apply_sparse(CrdtOp::SetProperty {
            ts: ts1,
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.35),
        });

        let mesh_hex = "ab".repeat(32);
        assert!(host_store.seed_node(11, Some(10)));
        let _ = host_store.apply_sparse(CrdtOp::SetProperty {
            ts: ts1,
            node: 11,
            prop_key: edit_field_id::BLAKE3,
            value: PropValue::Bytes(mesh_hex.as_bytes().to_vec()),
        });

        // Duplicate subtree 10..11 → 100..101 on host.
        let plan = alchemy_shared_sim::duplicate_subtree_in_store(
            &mut host_store,
            10,
            None,
            {
                let mut next = 100u32;
                move || {
                    let id = next;
                    next += 1;
                    Some(id)
                }
            },
            {
                let mut next = 1u64;
                move || {
                    let id = next;
                    next += 1;
                    Some(id)
                }
            },
            alchemy_shared_sim::ExternalRefPolicy::Keep,
            OpTimestamp::new(2, 0),
        )
        .expect("duplicate subtree");
        assert_eq!(plan.entity_map, vec![(10, 100), (11, 101)]);

        // Late Join receives RoomSnapshot over the wire and projects render defs
        // on top of canonical Manifest defs (which only contain 10 and 11).
        let proto = RoomSnapshot::from_scene_store(&host_store, 0, 5, [0u8; 32]).to_proto();
        let late_store = RoomSnapshot::from_proto(&proto).to_scene_store();

        let mut box_defs = BoxDefs::default();
        box_defs.half_extents.insert(10, 0.35);
        box_defs.grabbable.insert(10);
        let mut scene_meshes = vec![(11u32, mesh_hex.clone())];

        let first_mesh =
            project_render_defs_from_scene_store(&late_store, &mut box_defs, &mut scene_meshes);
        assert_eq!(first_mesh, Some(11));
        assert_eq!(box_defs.half_extents.get(&100), Some(&0.35));
        assert!(box_defs.grabbable.contains(&100));
        assert!(scene_meshes.contains(&(101, mesh_hex.clone())));

        // Trashing entity 100 removes it from projected render defs on next sync.
        let mut trashed_store = late_store;
        let trash_ts = OpTimestamp::new(trashed_store.max_lamport().saturating_add(1), 0);
        assert!(trashed_store.move_to_trash_sparse(100, trash_ts).is_ok());
        assert!(trashed_store.is_trashed(100));
        let _ =
            project_render_defs_from_scene_store(&trashed_store, &mut box_defs, &mut scene_meshes);
        assert!(!box_defs.half_extents.contains_key(&100));
        assert!(!box_defs.grabbable.contains(&100));
    }

    #[test]
    fn s715_late_join_projects_six_component_procedural_box() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_shared_sim::{
            ComponentKind, CrdtOp, OpTimestamp, RoomSnapshot, SceneStore,
            MATERIAL_ONLY_DRAW_FALLBACK_RETENTION,
        };

        assert_eq!(MATERIAL_ONLY_DRAW_FALLBACK_RETENTION, "removed");

        let mut host_store = SceneStore::new();
        assert!(host_store.seed_node(42, None));
        let mut lamport = 1u64;
        let mut next_ts = || {
            let ts = OpTimestamp::new(lamport, 0);
            lamport += 1;
            ts
        };
        for (cid, kind) in [
            (1u64, ComponentKind::ObjectRoot),
            (2, ComponentKind::Grabbable),
            (3, ComponentKind::BoxMesh),
            (4, ComponentKind::Material),
            (5, ComponentKind::MeshRenderer),
            (6, ComponentKind::BoxCollider),
        ] {
            assert!(host_store
                .apply(CrdtOp::AttachComponent {
                    ts: next_ts(),
                    component_id: cid,
                    owner: 42,
                    kind,
                })
                .is_success());
        }
        // s-734: explicit MeshRenderer refs (0 = unset).
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::PropValue;
        for (field_id, target) in [
            (edit_field_id::MESH_RENDERER_MESH, 3u64),
            (edit_field_id::MESH_RENDERER_MATERIAL, 4u64),
        ] {
            assert!(host_store
                .apply(CrdtOp::SetComponentProperty {
                    ts: next_ts(),
                    component_id: 5,
                    prop_key: field_id,
                    value: PropValue::ComponentRef(target),
                })
                .is_success());
        }

        let proto = RoomSnapshot::from_scene_store(&host_store, 0, 9, [0u8; 32]).to_proto();
        let late_store = RoomSnapshot::from_proto(&proto).to_scene_store();

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&late_store, &mut box_defs, &mut scene_meshes);
        assert_eq!(box_defs.half_extents.get(&42), Some(&0.5));
        assert!(box_defs.grabbable.contains(&42));
        assert!(scene_meshes.is_empty());
    }

    /// s-718 + s-734: Context Create → Attach 6 種 → 明示 Mesh/Material Ref → Late Join → 見える・掴める。
    /// Manual procedure twin: feel_edit_experience.md 「Phase1 互換（同一 Entity 6 種）」（明示 Ref 必須）.
    #[test]
    fn s718_create_attach_six_late_join_projects_visible_grabbable_box() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_shared_sim::{
            entity_component_grabbable, entity_projected_draw_half_extent, ComponentKind, CrdtOp,
            OpTimestamp, RoomSnapshot, SceneStore,
        };

        let entity = 718u32;
        let mut host_store = SceneStore::new();
        // Context → New Entity (root Empty) equivalent.
        assert!(host_store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: entity,
                parent: None,
            })
            .is_success());

        // Design §1 attach order (UI category / display name).
        let mut lamport = 2u64;
        let mut next_ts = || {
            let ts = OpTimestamp::new(lamport, 0);
            lamport += 1;
            ts
        };
        for (cid, kind) in [
            (1u64, ComponentKind::ObjectRoot), // Data / ObjectRoot
            (2, ComponentKind::Grabbable),     // Interaction / Grabbable
            (3, ComponentKind::BoxMesh),       // Assets / BoxMesh
            (4, ComponentKind::Material),      // Assets / PBS Metallic
            (5, ComponentKind::MeshRenderer),  // Rendering / MeshRenderer
            (6, ComponentKind::BoxCollider),   // Physics / BoxCollider
        ] {
            assert!(host_store
                .apply(CrdtOp::AttachComponent {
                    ts: next_ts(),
                    component_id: cid,
                    owner: entity,
                    kind,
                })
                .is_success());
        }
        // s-734: explicit MeshRenderer refs required for draw.
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::PropValue;
        for (field_id, target) in [
            (edit_field_id::MESH_RENDERER_MESH, 3u64),
            (edit_field_id::MESH_RENDERER_MATERIAL, 4u64),
        ] {
            assert!(host_store
                .apply(CrdtOp::SetComponentProperty {
                    ts: next_ts(),
                    component_id: 5,
                    prop_key: field_id,
                    value: PropValue::ComponentRef(target),
                })
                .is_success());
        }

        assert_eq!(
            entity_projected_draw_half_extent(&host_store, entity),
            Some(0.5)
        );
        assert!(entity_component_grabbable(&host_store, entity));

        let proto = RoomSnapshot::from_scene_store(&host_store, 0, 9, [0u8; 32]).to_proto();
        let late_store = RoomSnapshot::from_proto(&proto).to_scene_store();
        assert_eq!(
            entity_projected_draw_half_extent(&late_store, entity),
            Some(0.5)
        );
        assert!(entity_component_grabbable(&late_store, entity));

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&late_store, &mut box_defs, &mut scene_meshes);
        assert_eq!(box_defs.half_extents.get(&entity), Some(&0.5));
        assert_eq!(box_defs.grab_half_extent(entity), 0.5);
        assert!(box_defs.grabbable.contains(&entity));
        assert!(scene_meshes.is_empty());
    }

    /// s-735: ObjectRoot + Grabbable / child BoxCollider → Grab hit Size on ObjectRoot, no draw box there.
    #[test]
    fn s735_object_root_grab_hit_size_without_draw_on_root() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: 100,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(2, 0),
                node: 101,
                parent: Some(100),
            })
            .is_success());
        for (cid, owner, kind) in [
            (1u64, 100, ComponentKind::ObjectRoot),
            (2, 100, ComponentKind::Grabbable),
            (3, 101, ComponentKind::BoxCollider),
            (4, 101, ComponentKind::BoxMesh),
            (5, 101, ComponentKind::Material),
            (6, 101, ComponentKind::MeshRenderer),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 2, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(20, 0),
                component_id: 6,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(4),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(21, 0),
                component_id: 6,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(5),
            })
            .is_success());

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert!(box_defs.grabbable.contains(&100));
        assert!(!box_defs.grabbable.contains(&101));
        assert!(
            !box_defs.half_extents.contains_key(&100),
            "ObjectRoot must not get a draw box solely from Grab Size"
        );
        assert_eq!(box_defs.grab_half_extent(100), 0.5);
        assert_eq!(box_defs.half_extents.get(&101), Some(&0.5));
    }

    /// s-736: assets/view 階層 — Grab は ObjectRoot、描画 half-extent は render。
    #[test]
    fn s736_slot_hierarchy_projects_grab_on_root_draw_on_render() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let mut store = SceneStore::new();
        // box / assets / view / mesh / material / render
        let (box_e, assets, view, mesh, material, render) = (100u32, 101, 102, 103, 104, 105);
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: box_e,
                parent: None,
            })
            .is_success());
        for (eid, parent, lamport) in [
            (assets, box_e, 2u64),
            (view, box_e, 3),
            (mesh, assets, 4),
            (material, assets, 5),
            (render, view, 6),
        ] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: OpTimestamp::new(lamport, 0),
                    node: eid,
                    parent: Some(parent),
                })
                .is_success());
        }
        for (cid, owner, kind) in [
            (1u64, box_e, ComponentKind::ObjectRoot),
            (2, box_e, ComponentKind::Grabbable),
            (3, mesh, ComponentKind::BoxMesh),
            (4, material, ComponentKind::Material),
            (5, render, ComponentKind::MeshRenderer),
            (6, render, ComponentKind::BoxCollider),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 10, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(30, 0),
                component_id: 5,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(3),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(31, 0),
                component_id: 5,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(4),
            })
            .is_success());

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert!(box_defs.grabbable.contains(&box_e));
        assert!(!box_defs.grabbable.contains(&render));
        assert!(
            !box_defs.half_extents.contains_key(&box_e),
            "ObjectRoot must not draw"
        );
        assert_eq!(box_defs.half_extents.get(&render), Some(&0.5));
        assert_eq!(box_defs.grab_half_extent(box_e), 0.5);
        assert_eq!(
            alchemy_shared_sim::entity_enclosing_object_root(&store, render),
            Some(box_e)
        );
    }

    /// s-738: §5.1 階層 → RoomSnapshot Late Join → 見える・掴める（ObjectRoot Grab／render 描画）。
    #[test]
    fn s738_slot_hierarchy_late_join_projects_visible_grabbable() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            entity_component_grabbable, entity_projected_draw_half_extent, ComponentKind, CrdtOp,
            OpTimestamp, PropValue, RoomSnapshot, SceneStore,
        };

        let mut host_store = SceneStore::new();
        let (box_e, assets, view, mesh, material, render) = (100u32, 101, 102, 103, 104, 105);
        assert!(host_store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: box_e,
                parent: None,
            })
            .is_success());
        for (eid, parent, lamport) in [
            (assets, box_e, 2u64),
            (view, box_e, 3),
            (mesh, assets, 4),
            (material, assets, 5),
            (render, view, 6),
        ] {
            assert!(host_store
                .apply(CrdtOp::SpawnNode {
                    ts: OpTimestamp::new(lamport, 0),
                    node: eid,
                    parent: Some(parent),
                })
                .is_success());
        }
        for (cid, owner, kind) in [
            (1u64, box_e, ComponentKind::ObjectRoot),
            (2, box_e, ComponentKind::Grabbable),
            (3, mesh, ComponentKind::BoxMesh),
            (4, material, ComponentKind::Material),
            (5, render, ComponentKind::MeshRenderer),
            (6, render, ComponentKind::BoxCollider),
        ] {
            assert!(host_store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 10, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(host_store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(30, 0),
                component_id: 5,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(3),
            })
            .is_success());
        assert!(host_store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(31, 0),
                component_id: 5,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(4),
            })
            .is_success());

        assert_eq!(
            entity_projected_draw_half_extent(&host_store, render),
            Some(0.5)
        );
        assert!(entity_component_grabbable(&host_store, box_e));
        assert!(!entity_component_grabbable(&host_store, render));

        let proto = RoomSnapshot::from_scene_store(&host_store, 0, 9, [0u8; 32]).to_proto();
        let late_store = RoomSnapshot::from_proto(&proto).to_scene_store();
        assert_eq!(
            entity_projected_draw_half_extent(&late_store, render),
            Some(0.5)
        );
        assert!(entity_component_grabbable(&late_store, box_e));
        assert!(
            !entity_component_grabbable(&late_store, render),
            "Late Join must not make render the Grab move target"
        );
        assert_eq!(
            alchemy_shared_sim::entity_enclosing_object_root(&late_store, render),
            Some(box_e)
        );

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&late_store, &mut box_defs, &mut scene_meshes);
        assert!(box_defs.grabbable.contains(&box_e));
        assert!(!box_defs.grabbable.contains(&render));
        assert!(!box_defs.half_extents.contains_key(&box_e));
        assert_eq!(box_defs.half_extents.get(&render), Some(&0.5));
        assert_eq!(
            box_defs.grab_half_extents.get(&box_e),
            Some(&0.5),
            "Grab Size must project onto ObjectRoot (not default fallback)"
        );
        assert!(scene_meshes.is_empty());
    }

    /// s-736: render の wire は ObjectRoot 予測に相対 TRS を保ったまま追従する。
    #[test]
    fn s736_inherit_grab_prediction_keeps_child_relative_offset() {
        use super::super::{inherit_grab_prediction_under_parent, EntityPose};
        use crate::sync::owned_prediction::PredictionPose;

        let parent_wire = EntityPose {
            x: 0.0,
            y: 1.0,
            z: -2.0,
            ..EntityPose::default()
        };
        let child_wire = EntityPose {
            x: 0.5,
            y: 1.0,
            z: -2.0,
            ..EntityPose::default()
        };
        let parent_pred = PredictionPose::xyz_quat(2.0, 1.0, -2.0, 0.0, 0.0, 0.0, 1.0);
        let inherited = inherit_grab_prediction_under_parent(child_wire, parent_wire, parent_pred);
        assert!((inherited.x - 2.5).abs() < 1e-4, "x={}", inherited.x);
        assert!((inherited.y - 1.0).abs() < 1e-4);
        assert!((inherited.z - (-2.0)).abs() < 1e-4);
    }

    /// s-737: Material-only + node HALF_EXTENT / FLAGS must not project draw or legacy Grab.
    #[test]
    fn s737_material_only_no_longer_projects_half_extent() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::{edit_field_id, SCENE_FLAG_GRABBABLE};
        use alchemy_shared_sim::{
            ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore,
            MATERIAL_ONLY_DRAW_FALLBACK_RETENTION,
        };

        assert_eq!(MATERIAL_ONLY_DRAW_FALLBACK_RETENTION, "removed");

        let mut store = SceneStore::new();
        assert!(store.seed_node(7, None));
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 0),
                component_id: 1,
                owner: 7,
                kind: ComponentKind::Material,
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(2, 0),
                node: 7,
                prop_key: edit_field_id::HALF_EXTENT,
                value: PropValue::F32(0.33),
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(3, 0),
                node: 7,
                prop_key: edit_field_id::FLAGS,
                value: PropValue::U32(SCENE_FLAG_GRABBABLE),
            })
            .is_success());

        let mut box_defs = BoxDefs::default();
        // Seed a stale Manifest-style entry; projection must clear it for Material-only.
        box_defs.half_extents.insert(7, 0.33);
        box_defs.grabbable.insert(7);
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert!(
            !box_defs.half_extents.contains_key(&7),
            "Material-only HALF_EXTENT fallback removed"
        );
        assert!(
            !box_defs.grabbable.contains(&7),
            "FLAGS must not restore legacy Grab on Material authoring path"
        );
    }

    /// s-737: ObjectRoot / BoxMesh / Grabbable alone + FLAGS must not restore legacy Grab
    /// (draw may still use node HALF_EXTENT — draw gate is Material/MeshRenderer only).
    #[test]
    fn s737_component_authoring_kinds_suppress_legacy_flags_grab() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::{edit_field_id, SCENE_FLAG_GRABBABLE};
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        for (eid, kind) in [
            (20u32, ComponentKind::ObjectRoot),
            (21, ComponentKind::BoxMesh),
            (22, ComponentKind::Grabbable),
            (23, ComponentKind::BoxCollider),
        ] {
            let mut store = SceneStore::new();
            assert!(store.seed_node(eid, None));
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(1, 0),
                    component_id: 1,
                    owner: eid,
                    kind,
                })
                .is_success());
            assert!(store
                .apply_sparse(CrdtOp::SetProperty {
                    ts: OpTimestamp::new(2, 0),
                    node: eid,
                    prop_key: edit_field_id::HALF_EXTENT,
                    value: PropValue::F32(0.4),
                })
                .is_success());
            assert!(store
                .apply_sparse(CrdtOp::SetProperty {
                    ts: OpTimestamp::new(3, 0),
                    node: eid,
                    prop_key: edit_field_id::FLAGS,
                    value: PropValue::U32(SCENE_FLAG_GRABBABLE),
                })
                .is_success());

            let mut box_defs = BoxDefs::default();
            let mut scene_meshes = Vec::new();
            let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
            assert!(
                !box_defs.grabbable.contains(&eid),
                "{kind:?}: FLAGS must not restore legacy Grab on component authoring"
            );
            // Draw gate is Material/MeshRenderer only — HALF_EXTENT may still project.
            assert_eq!(box_defs.half_extents.get(&eid), Some(&0.4));
        }
    }

    /// s-737: hierarchy path projects draw/Grab without node HALF_EXTENT or FLAGS.
    #[test]
    fn s737_hierarchy_projects_without_node_half_extent_or_flags() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let mut store = SceneStore::new();
        let (box_e, assets, view, mesh, material, render) = (100u32, 101, 102, 103, 104, 105);
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: box_e,
                parent: None,
            })
            .is_success());
        for (eid, parent, lamport) in [
            (assets, box_e, 2u64),
            (view, box_e, 3),
            (mesh, assets, 4),
            (material, assets, 5),
            (render, view, 6),
        ] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: OpTimestamp::new(lamport, 0),
                    node: eid,
                    parent: Some(parent),
                })
                .is_success());
        }
        for (cid, owner, kind) in [
            (1u64, box_e, ComponentKind::ObjectRoot),
            (2, box_e, ComponentKind::Grabbable),
            (3, mesh, ComponentKind::BoxMesh),
            (4, material, ComponentKind::Material),
            (5, render, ComponentKind::MeshRenderer),
            (6, render, ComponentKind::BoxCollider),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 10, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(30, 0),
                component_id: 5,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(3),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(31, 0),
                component_id: 5,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(4),
            })
            .is_success());

        assert!(store.node_half_extent(box_e).is_none());
        assert!(store.node_half_extent(render).is_none());

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert!(box_defs.grabbable.contains(&box_e));
        assert!(!box_defs.grabbable.contains(&render));
        assert!(!box_defs.half_extents.contains_key(&box_e));
        assert_eq!(box_defs.half_extents.get(&render), Some(&0.5));
        assert_eq!(box_defs.grab_half_extent(box_e), 0.5);
    }

    #[test]
    fn s23_draw_uniform_staging_handles_256_plus_entities_without_cap() {
        use super::{DrawUniformStaging, Uniforms, INITIAL_DRAW_UNIFORM_CAPACITY};
        use glam::{Mat4, Vec3};

        let mut staging = DrawUniformStaging::new(256, INITIAL_DRAW_UNIFORM_CAPACITY);
        let stride = staging.stride();
        assert_eq!(stride % 256, 0);
        assert!(stride as usize >= std::mem::size_of::<Uniforms>());

        // Floor (1) + Meshes (64) + Boxes (256) + Remotes (16) = 337 slots (> old 16-slot cap).
        let total = 1 + 64 + 256 + 16;
        let mut offsets = Vec::with_capacity(total);
        for i in 0..total {
            let u = Uniforms::with_model(
                Mat4::IDENTITY,
                Mat4::from_translation(Vec3::new(i as f32, 0.0, 0.0)),
                [1.0, 1.0, 1.0, 1.0],
            );
            let off = staging.push(&u).expect("slot within dynamic pool limit");
            assert_eq!(off, (i as u32) * stride);
            offsets.push(off);
        }
        assert_eq!(staging.slot_count(), total);
        assert_eq!(staging.bytes().len(), total * (stride as usize));
        assert_eq!(offsets.len(), total);
    }

    #[test]
    fn s23_draw_uniform_staging_reuses_buffer_zero_realloc_in_steady_state() {
        use super::{DrawUniformStaging, Uniforms, INITIAL_DRAW_UNIFORM_CAPACITY};
        use glam::Mat4;

        let mut staging = DrawUniformStaging::new(256, INITIAL_DRAW_UNIFORM_CAPACITY);
        let u = Uniforms::with_model(Mat4::IDENTITY, Mat4::IDENTITY, [1.0, 1.0, 1.0, 1.0]);

        // Frame 1: grow beyond initial 64 capacity to 256 slots.
        staging.begin_pass();
        for _ in 0..256 {
            assert!(staging.push(&u).is_some());
        }
        let cap_after_warmup = staging.byte_capacity();

        // Steady state: 10 frames of 256 slots must not reallocate.
        for _ in 0..10 {
            staging.begin_pass();
            for _ in 0..256 {
                assert!(staging.push(&u).is_some());
            }
            assert_eq!(staging.byte_capacity(), cap_after_warmup);
        }
    }

    #[test]
    fn s23_draw_uniform_staging_enforces_max_slots_and_custom_alignment() {
        use super::{align_uniform_stride, DrawUniformStaging, Uniforms};
        use glam::Mat4;

        let stride_512 = align_uniform_stride(std::mem::size_of::<Uniforms>(), 512);
        assert_eq!(stride_512 % 512, 0);
        assert!(stride_512 as usize >= std::mem::size_of::<Uniforms>());

        let mut staging = DrawUniformStaging::with_max_slots(512, 2, 3);
        let u = Uniforms::with_model(Mat4::IDENTITY, Mat4::IDENTITY, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(staging.push(&u), Some(0));
        assert_eq!(staging.push(&u), Some(stride_512));
        assert_eq!(staging.push(&u), Some(stride_512 * 2));
        let len_at_cap = staging.bytes().len();
        assert_eq!(staging.push(&u), None);
        assert_eq!(staging.slot_count(), 3);
        assert_eq!(staging.bytes().len(), len_at_cap);
    }

    #[test]
    fn s772_unit_sphere_mesh_presets_have_outward_ccw_winding_unit_normals_and_orthogonal_tangents()
    {
        use super::unit_sphere_mesh;
        use glam::Vec3;

        for segments in alchemy_shared_sim::SPHERE_MESH_SEGMENT_COUNTS {
            let (verts, indices) = unit_sphere_mesh(segments);
            assert!(!verts.is_empty());
            assert_eq!(indices.len() % 3, 0);

            for v in &verts {
                let p = Vec3::from_array(v.position);
                let n = Vec3::from_array(v.normal);
                let t = Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]);
                assert!(
                    (p.length() - 0.5).abs() < 1e-4,
                    "sphere vertex must lie on radius 0.5 shell, got {}",
                    p.length()
                );
                assert!(
                    (n.length() - 1.0).abs() < 1e-4,
                    "normal must be unit length, got {}",
                    n.length()
                );
                assert!(
                    (p.normalize() - n).length() < 1e-4,
                    "normal must match outward radial direction"
                );
                assert!(
                    (t.length() - 1.0).abs() < 1e-4,
                    "tangent must be unit length, got {}",
                    t.length()
                );
                assert!(
                    n.dot(t).abs() < 1e-4,
                    "tangent must be orthogonal to normal, dot={}",
                    n.dot(t)
                );
                assert!((v.tangent[3] - 1.0).abs() < 1e-6);
            }

            let mut non_degenerate = 0usize;
            for tri in indices.as_chunks::<3>().0 {
                let p0 = Vec3::from_array(verts[tri[0] as usize].position);
                let p1 = Vec3::from_array(verts[tri[1] as usize].position);
                let p2 = Vec3::from_array(verts[tri[2] as usize].position);
                let cross = (p1 - p0).cross(p2 - p0);
                if cross.length_squared() < 1e-10 {
                    // Pole cap triangle is degenerate along the pole vertex; skip winding check.
                    continue;
                }
                non_degenerate += 1;
                let avg_n = (Vec3::from_array(verts[tri[0] as usize].normal)
                    + Vec3::from_array(verts[tri[1] as usize].normal)
                    + Vec3::from_array(verts[tri[2] as usize].normal))
                .normalize();
                assert!(
                    cross.dot(avg_n) > 0.0,
                    "triangle {tri:?} must have outward CCW winding (segs={segments})"
                );
            }
            assert!(non_degenerate > 0);
        }
    }

    #[test]
    fn s772_project_render_defs_sphere_draw_cross_entity_box_swap_and_late_join() {
        use super::{project_render_defs_from_scene_store, BoxDefs, ProceduralDrawShape};
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            ComponentKind, CrdtOp, OpTimestamp, PropValue, RoomSnapshot, SceneStore,
        };

        let mut store = SceneStore::new();
        let root = 300u32;
        let render = 301u32;
        let asset = 302u32;
        assert!(store.seed_node(root, None));
        assert!(store.seed_node(render, Some(root)));
        assert!(store.seed_node(asset, Some(root)));

        for (lamport, cid, owner, kind) in [
            (1, 10u64, root, ComponentKind::ObjectRoot),
            (2, 11, root, ComponentKind::Grabbable),
            (3, 12, render, ComponentKind::MeshRenderer),
            (4, 13, render, ComponentKind::Material),
            (5, 14, asset, ComponentKind::SphereMesh),
            (6, 15, asset, ComponentKind::SphereCollider),
            (7, 16, asset, ComponentKind::BoxMesh),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(lamport, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }

        for (lamport, cid, key, val) in [
            (
                8,
                14u64,
                edit_field_id::SPHERE_MESH_RADIUS,
                PropValue::F32(0.8),
            ),
            (
                9,
                14,
                edit_field_id::SPHERE_MESH_SEGMENTS,
                PropValue::U32(2),
            ), // High = 36
            (
                10,
                15,
                edit_field_id::SPHERE_COLLIDER_RADIUS,
                PropValue::F32(0.9),
            ),
            (
                11,
                12,
                edit_field_id::MESH_RENDERER_MESH,
                PropValue::ComponentRef(14),
            ),
            (
                12,
                12,
                edit_field_id::MESH_RENDERER_MATERIAL,
                PropValue::ComponentRef(13),
            ),
        ] {
            assert!(store
                .apply(CrdtOp::SetComponentProperty {
                    ts: OpTimestamp::new(lamport, 0),
                    component_id: cid,
                    prop_key: key,
                    value: val,
                })
                .is_success());
        }

        let mut box_defs = BoxDefs::default();
        let mut scene_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert!(box_defs.grabbable.contains(&root));
        assert!(!box_defs.grabbable.contains(&render));
        assert!(!box_defs.grabbable.contains(&asset));
        assert_eq!(box_defs.grab_half_extent(root), 0.9);
        assert_eq!(box_defs.draw_shape(root), None);
        assert_eq!(
            box_defs.draw_shape(render),
            Some(ProceduralDrawShape::Sphere {
                radius: 0.8,
                segments: 36,
            })
        );
        assert_eq!(box_defs.half_extents.get(&render), Some(&0.8));

        // Late Join roundtrip restores identical ProceduralDrawShape::Sphere.
        let snap = RoomSnapshot::from_scene_store(&store, 1, 1, [0u8; 32]);
        let decoded = RoomSnapshot::from_proto(&snap.to_proto());
        let late_store = decoded.to_scene_store();
        let mut late_defs = BoxDefs::default();
        let mut late_meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&late_store, &mut late_defs, &mut late_meshes);
        assert_eq!(late_defs.draw_shape(render), box_defs.draw_shape(render));
        assert_eq!(late_defs.grab_half_extent(root), 0.9);
        assert!(late_defs.grabbable.contains(&root));

        // Swapping MeshRenderer.MESH from SphereMesh -> anisotropic BoxMesh flips draw_shape to Box.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(13, 0),
                component_id: 16,
                prop_key: edit_field_id::BOX_MESH_SIZE,
                value: PropValue::F32x3([0.25, 0.5, 1.0]),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(14, 0),
                component_id: 12,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(16),
            })
            .is_success());
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert_eq!(
            box_defs.draw_shape(render),
            Some(ProceduralDrawShape::Box {
                half_extents: [0.25, 0.5, 1.0],
            })
        );

        // Clearing MeshRenderer.MESH to 0 (unresolved) removes stale draw_shapes and half_extents.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(15, 0),
                component_id: 12,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(0),
            })
            .is_success());
        let _ = project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
        assert_eq!(box_defs.draw_shape(render), None);
        assert!(!box_defs.draw_shapes.contains_key(&render));
        assert!(!box_defs.half_extents.contains_key(&render));
    }

    /// s-788: When a child Slot under an `ObjectRoot` carries `RigidBody + Grabbable`,
    /// client hit resolution (`collect_grabbable_display_poses`) and hover highlight
    /// (`grab_highlight_matches_drawn_in_store`) align on the child `RigidBody` root rather
    /// than the outer `ObjectRoot`, matching host physics projection.
    #[test]
    fn s788_client_hit_and_highlight_align_with_child_rigid_body_under_object_root() {
        use std::collections::HashMap;

        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue};

        use crate::scene::mesh_gpu::project_render_defs_from_scene_store;
        use crate::scene::shared_state::{
            collect_grabbable_display_poses, grab_highlight_matches_drawn_in_store,
        };
        use crate::scene::{BoxDefs, EntityPose};

        let (root, body, mesh_slot, mat_slot, render) = (10u32, 20u32, 30u32, 31u32, 32u32);
        let mut store = alchemy_shared_sim::SceneStore::new();
        let ts = |l: u64| OpTimestamp::new(l, 1);

        for (node, parent, l) in [
            (root, None, 1),
            (body, Some(root), 2),
            (mesh_slot, Some(body), 3),
            (mat_slot, Some(body), 4),
            (render, Some(body), 5),
        ] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: ts(l),
                    node,
                    parent,
                })
                .is_success());
        }
        for (cid, owner, kind, l) in [
            (101, root, ComponentKind::ObjectRoot, 6),
            (102, root, ComponentKind::Grabbable, 7),
            (103, body, ComponentKind::RigidBody, 8),
            (104, body, ComponentKind::Grabbable, 9),
            (105, mesh_slot, ComponentKind::BoxMesh, 10),
            (106, mat_slot, ComponentKind::Material, 11),
            (107, render, ComponentKind::MeshRenderer, 12),
            (108, render, ComponentKind::BoxCollider, 13),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: ts(l),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        for (prop_key, target, l) in [
            (edit_field_id::MESH_RENDERER_MESH, 105u64, 14),
            (edit_field_id::MESH_RENDERER_MATERIAL, 106u64, 15),
        ] {
            assert!(store
                .apply(CrdtOp::SetComponentProperty {
                    ts: ts(l),
                    component_id: 107,
                    prop_key,
                    value: PropValue::ComponentRef(target),
                })
                .is_success());
        }

        let mut defs = BoxDefs::default();
        let mut meshes = Vec::new();
        let _ = project_render_defs_from_scene_store(&store, &mut defs, &mut meshes);
        assert!(
            defs.grabbable.contains(&body),
            "child RigidBody+Grabbable must be grabbable"
        );
        assert!(
            !defs.grabbable.contains(&root),
            "outer ObjectRoot must not duplicate grab authority over child RigidBody"
        );
        assert!(defs.half_extents.contains_key(&render));

        let mut wires = HashMap::new();
        for (eid, x) in [(root, 0.0), (body, 1.0), (render, 1.5)] {
            wires.insert(
                eid,
                EntityPose {
                    x,
                    y: 1.0,
                    z: 0.0,
                    ..Default::default()
                },
            );
        }

        let hit_boxes = collect_grabbable_display_poses(&store, &defs, &wires, |_eid, wire| wire);
        assert_eq!(hit_boxes.len(), 1);
        assert_eq!(
            hit_boxes[0].0, body,
            "drawn descendant render(32) must resolve Grab target to child RigidBody(20)"
        );
        assert!((hit_boxes[0].1.x - 1.5).abs() < 1e-6);
        assert!(grab_highlight_matches_drawn_in_store(&store, body, render));
        assert!(!grab_highlight_matches_drawn_in_store(&store, root, render));
    }

    #[test]
    fn s812_default_room_floor_projects_procedural_quad_draw_shape() {
        use super::{project_render_defs_from_scene_store, BoxDefs, ProceduralDrawShape};
        use alchemy_shared_sim::demo::{
            demo_scene_entries, seed_demo_scene_components, DEMO_FLOOR_ENTITY_ID, DEMO_FLOOR_SPAN_M,
        };
        use alchemy_shared_sim::SceneStore;

        let entries = demo_scene_entries();
        let mut store = SceneStore::new();
        for e in &entries {
            let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
            assert!(store.seed_node(e.entity_id, parent));
        }
        seed_demo_scene_components(&mut store);

        let mut defs = BoxDefs::default();
        let mut meshes = Vec::new();
        project_render_defs_from_scene_store(&store, &mut defs, &mut meshes);

        assert_eq!(
            defs.draw_shape(DEMO_FLOOR_ENTITY_ID),
            Some(ProceduralDrawShape::Quad {
                width: DEMO_FLOOR_SPAN_M,
                depth: DEMO_FLOOR_SPAN_M,
            })
        );
        assert!(!defs.grabbable.contains(&DEMO_FLOOR_ENTITY_ID));
        assert!(!defs.planar_mirrors.contains_key(&DEMO_FLOOR_ENTITY_ID));

        let mirror_id = alchemy_shared_sim::demo::DEMO_MIRROR_ENTITY_ID;
        assert_eq!(
            defs.draw_shape(mirror_id),
            Some(ProceduralDrawShape::Quad {
                width: alchemy_shared_sim::demo::DEMO_MIRROR_WIDTH_M,
                depth: alchemy_shared_sim::demo::DEMO_MIRROR_HEIGHT_M,
            })
        );
        let mirror_view = defs.planar_mirrors.get(&mirror_id).copied();
        assert_eq!(
            mirror_view,
            Some(alchemy_shared_sim::PlanarMirrorView {
                max_distance: alchemy_shared_sim::PLANAR_MIRROR_DEFAULT_MAX_DISTANCE,
                resolution_scale: alchemy_shared_sim::PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
                layer_mode: alchemy_shared_sim::PlanarMirrorLayerMode::AvatarsOnly,
            })
        );
        assert!(!defs.grabbable.contains(&mirror_id));
    }

    #[test]
    fn s814_static_mesh_projects_into_box_defs_static_meshes_separately_from_legacy_and_procedural()
    {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let hex = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
        let uri = format!("alch:///blob/{hex}");
        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        assert!(store.seed_node(50, None));

        // Legacy SceneEntry.blake3 entity (1) coexists with component-authored StaticMesh entity (50).
        store.apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(1, 1),
            node: 1,
            prop_key: edit_field_id::BLAKE3,
            value: PropValue::Bytes(hex.as_bytes().to_vec()),
        });
        for (idx, (cid, kind)) in [
            (5001u64, ComponentKind::StaticMesh),
            (5002u64, ComponentKind::MeshRenderer),
            (5003u64, ComponentKind::Material),
        ]
        .into_iter()
        .enumerate()
        {
            store.apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(10 + idx as u64, 1),
                owner: 50,
                component_id: cid,
                kind,
            });
        }
        store.apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(20, 1),
            component_id: 5001,
            prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
            value: PropValue::Bytes(uri.into_bytes()),
        });
        store.apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(21, 1),
            component_id: 5002,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(5001),
        });
        store.apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(22, 1),
            component_id: 5002,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(5003),
        });

        let mut defs = BoxDefs::default();
        let mut legacy_meshes = Vec::new();
        project_render_defs_from_scene_store(&store, &mut defs, &mut legacy_meshes);

        // Entity 1 stays in legacy `scene_meshes`; entity 50 projects strictly to `static_meshes`.
        assert_eq!(legacy_meshes, vec![(1, hex.to_string())]);
        assert_eq!(
            defs.static_meshes.get(&50).map(std::sync::Arc::as_ref),
            Some(hex)
        );
        assert!(!defs.static_meshes.contains_key(&1));
        assert!(!defs.draw_shapes.contains_key(&50));
        assert!(!defs.half_extents.contains_key(&50));

        // Disabling StaticMesh removes entity 50 from `static_meshes`.
        store.apply(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(30, 1),
            component_id: 5001,
            enabled: false,
        });
        project_render_defs_from_scene_store(&store, &mut defs, &mut legacy_meshes);
        assert!(!defs.static_meshes.contains_key(&50));
    }

    #[test]
    fn s883_project_render_defs_projects_box_collider_anisotropic_size_and_offset() {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let mut store = SceneStore::new();
        assert!(store.seed_node(60, None));
        for (lamport, cid, kind) in [
            (1, 6001, ComponentKind::ObjectRoot),
            (2, 6002, ComponentKind::Grabbable),
            (3, 6003, ComponentKind::BoxCollider),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(lamport, 1),
                    component_id: cid,
                    owner: 60,
                    kind,
                })
                .is_success());
        }
        let size = [0.6_f32, 0.05, 0.02];
        let offset = [0.0_f32, 0.35, -0.01];
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(4, 1),
                component_id: 6003,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: PropValue::F32x3(size),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(5, 1),
                component_id: 6003,
                prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
                value: PropValue::F32x3(offset),
            })
            .is_success());

        let mut defs = super::BoxDefs::default();
        let mut meshes = Vec::new();
        super::mesh_gpu::project_render_defs_from_scene_store(&store, &mut defs, &mut meshes);

        assert!(defs.grabbable.contains(&60));
        assert_eq!(
            defs.grab_hit_obb(60),
            super::pose_uniforms::GrabHitObb {
                half_extents: size,
                offset,
            }
        );
    }
}
