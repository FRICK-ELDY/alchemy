//! Safety & layout tests for `gateway_scene` crystal drag/bridge interaction (s-983):
//! - Stuck-grab prevention on mid-drag release, out-of-bounds, cursor leave, focus loss, and boot restore
//! - Unobstructed primary Welcome CTA reachability at any stage
//! - Multi-viewport crystal/pedestal projection & hit separation

#![forbid(unsafe_code)]

use std::time::Instant;

use glam::Vec3;

use crate::system_ui::{welcome_layout_rects, OnboardingShell, SystemUi, UiAction, WidgetId};

use super::hit_test::{hit_test_crystal, hit_test_pedestal, project_garden_world_to_screen};
use super::interaction::GardenInteractionState;
use super::scene::{crystal_object_for_state, garden_focus_ndc_offset, pedestal_object};
use super::state::{
    GardenInputGate, GardenInteractiveRegion, GardenKey, GardenPointerOutcome, GardenTouchPhase,
    GardenVisualState,
};

fn welcome_gate() -> GardenInputGate {
    GardenInputGate {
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
    }
}

fn welcome_region(w: f32, h: f32) -> GardenInteractiveRegion {
    let g = welcome_layout_rects(w, h).garden;
    let rect = [g.x, g.y, g.w, g.h];
    let focus_ndc_offset = garden_focus_ndc_offset(w, h, Some(rect));
    GardenInteractiveRegion {
        canvas_w: w,
        canvas_h: h,
        rect,
        camera: super::locomotion::GardenCameraSpec::Overview { focus_ndc_offset },
    }
}

fn crystal_center(region: GardenInteractiveRegion, visual: GardenVisualState) -> [f32; 2] {
    let obj = crystal_object_for_state(visual);
    match project_garden_world_to_screen(region, Vec3::from_array(obj.position)) {
        Some(pos) => pos,
        None => panic!("crystal must project in front of camera for region {region:?}"),
    }
}

fn pedestal_center(region: GardenInteractiveRegion) -> [f32; 2] {
    let obj = pedestal_object();
    match project_garden_world_to_screen(region, Vec3::from_array(obj.position)) {
        Some(pos) => pos,
        None => panic!("pedestal must project in front of camera for region {region:?}"),
    }
}

fn find_welcome_start_center(ui: &SystemUi) -> [f32; 2] {
    if let Some(layout) = ui.page_overlay() {
        if let Some(hit) = layout
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::WelcomeStart)
        {
            let [x, y, w, h] = hit.rect;
            return [x + w * 0.5, y + h * 0.5];
        }
    }
    panic!("WelcomeStart button must be present on Welcome screen");
}

#[test]
fn mid_drag_release_out_of_bounds_cursor_leave_focus_loss_and_boot_restore_leave_no_stuck_grab() {
    let gate = welcome_gate();
    let region = welcome_region(1280.0, 720.0);
    let t0 = Instant::now();

    // 1. Mid-drag release outside pedestal -> releases drag and restores origin phase (Idle).
    let mut garden = GardenInteractionState::default();
    let start = crystal_center(region, garden.visual_state());
    let [rx, ry, rw, rh] = region.rect;
    let empty_corner = [rx + rw - 16.0, ry + 16.0];
    let _ = garden.on_pointer_button(gate, Some(region), start, true, false, t0);
    assert!(garden.is_dragging());
    let _ = garden.on_pointer_move(gate, Some(region), empty_corner, false, t0);
    let _ = garden.on_pointer_button(gate, Some(region), empty_corner, false, false, t0);
    assert!(!garden.is_dragging());
    assert!(!garden.is_pressed());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // 2. Dragging outside garden region rect & releasing -> releases drag cleanly.
    let _ = garden.on_pointer_button(gate, Some(region), start, true, false, t0);
    assert!(garden.is_dragging());
    let out_of_bounds = [rx - 40.0, ry + rh + 40.0];
    let _ = garden.on_pointer_move(gate, Some(region), out_of_bounds, false, t0);
    assert!(!garden.is_pedestal_hovered());
    let _ = garden.on_pointer_button(gate, Some(region), out_of_bounds, false, false, t0);
    assert!(!garden.is_dragging());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // 3. Cursor leaving window mid-drag (`clear_pointer_hover`) -> releases drag cleanly.
    let _ = garden.on_pointer_button(gate, Some(region), start, true, false, t0);
    let _ = garden.on_pointer_move(gate, Some(region), empty_corner, false, t0);
    assert!(garden.is_dragging());
    garden.clear_pointer_hover();
    assert!(!garden.is_dragging());
    assert!(!garden.is_pressed());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // 4. Window focus loss (`clear_transient`) mid-drag -> releases drag & focus cleanly.
    let _ = garden.on_pointer_button(gate, Some(region), start, true, false, t0);
    let _ = garden.on_pointer_move(gate, Some(region), empty_corner, false, t0);
    assert!(garden.is_dragging());
    garden.clear_transient();
    assert!(!garden.is_dragging());
    assert!(!garden.is_pressed());
    assert!(!garden.is_keyboard_focused());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // 5. Async boot restore succeeds (Welcome -> MainHub): gate disables garden interaction
    //    and releases any in-progress drag immediately.
    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.rebuild();
    assert!(ui.state.step1_shows_welcome());

    let _ = garden.on_pointer_button(gate, Some(region), start, true, false, t0);
    let _ = garden.on_pointer_move(gate, Some(region), empty_corner, false, t0);
    assert!(garden.is_dragging());

    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.shell = OnboardingShell::MainHub;
    assert!(!ui.state.step1_shows_welcome());
    let post_restore_gate = GardenInputGate {
        welcome_active: ui.state.step1_shows_welcome(),
        ..gate
    };
    assert!(!post_restore_gate.allows_interaction());
    let _ = garden.on_pointer_move(post_restore_gate, Some(region), empty_corner, false, t0);
    assert!(!garden.is_dragging());
    assert!(!garden.is_pressed());
    assert!(!garden.is_keyboard_focused());
}

#[test]
fn primary_welcome_action_remains_reachable_mid_drag_mid_build_and_after_completion() {
    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.rebuild();
    assert!(ui.state.step1_shows_welcome());

    let cta_pos = find_welcome_start_center(&ui);
    let gate = welcome_gate();
    let region = welcome_region(1280.0, 720.0);
    let t0 = Instant::now();

    // Case A: Mid-drag -> clicking WelcomeStart releases drag and executes primary CTA.
    let mut garden = GardenInteractionState::default();
    let c_pos = crystal_center(region, garden.visual_state());
    let _ = garden.on_pointer_button(gate, Some(region), c_pos, true, false, t0);
    assert!(garden.is_dragging());
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), cta_pos, true, true, t0),
        GardenPointerOutcome::Ignored
    );
    assert!(!garden.is_dragging());
    assert_eq!(
        ui.on_click(cta_pos[0], cta_pos[1]),
        UiAction::ApplyOperatorEndpoints
    );

    // Case B: Mid-build (`BridgeBuilding`) -> WelcomeStart remains immediately clickable.
    let mut ui_mid = SystemUi::new();
    ui_mid.set_canvas_size(1280, 720);
    ui_mid.state.open = true;
    ui_mid.rebuild();
    let mut garden_mid = GardenInteractionState::default();
    let _ = garden_mid.on_keyboard_action(gate, GardenKey::FocusToggle, t0);
    let _ = garden_mid.on_keyboard_action(gate, GardenKey::Activate, t0);
    let _ = garden_mid.on_keyboard_action(gate, GardenKey::Activate, t0);
    assert!(matches!(
        garden_mid.phase(),
        GardenTouchPhase::BridgeBuilding { .. }
    ));
    assert_eq!(
        garden_mid.on_pointer_button(gate, Some(region), cta_pos, true, true, t0),
        GardenPointerOutcome::Ignored
    );
    assert_eq!(
        ui_mid.on_click(cta_pos[0], cta_pos[1]),
        UiAction::ApplyOperatorEndpoints
    );

    // Case C: After bridge completion -> no blocking dialog; WelcomeStart remains immediately clickable.
    let mut ui2 = SystemUi::new();
    ui2.set_canvas_size(1280, 720);
    ui2.state.open = true;
    ui2.rebuild();
    let mut garden2 = GardenInteractionState::default();
    garden2.set_reduced_motion(true, t0);
    let _ = garden2.on_keyboard_action(gate, GardenKey::FocusToggle, t0);
    let _ = garden2.on_keyboard_action(gate, GardenKey::Activate, t0);
    let _ = garden2.on_keyboard_action(gate, GardenKey::Activate, t0);
    assert_eq!(garden2.phase(), GardenTouchPhase::BridgeComplete);
    assert_eq!(
        garden2.on_pointer_button(gate, Some(region), cta_pos, true, true, t0),
        GardenPointerOutcome::Ignored
    );
    assert_eq!(
        ui2.on_click(cta_pos[0], cta_pos[1]),
        UiAction::ApplyOperatorEndpoints
    );
}

#[test]
fn crystal_and_pedestal_remain_aligned_and_distinct_across_viewports() {
    let visual = GardenVisualState::default();
    for (w, h) in [
        (480.0_f32, 800.0_f32),
        (639.0, 720.0),
        (640.0, 480.0),
        (960.0, 540.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
        (3440.0, 1440.0),
    ] {
        let region = welcome_region(w, h);
        let [rx, ry, rw, rh] = region.rect;
        let [cx, cy] = crystal_center(region, visual);
        let [px, py] = pedestal_center(region);

        assert!(
            cx >= rx && cx < rx + rw && cy >= ry && cy < ry + rh,
            "crystal ({cx:.1}, {cy:.1}) must project inside garden rect {:?} at {w}x{h}",
            region.rect
        );
        assert!(
            px >= rx && px < rx + rw && py >= ry && py < ry + rh,
            "pedestal ({px:.1}, {py:.1}) must project inside garden rect {:?} at {w}x{h}",
            region.rect
        );
        assert!(
            hit_test_crystal(region, visual, cx, cy),
            "crystal center must hit crystal at {w}x{h}"
        );
        assert!(
            hit_test_pedestal(region, px, py),
            "pedestal center must hit pedestal at {w}x{h}"
        );
        assert!(
            !hit_test_crystal(region, visual, px, py),
            "pedestal center must not false-hit idle crystal at {w}x{h}"
        );
        assert!(
            !hit_test_pedestal(region, cx, cy),
            "idle crystal center must not false-hit pedestal at {w}x{h}"
        );
    }
}
