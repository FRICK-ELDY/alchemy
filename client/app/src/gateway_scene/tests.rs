//! Unit tests for `gateway_scene` (s-981): bundled shapes, WGSL validation, lifecycle isolation,
//! fallback behavior, zero network/host/shared-entity leakage, and Welcome framing.

#![forbid(unsafe_code)]

use glam::{Vec3, Vec4};

use crate::mesh::{
    unit_cone_cpu_mesh, unit_cube_cpu_mesh, unit_octahedron_cpu_mesh, unit_sphere_cpu_mesh,
};
use crate::scene::SharedState;
use crate::system_ui::{welcome_layout_rects, SystemUi, UiAction};

use super::gpu::{GardenDrawUniform, GardenVertex};
use super::lifecycle::{should_render_garden, GardenRenderOutcome, GardenVisibilityInput};
use super::renderer::GatewaySceneRenderer;
use super::scene::{
    build_minimal_garden_objects, garden_focus_ndc_offset, garden_view_proj, GardenRole,
    GardenShape,
};
use super::shaders::validate_garden_wgsl;

#[test]
fn minimal_garden_uses_only_bundled_shapes_and_contains_island_pedestal_crystal() {
    let objects = build_minimal_garden_objects();
    assert!(!objects.is_empty());

    let has_role = |role: GardenRole| objects.iter().any(|o| o.role == role);
    assert!(has_role(GardenRole::NearIsland), "must include near island");
    assert!(has_role(GardenRole::FarIsland), "must include far island");
    assert!(has_role(GardenRole::Pedestal), "must include pedestal");
    assert!(has_role(GardenRole::Crystal), "must include crystal");
    assert!(has_role(GardenRole::GuideDot), "must include light guide");

    for obj in &objects {
        assert!(obj.position.iter().all(|v| v.is_finite()));
        assert!(obj.rotation_euler_y.is_finite());
        assert!(obj.scale.iter().all(|v| v.is_finite() && v.abs() > 1e-4));
        assert!(obj
            .base_color
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        assert!(obj
            .emissive
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        assert!(obj.model_matrix().is_finite());
        assert!(obj.normal_matrix().is_finite());

        let mesh = match obj.shape {
            GardenShape::Cube => unit_cube_cpu_mesh(),
            GardenShape::Octahedron => unit_octahedron_cpu_mesh(),
            GardenShape::Cone => unit_cone_cpu_mesh(12),
            GardenShape::Sphere => unit_sphere_cpu_mesh(12),
        };
        assert!(!mesh.positions.is_empty());
        assert_eq!(mesh.positions.len(), mesh.normals.len());
        assert!(!mesh.indices.is_empty());
        assert!(mesh.base_color.is_none(), "no external texture required");
    }
}

#[test]
fn garden_wgsl_parses_and_validates_offline() {
    if let Err(err) = validate_garden_wgsl() {
        panic!("gateway_scene WGSL failed naga validation: {err}");
    }
}

#[test]
fn garden_lifecycle_hides_on_join_host_and_in_room_and_restores_on_failure_or_leave() {
    let pre_room = GardenVisibilityInput {
        session_enter_active: false,
        in_room: false,
        pending_room_bind: false,
    };
    assert!(should_render_garden(pre_room));

    // Join / Host begins -> hidden immediately.
    let entering = GardenVisibilityInput {
        session_enter_active: true,
        in_room: false,
        pending_room_bind: false,
    };
    assert!(!should_render_garden(entering));

    // Deferred room bind pending -> still hidden.
    let binding = GardenVisibilityInput {
        session_enter_active: false,
        in_room: false,
        pending_room_bind: true,
    };
    assert!(!should_render_garden(binding));

    // Live in room -> hidden (0 garden draws after entry).
    let in_room = GardenVisibilityInput {
        session_enter_active: false,
        in_room: true,
        pending_room_bind: false,
    };
    assert!(!should_render_garden(in_room));

    // Join / Host failure or Leave clears session flags -> garden restores automatically.
    assert!(should_render_garden(pre_room));
}

#[test]
fn garden_init_failure_falls_back_cleanly_while_menu_remains_operable() {
    let renderer = GatewaySceneRenderer::from_init_result(Err(anyhow::anyhow!(
        "simulated pipeline creation failure"
    )));
    assert!(!renderer.is_ready());

    // Even when garden init failed, Dash Welcome remains operable with zero panic.
    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.rebuild();
    assert!(ui.state.step1_shows_welcome());
    let action = ui.on_home_enter();
    assert_eq!(
        action,
        UiAction::ApplyOperatorEndpoints,
        "primary menu action must still work under garden fallback"
    );
}

#[test]
fn garden_creates_zero_shared_entities_zero_host_spawns_and_zero_network_sessions() {
    let shared = SharedState::new_for_test();
    assert_eq!(shared.scene_store.load().entity_ids().len(), 0);
    assert!(!shared.host_supervisor.is_running());

    // Building the garden scene and framing it must touch zero shared state, zero Zenoh, zero host.
    let objects = build_minimal_garden_objects();
    let (_view, _proj, vp) = garden_view_proj(16.0 / 9.0, [0.2, 0.0]);
    assert!(!objects.is_empty());
    assert!(vp.is_finite());

    assert_eq!(
        shared.scene_store.load().entity_ids().len(),
        0,
        "garden must not create shared SceneStore entities"
    );
    assert!(
        !shared.host_supervisor.is_running(),
        "garden must not spawn local host-server"
    );
    let wire_cap_none = shared.wire_cap.lock().map(|g| g.is_none()).unwrap_or(false);
    assert!(wire_cap_none, "garden must not open Zenoh wire_cap");
    let intent_none = shared
        .intent_session
        .lock()
        .map(|g| g.is_none())
        .unwrap_or(false);
    assert!(intent_none, "garden must not open an Intent session");
    let not_joined = shared.auth.lock().map(|g| !g.is_joined()).unwrap_or(false);
    assert!(not_joined, "garden must not join any room");

    // Verify outcome enum contract for hidden vs fallback states.
    assert_ne!(
        GardenRenderOutcome::SkippedHidden,
        GardenRenderOutcome::FallbackBackground
    );
}

#[test]
fn welcome_garden_framing_projects_crystal_inside_unobstructed_garden_region() {
    let objects = build_minimal_garden_objects();
    let crystal = match objects.iter().find(|o| o.role == GardenRole::Crystal) {
        Some(c) => c,
        None => panic!("crystal missing from minimal garden"),
    };
    let crystal_pos = Vec3::from_array(crystal.position);

    for (w, h) in [
        (480.0_f32, 800.0_f32),
        (960.0, 540.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
        (3440.0, 1440.0),
    ] {
        let layout = welcome_layout_rects(w, h);
        let g = layout.garden;
        let offset = garden_focus_ndc_offset(w, h, Some([g.x, g.y, g.w, g.h]));
        let (_view, _proj, vp) = garden_view_proj(w / h, offset);
        let clip = vp * Vec4::new(crystal_pos.x, crystal_pos.y, crystal_pos.z, 1.0);
        assert!(
            clip.w > 0.0,
            "crystal must be in front of camera at {w}x{h}"
        );
        let ndc_x = clip.x / clip.w;
        let ndc_y = clip.y / clip.w;
        let screen_x = (ndc_x * 0.5 + 0.5) * w;
        let screen_y = (0.5 - ndc_y * 0.5) * h;

        assert!(
            screen_x >= g.x && screen_x <= g.x + g.w && screen_y >= g.y && screen_y <= g.y + g.h,
            "crystal ({screen_x:.1}, {screen_y:.1}) must project inside garden rect {g:?} at {w}x{h}"
        );
    }
}

#[test]
fn camera_and_focus_offset_sanitize_non_finite_and_degenerate_inputs() {
    assert_eq!(garden_focus_ndc_offset(1280.0, 720.0, None), [0.0, 0.0]);
    assert_eq!(
        garden_focus_ndc_offset(0.0, 720.0, Some([0.0, 0.0, 100.0, 100.0])),
        [0.0, 0.0]
    );
    assert_eq!(
        garden_focus_ndc_offset(1280.0, -10.0, Some([0.0, 0.0, 100.0, 100.0])),
        [0.0, 0.0]
    );
    assert_eq!(
        garden_focus_ndc_offset(f32::NAN, 720.0, Some([0.0, 0.0, 100.0, 100.0])),
        [0.0, 0.0]
    );
    assert_eq!(
        garden_focus_ndc_offset(1280.0, 720.0, Some([f32::INFINITY, 0.0, 100.0, 100.0])),
        [0.0, 0.0]
    );
    assert_eq!(
        garden_focus_ndc_offset(1280.0, 720.0, Some([0.0, 0.0, 0.5, 100.0])),
        [0.0, 0.0]
    );

    for (aspect, offset) in [
        (f32::NAN, [f32::NAN, f32::INFINITY]),
        (f32::INFINITY, [f32::NEG_INFINITY, 10.0]),
        (0.0, [-10.0, 10.0]),
        (-1.5, [0.0, 0.0]),
    ] {
        let (view, proj, vp) = garden_view_proj(aspect, offset);
        assert!(
            view.is_finite(),
            "view must stay finite for aspect={aspect}"
        );
        assert!(
            proj.is_finite(),
            "proj must stay finite for aspect={aspect}"
        );
        assert!(vp.is_finite(), "vp must stay finite for aspect={aspect}");
    }
}

#[test]
fn gpu_vertex_and_uniform_layouts_match_wgsl_contract() {
    assert_eq!(std::mem::size_of::<GardenVertex>(), 24);
    assert_eq!(std::mem::size_of::<GardenDrawUniform>(), 160);
    assert_eq!(std::mem::size_of::<GardenDrawUniform>() % 16, 0);
}

#[test]
fn t_touch_and_reaction_latency_measurements_track_single_clock_and_stay_within_budget_contract() {
    use std::time::{Duration, Instant};

    use super::hit_test::project_garden_world_to_screen;
    use super::interaction::GardenInteractionState;
    use super::scene::crystal_object_for_state;
    use super::state::{GardenInputGate, GardenInteractiveRegion};
    use crate::boot_timing::BootTiming;

    let t0 = Instant::now();
    let bt = BootTiming::with_t0(t0);
    assert!(bt.snapshot().t_touch_ms.is_none());

    let t_menu = t0 + Duration::from_millis(550);
    let t_touch = t0 + Duration::from_millis(552);
    assert!(bt.mark_menu_ready_at(t_menu));
    assert!(bt.mark_touch_ready_at(t_touch));
    let snap = bt.snapshot();
    let (Some(menu_ms), Some(touch_ms)) = (snap.t_menu_ms, snap.t_touch_ms) else {
        panic!("both t_menu_ms and t_touch_ms must be recorded");
    };
    assert!((touch_ms - menu_ms) >= 0.0);
    assert!((touch_ms - menu_ms) <= 250.0);

    let g = welcome_layout_rects(1280.0, 720.0).garden;
    let rect = [g.x, g.y, g.w, g.h];
    let region = GardenInteractiveRegion {
        canvas_w: 1280.0,
        canvas_h: 720.0,
        rect,
        camera: super::locomotion::GardenCameraSpec::Overview {
            focus_ndc_offset: garden_focus_ndc_offset(1280.0, 720.0, Some(rect)),
        },
    };
    let gate = GardenInputGate {
        garden_visible: true,
        renderer_ready: true,
        owns_input: true,
        dash_open: true,
        welcome_active: true,
        modal_active: false,
        text_input_active: false,
        warning_active: false,
        context_radial_open: false,
        look_captured: false,
    };
    let mut garden = GardenInteractionState::default();
    let crystal = crystal_object_for_state(garden.visual_state());
    let Some(center) = project_garden_world_to_screen(region, Vec3::from_array(crystal.position))
    else {
        panic!("crystal must project in front of camera");
    };
    let input_at = t0 + Duration::from_secs(1);
    let presented_at = input_at + Duration::from_millis(8);

    let _ = garden.on_pointer_button(gate, Some(region), center, true, false, input_at);
    assert!(garden.has_pending_visual_change());
    let measured = garden.complete_visual_change(presented_at);
    assert!(measured.is_some_and(|ms| (ms - 8.0).abs() < 0.05));
    assert!(!garden.has_pending_visual_change());
    assert!(garden.last_reaction_ms().is_some_and(|ms| ms <= 100.0));

    // clear_transient / clear_pointer_hover must discard stale pending timestamps so modal or
    // focus-loss pauses never inflate the next reaction measurement.
    let _ = garden.on_pointer_button(gate, Some(region), center, true, false, input_at);
    assert!(garden.has_pending_visual_change());
    garden.clear_pointer_hover();
    assert!(!garden.is_hovered());
    assert!(!garden.is_pressed());
    assert!(garden.is_keyboard_focused());
    assert!(!garden.has_pending_visual_change());

    let _ = garden.on_pointer_button(gate, Some(region), center, true, false, input_at);
    garden.clear_transient();
    assert!(!garden.is_keyboard_focused());
    assert!(!garden.has_pending_visual_change());
}

#[test]
fn all_visual_states_fit_within_preallocated_gpu_uniform_capacity() {
    use super::scene::{fill_garden_objects, CRYSTAL_IDLE_POS, MAX_GARDEN_OBJECTS};
    use super::state::{GardenTouchPhase, GardenVisualState};

    let mut scratch = Vec::with_capacity(MAX_GARDEN_OBJECTS);
    let initial_cap = scratch.capacity();
    for phase in [
        GardenTouchPhase::Idle,
        GardenTouchPhase::FirstScaffoldSpawned,
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 },
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 2 },
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 3 },
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 4 },
        GardenTouchPhase::BridgeComplete,
    ] {
        for hovered in [false, true] {
            for pedestal_hovered in [false, true] {
                for dragging in [false, true] {
                    for reduced_motion in [false, true] {
                        let visual = GardenVisualState {
                            phase,
                            hovered,
                            pedestal_hovered,
                            pressed: dragging,
                            dragging,
                            keyboard_focused: hovered,
                            reduced_motion,
                            drag_world_pos: dragging.then_some(CRYSTAL_IDLE_POS),
                        };
                        fill_garden_objects(&mut scratch, visual);
                        assert!(
                            scratch.len() <= MAX_GARDEN_OBJECTS,
                            "object count {} exceeded MAX_GARDEN_OBJECTS ({MAX_GARDEN_OBJECTS})",
                            scratch.len()
                        );
                        assert_eq!(
                            scratch.capacity(),
                            initial_cap,
                            "fill_garden_objects must not reallocate scratch Vec"
                        );
                    }
                }
            }
        }
    }
}
