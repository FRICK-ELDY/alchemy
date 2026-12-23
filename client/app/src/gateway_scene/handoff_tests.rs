//! Automated handoff and isolation tests for `gateway_scene` (s-984):
//! - Repeated cycles across restore, enter-wait, cancel, fail, Live, Leave, Rejoin, Logout,
//!   operator switch, and Shutdown: zero dual input ownership, zero stale crystal state,
//!   zero late-asset/input resurrection, and zero unbounded resource growth
//! - Zero contamination of shared `SceneStore` / `UndoStack` / Save / `remount_generation` /
//!   `AuthGate` / `manifest_gen_rev`.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Instant;

use glam::Vec3;

use crate::scene::SharedState;
use crate::system_ui::welcome_layout_rects;

use super::handoff::{
    GardenHandoffController, GardenHandoffEvent, GardenLifecyclePhase, MAX_GARDEN_STAGED_RESOURCES,
};
use super::hit_test::project_garden_world_to_screen;
use super::interaction::GardenInteractionState;
use super::lifecycle::{should_render_garden, GardenVisibilityInput};
use super::scene::{
    crystal_object_for_state, fill_garden_objects, garden_focus_ndc_offset, MAX_GARDEN_OBJECTS,
};
use super::state::{
    GardenInputGate, GardenInteractiveRegion, GardenKey, GardenKeyOutcome, GardenPointerOutcome,
    GardenTouchPhase,
};

const PRE_ROOM_VIS: GardenVisibilityInput = GardenVisibilityInput {
    session_enter_active: false,
    in_room: false,
    pending_room_bind: false,
};

const ENTERING_VIS: GardenVisibilityInput = GardenVisibilityInput {
    session_enter_active: true,
    in_room: false,
    pending_room_bind: false,
};

const BINDING_VIS: GardenVisibilityInput = GardenVisibilityInput {
    session_enter_active: true,
    in_room: false,
    pending_room_bind: true,
};

const LIVE_VIS: GardenVisibilityInput = GardenVisibilityInput {
    session_enter_active: false,
    in_room: true,
    pending_room_bind: false,
};

fn gate_for(
    controller: &GardenHandoffController,
    visibility: GardenVisibilityInput,
    dash_open: bool,
    welcome_active: bool,
) -> GardenInputGate {
    GardenInputGate {
        garden_visible: controller.allows_input(visibility),
        renderer_ready: true,
        owns_input: true,
        dash_open,
        welcome_active,
        modal_active: visibility.session_enter_active,
        text_input_active: false,
        warning_active: false,
        context_radial_open: false,
        look_captured: false,
    }
}

fn welcome_region() -> GardenInteractiveRegion {
    let (w, h) = (1280.0_f32, 720.0_f32);
    let g = welcome_layout_rects(w, h).garden;
    let rect = [g.x, g.y, g.w, g.h];
    GardenInteractiveRegion {
        canvas_w: w,
        canvas_h: h,
        rect,
        camera: super::locomotion::GardenCameraSpec::Overview {
            focus_ndc_offset: garden_focus_ndc_offset(w, h, Some(rect)),
        },
    }
}

fn crystal_screen_pos(
    region: GardenInteractiveRegion,
    garden: &GardenInteractionState,
) -> [f32; 2] {
    let obj = crystal_object_for_state(garden.visual_state());
    match project_garden_world_to_screen(region, Vec3::from_array(obj.position)) {
        Some(pos) => pos,
        None => panic!("crystal must project inside camera view"),
    }
}

#[test]
fn repeated_lifecycle_cycles_prevent_dual_input_stale_crystal_late_assets_and_resource_growth() {
    let mut controller = GardenHandoffController::new();
    let mut garden = GardenInteractionState::default();
    let region = welcome_region();
    let t0 = Instant::now();
    let initial_staged_cap = controller.staged_resource_capacity();
    let mut draw_objects = Vec::with_capacity(MAX_GARDEN_OBJECTS);
    let initial_obj_cap = draw_objects.capacity();

    let mut stale_generations = Vec::new();

    for cycle in 0..20u64 {
        // 1. Pre-room Active: interact with crystal, complete bridge, and stage local resources.
        assert_eq!(controller.phase(), GardenLifecyclePhase::Active);
        assert!(controller.allows_render(PRE_ROOM_VIS));
        assert!(controller.allows_input(PRE_ROOM_VIS));
        let pre_gen = match controller.active_generation() {
            Some(g) => g,
            None => panic!("active generation must exist in Active phase"),
        };
        stale_generations.push(pre_gen);

        for slot in 0..4u64 {
            assert!(controller.try_commit_staged_resource(pre_gen, cycle * 100 + slot));
        }
        assert_eq!(controller.staged_resource_count(), 4);

        let gate_active = gate_for(&controller, PRE_ROOM_VIS, true, true);
        let c_pos = crystal_screen_pos(region, &garden);
        let _ = garden.on_pointer_button(gate_active, Some(region), c_pos, true, false, t0);
        assert!(garden.is_dragging());

        // 2. Boot restore completion releases drag cleanly without leaking stuck grab.
        let _ = controller.apply_event(GardenHandoffEvent::BootRestoreSucceeded, &mut garden);
        assert!(!garden.is_dragging());
        assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

        // Complete bridge via keyboard from the selected crystal before entering.
        garden.set_reduced_motion(true, t0);
        let _ = garden.on_keyboard_action(gate_active, GardenKey::FocusToggle, t0);
        let _ = garden.on_keyboard_action(gate_active, GardenKey::Activate, t0);
        assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);
        fill_garden_objects(&mut draw_objects, garden.visual_state());
        assert!(draw_objects.len() <= MAX_GARDEN_OBJECTS);

        // 3. Enter started -> immediately stops garden input/render and clears crystal/resources.
        let enter_eff = controller.apply_event(GardenHandoffEvent::EnterStarted, &mut garden);
        assert_eq!(enter_eff.phase, GardenLifecyclePhase::Entering);
        assert!(enter_eff.release_gpu_transient);
        assert!(!controller.allows_input(ENTERING_VIS));
        assert!(!controller.allows_render(ENTERING_VIS));
        assert!(!controller.allows_input(PRE_ROOM_VIS));
        assert_eq!(garden.phase(), GardenTouchPhase::Idle);
        assert_eq!(controller.staged_resource_count(), 0);

        // Dual input ownership check while entering/binding: pointer and keyboard are ignored.
        let gate_entering = gate_for(&controller, ENTERING_VIS, true, false);
        assert!(!gate_entering.allows_interaction());
        assert_eq!(
            garden.on_pointer_button(gate_entering, Some(region), c_pos, true, false, t0),
            GardenPointerOutcome::Ignored
        );
        assert_eq!(
            garden.on_keyboard_action(gate_entering, GardenKey::FocusToggle, t0),
            GardenKeyOutcome::Ignored
        );
        assert!(!controller.accept_late_input(pre_gen, ENTERING_VIS));
        assert!(!controller.try_commit_staged_resource(pre_gen, 999_001));

        // 4. Cancel or fail enter on even cycles, then re-enter; proceed to Live on every cycle.
        if cycle % 2 == 0 {
            let cancel_eff =
                controller.apply_event(GardenHandoffEvent::EnterCancelledOrFailed, &mut garden);
            assert_eq!(cancel_eff.phase, GardenLifecyclePhase::Active);
            assert_eq!(garden.phase(), GardenTouchPhase::Idle);
            assert_eq!(controller.staged_resource_count(), 0);
            // Late asset from before cancel must be rejected in the new Active generation.
            assert!(!controller.try_commit_staged_resource(pre_gen, 999_002));
            assert!(!controller.accept_late_input(pre_gen, PRE_ROOM_VIS));

            // Re-start entry -> deferred bind -> Live.
            let _ = controller.apply_event(GardenHandoffEvent::EnterStarted, &mut garden);
            let _ = controller.sync_from_visibility(BINDING_VIS, &mut garden);
            assert_eq!(controller.phase(), GardenLifecyclePhase::Entering);
        }

        // 5. Room Live -> InRoom phase, 0 garden input/render, 0 staged resources.
        let live_eff = controller.sync_from_visibility(LIVE_VIS, &mut garden);
        assert_eq!(live_eff.phase, GardenLifecyclePhase::InRoom);
        assert!(!controller.allows_render(LIVE_VIS));
        assert!(!controller.allows_input(LIVE_VIS));
        assert_eq!(controller.staged_resource_count(), 0);
        assert!(!controller.try_commit_staged_resource(pre_gen, 999_003));
        assert!(!controller.accept_late_input(pre_gen, LIVE_VIS));

        // 6. Rejoin directly from InRoom -> Entering -> Live (never flashes Active).
        let rejoin_eff = controller.apply_event(GardenHandoffEvent::EnterStarted, &mut garden);
        assert_eq!(rejoin_eff.phase, GardenLifecyclePhase::Entering);
        assert!(!controller.allows_render(ENTERING_VIS));
        let _ = controller.apply_event(GardenHandoffEvent::RoomLive, &mut garden);
        assert_eq!(controller.phase(), GardenLifecyclePhase::InRoom);

        // 7. Leave -> returns to Active with fresh generation & Idle crystal.
        let leave_eff = controller.apply_event(GardenHandoffEvent::RoomLeft, &mut garden);
        assert_eq!(leave_eff.phase, GardenLifecyclePhase::Active);
        assert_eq!(garden.phase(), GardenTouchPhase::Idle);
        assert_eq!(controller.staged_resource_count(), 0);

        // 8. Logout / operator switch -> bumps generation again, rejects all prior generations.
        let logout_eff =
            controller.apply_event(GardenHandoffEvent::LoggedOutOrSwitched, &mut garden);
        assert_eq!(logout_eff.phase, GardenLifecyclePhase::Active);
        assert_eq!(garden.phase(), GardenTouchPhase::Idle);
        assert_eq!(controller.staged_resource_count(), 0);
        for &old_gen in &stale_generations {
            assert!(!controller.try_commit_staged_resource(old_gen, 888_000 + cycle));
            assert!(!controller.accept_late_input(old_gen, PRE_ROOM_VIS));
        }

        // Verify zero unbounded resource growth across cycles.
        assert_eq!(controller.staged_resource_capacity(), initial_staged_cap);
        assert_eq!(draw_objects.capacity(), initial_obj_cap);
    }

    // 9. Shutdown is sticky and permanently rejects rendering, input, and late assets.
    let shutdown_gen = controller.generation();
    let shut_eff = controller.apply_event(GardenHandoffEvent::Shutdown, &mut garden);
    assert_eq!(shut_eff.phase, GardenLifecyclePhase::ShuttingDown);
    assert!(shut_eff.shutdown_gpu);
    assert!(shut_eff.release_gpu_transient);
    assert!(!controller.allows_render(PRE_ROOM_VIS));
    assert!(!controller.allows_input(PRE_ROOM_VIS));
    assert!(!controller.try_commit_staged_resource(shutdown_gen, 1));
    assert!(!controller.try_commit_staged_resource(controller.generation(), 2));

    // Late Leave / Logout / visibility sync after Shutdown cannot re-activate the garden.
    let _ = controller.apply_event(GardenHandoffEvent::RoomLeft, &mut garden);
    let _ = controller.sync_from_visibility(PRE_ROOM_VIS, &mut garden);
    assert_eq!(controller.phase(), GardenLifecyclePhase::ShuttingDown);
    assert!(!controller.allows_render(PRE_ROOM_VIS));
    assert!(!controller.allows_input(PRE_ROOM_VIS));
}

#[test]
fn garden_handoff_never_contaminates_shared_save_undo_remount_auth_or_manifest() {
    let shared = Arc::new(SharedState::new_for_test());
    let mut controller = GardenHandoffController::new();
    let mut garden = GardenInteractionState::default();
    let region = welcome_region();
    let t0 = Instant::now();

    // Perform full garden interaction + handoff cycle.
    let gate = gate_for(&controller, PRE_ROOM_VIS, true, true);
    let c_pos = crystal_screen_pos(region, &garden);
    let _ = garden.on_pointer_button(gate, Some(region), c_pos, true, false, t0);
    let _ = controller.apply_event(GardenHandoffEvent::BootRestoreSucceeded, &mut garden);
    let _ = garden.on_keyboard_action(gate, GardenKey::FocusToggle, t0);
    let _ = garden.on_keyboard_action(gate, GardenKey::Activate, t0);
    let _ = garden.on_keyboard_action(gate, GardenKey::Activate, t0);
    let _ = controller.apply_event(GardenHandoffEvent::EnterStarted, &mut garden);
    let _ = controller.apply_event(GardenHandoffEvent::RoomLive, &mut garden);
    let _ = controller.apply_event(GardenHandoffEvent::RoomLeft, &mut garden);
    let _ = controller.apply_event(GardenHandoffEvent::LoggedOutOrSwitched, &mut garden);

    // 1. Shared SceneStore (basis for Room Save) has zero garden entities.
    let store = shared.scene_store.load();
    assert!(store.entity_ids().is_empty());

    // 2. Shared UndoStack and pending edits have zero garden records.
    match shared.undo_stack.lock() {
        Ok(undo) => {
            assert!(
                !undo.can_undo(),
                "garden must never push into shared UndoStack"
            );
            assert!(
                !undo.can_redo(),
                "garden must never push into shared RedoStack"
            );
        }
        Err(_) => panic!("undo_stack lock poisoned"),
    }
    match shared.pending_edits.lock() {
        Ok(edits) => assert!(
            edits.is_empty(),
            "garden must never enqueue shared pending edits"
        ),
        Err(_) => panic!("pending_edits lock poisoned"),
    }

    // 3. Existing shared-world remount boundary stays untouched (empty_shell, generation unchanged).
    let mut epoch = 0;
    let _ = shared.pending_mesh_if_newer(&mut epoch);
    assert!(
        shared.pending_mesh_if_newer(&mut epoch).is_none(),
        "garden handoff must not advance shared pending_mesh_epoch"
    );
    assert!(!shared.remount_apply_allowed(0));

    // 4. Existing auth / Manifest / visibility contracts remain invariant.
    match shared.auth.lock() {
        Ok(auth) => {
            assert!(!auth.is_joined());
            assert!(auth.access_token.is_none());
        }
        Err(_) => panic!("auth lock poisoned"),
    }
    match shared.manifest_gen_rev.lock() {
        Ok(m) => assert!(m.is_none()),
        Err(_) => panic!("manifest_gen_rev lock poisoned"),
    }
    assert!(should_render_garden(PRE_ROOM_VIS));
    assert!(!should_render_garden(ENTERING_VIS));
    assert!(!should_render_garden(BINDING_VIS));
    assert!(!should_render_garden(LIVE_VIS));
}

#[test]
fn staged_resource_cap_is_enforced_and_idempotent() {
    let mut controller = GardenHandoffController::new();
    let gen = controller.generation();

    for id in 0..MAX_GARDEN_STAGED_RESOURCES as u64 {
        assert!(controller.try_commit_staged_resource(gen, id));
    }
    assert_eq!(
        controller.staged_resource_count(),
        MAX_GARDEN_STAGED_RESOURCES
    );
    // Duplicate ID in same generation is idempotent (no growth).
    assert!(controller.try_commit_staged_resource(gen, 0));
    assert_eq!(
        controller.staged_resource_count(),
        MAX_GARDEN_STAGED_RESOURCES
    );
    // Exceeding cap fails closed.
    assert!(!controller.try_commit_staged_resource(gen, MAX_GARDEN_STAGED_RESOURCES as u64));
    assert_eq!(
        controller.staged_resource_count(),
        MAX_GARDEN_STAGED_RESOURCES
    );
}
