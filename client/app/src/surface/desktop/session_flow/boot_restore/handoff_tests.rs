//! Integration tests for async boot restore → garden crystal release → Home (`MainHub`) handoff (s-984).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::poll_boot_restore_with_vault_and_handoff;
use crate::api::auth::{AuthSession, AuthUser};
use crate::api::operator::BootRestoreEvaluation;
use crate::api::refresh_vault::MemoryRefreshVault;
use crate::gateway_scene::{
    crystal_screen_center_for_test, garden_focus_ndc_offset, GardenHandoffController,
    GardenHandoffEvent, GardenInputGate, GardenInteractionState, GardenInteractiveRegion,
    GardenKey, GardenPointerOutcome, GardenVisibilityInput,
};
use crate::prefs::operator::{
    persist_remember_me_for_binding, prefs_env_lock_for_tests, save, Endpoints, OnboardingPrefs,
};
use crate::scene::SharedState;
use crate::surface::desktop::support::should_finish_session_enter;
use crate::system_ui::{welcome_layout_rects, OnboardingShell, SystemUi};

struct PrefsDirGuard {
    prev: Option<std::ffi::OsString>,
    dir: std::path::PathBuf,
}

impl PrefsDirGuard {
    fn enter(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "alchemy_s984_restore_handoff_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let prev = std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR");
        std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);
        Self { prev, dir }
    }
}

impl Drop for PrefsDirGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(val) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", val),
            None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn boot_restore_releases_crystal_focus_before_moving_to_main_hub_and_keeps_live_contract() {
    let _env_lock = prefs_env_lock_for_tests();
    let _guard = PrefsDirGuard::enter("release_before_home");
    let auth_url = "https://auth.s984.example";
    let world_url = "https://world.s984.example";
    let op_id = "11111111-1111-4111-8111-111111111111";
    let vault = MemoryRefreshVault::default();

    let mut prefs = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        ..Default::default()
    };
    prefs.reconcile_observed_operator(auth_url, op_id, "s984.example");
    save(&prefs);
    assert!(persist_remember_me_for_binding(
        auth_url,
        Some(op_id),
        "alice",
        "rt-s984",
        &vault,
        |_| {},
    ));

    let shared = Arc::new(SharedState::new_for_test());
    shared.apply_endpoints(&Endpoints {
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        assets_url: "https://assets.s984.example".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });

    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.rebuild();

    let mut controller = GardenHandoffController::new();
    let mut garden = GardenInteractionState::default();
    let vis = GardenVisibilityInput {
        session_enter_active: false,
        in_room: false,
        pending_room_bind: false,
    };
    let gate = GardenInputGate {
        garden_visible: controller.allows_input(vis),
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
    let t0 = Instant::now();
    // Focus crystal via keyboard AND actively grab/drag crystal with pointer during async restore.
    let _ = garden.on_keyboard_action(gate, GardenKey::FocusToggle, t0);
    let g = welcome_layout_rects(1280.0, 720.0).garden;
    let rect = [g.x, g.y, g.w, g.h];
    let region = GardenInteractiveRegion {
        canvas_w: 1280.0,
        canvas_h: 720.0,
        rect,
        camera: crate::gateway_scene::GardenCameraSpec::Overview {
            focus_ndc_offset: garden_focus_ndc_offset(1280.0, 720.0, Some(rect)),
        },
    };
    let crystal_pos = match crystal_screen_center_for_test(region, &garden) {
        Some(pos) => pos,
        None => panic!("crystal must project inside welcome garden region"),
    };
    let press_outcome = garden.on_pointer_button(gate, Some(region), crystal_pos, true, false, t0);
    assert!(matches!(
        press_outcome,
        GardenPointerOutcome::Consumed { .. }
    ));
    assert!(garden.is_keyboard_focused());
    assert!(garden.is_dragging());
    assert!(garden.is_pressed());

    let epoch = shared.auth_work_epoch();
    let gate_gen = shared.assets_operator_gate_gen();
    let gen = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        "https://assets.s984.example".into(),
        gate_gen,
        epoch,
        BootRestoreEvaluation::Restored {
            session: AuthSession {
                access_token: "acc-alice".into(),
                refresh_token: Some("rt-s984-next".into()),
                token_type: "Bearer".into(),
                expires_in: 900,
                user: AuthUser {
                    user_id: "uid-alice".into(),
                    username: "alice".into(),
                    email: "alice@s984.example".into(),
                    email_verified: true,
                },
            },
            rotated_refresh: "rt-s984-next".into(),
            expected_operator_id: Some(op_id.into()),
            decision: crate::api::operator::PreConnectDecision::Verified {
                operator: crate::api::auth::OperatorIdentity {
                    operator_id: op_id.into(),
                    display_name: "S984 Lab".into(),
                    handle_domain: "s984.example".into(),
                },
            },
        },
    );

    let mut auth_job = None;
    let mut affiliation_job = None;
    let callback_ran = AtomicBool::new(false);
    poll_boot_restore_with_vault_and_handoff(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
        || {
            let _ = controller.apply_event(GardenHandoffEvent::BootRestoreSucceeded, &mut garden);
            assert!(!garden.is_dragging());
            assert!(!garden.is_keyboard_focused());
            callback_ran.store(true, Ordering::SeqCst);
        },
    );

    assert!(callback_ran.load(Ordering::SeqCst));
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
    assert_eq!(
        ui.state.connection.home_logged_in_as.as_deref(),
        Some("alice")
    );
    assert!(!garden.is_dragging());
    assert!(!garden.is_keyboard_focused());

    // Live finish contract stays unchanged.
    assert!(!should_finish_session_enter(None, 1, t0));
    assert!(should_finish_session_enter(
        Some(t0),
        1,
        t0 + Duration::from_millis(10)
    ));
}

#[test]
fn boot_restore_clears_gateway_prefs_modal_state() {
    let _env_lock = prefs_env_lock_for_tests();
    let _guard = PrefsDirGuard::enter("s1017_boot_restore_gateway_prefs");
    let auth_url = "https://auth.s1017.example";
    let world_url = "https://world.s1017.example";
    let op_id = "22222222-2222-4222-8222-222222222222";
    let vault = MemoryRefreshVault::default();

    let mut prefs = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        ..Default::default()
    };
    prefs.reconcile_observed_operator(auth_url, op_id, "s1017.example");
    save(&prefs);
    assert!(persist_remember_me_for_binding(
        auth_url,
        Some(op_id),
        "alice",
        "rt-s1017",
        &vault,
        |_| {},
    ));

    let shared = Arc::new(SharedState::new_for_test());
    shared.apply_endpoints(&Endpoints {
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        assets_url: "https://assets.s1017.example".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });

    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.rebuild();

    let [x, y, w, h] = ui
        .chrome_overlay()
        .and_then(|layer| {
            layer
                .hits
                .iter()
                .rev()
                .find(|h| h.widget == crate::system_ui::WidgetId::GatewayPrefsOpen)
                .map(|h| h.rect)
        })
        .unwrap_or_else(|| panic!("Step1Operator must expose GatewayPrefsOpen"));
    let _ = ui.on_click(x + w * 0.5, y + h * 0.5);
    assert!(ui.state.gateway_prefs_open);
    assert!(ui.state.gateway_prefs_focus.is_some());
    assert!(ui.state.gateway_prefs_return_focus.is_some());

    let epoch = shared.auth_work_epoch();
    let gate_gen = shared.assets_operator_gate_gen();
    let gen = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        "https://assets.s1017.example".into(),
        gate_gen,
        epoch,
        BootRestoreEvaluation::Restored {
            session: AuthSession {
                access_token: "acc-alice".into(),
                refresh_token: Some("rt-s1017-next".into()),
                token_type: "Bearer".into(),
                expires_in: 900,
                user: AuthUser {
                    user_id: "uid-alice".into(),
                    username: "alice".into(),
                    email: "alice@s1017.example".into(),
                    email_verified: true,
                },
            },
            rotated_refresh: "rt-s1017-next".into(),
            expected_operator_id: Some(op_id.into()),
            decision: crate::api::operator::PreConnectDecision::Verified {
                operator: crate::api::auth::OperatorIdentity {
                    operator_id: op_id.into(),
                    display_name: "S1017 Lab".into(),
                    handle_domain: "s1017.example".into(),
                },
            },
        },
    );

    let mut auth_job = None;
    let mut affiliation_job = None;
    poll_boot_restore_with_vault_and_handoff(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
        || {},
    );

    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
    assert!(!ui.state.gateway_prefs_open);
    assert_eq!(ui.state.gateway_prefs_focus, None);
    assert_eq!(ui.state.gateway_prefs_return_focus, None);
}

#[test]
fn boot_restore_blocked_mismatch_clears_gateway_prefs_modal_state() {
    let _env_lock = prefs_env_lock_for_tests();
    let _guard = PrefsDirGuard::enter("s1017_boot_restore_blocked_mismatch");
    let auth_url = "https://auth.s1017-mismatch.example";
    let world_url = "https://world.s1017-mismatch.example";
    let vault = MemoryRefreshVault::default();

    let shared = Arc::new(SharedState::new_for_test());
    shared.apply_endpoints(&Endpoints {
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        assets_url: "https://assets.s1017-mismatch.example".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });

    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.rebuild();

    let [x, y, w, h] = ui
        .page_overlay()
        .and_then(|layer| {
            layer
                .hits
                .iter()
                .rev()
                .find(|h| h.widget == crate::system_ui::WidgetId::GatewayPrefsOpen)
                .map(|h| h.rect)
        })
        .unwrap_or_else(|| panic!("Step2Auth must expose GatewayPrefsOpen"));
    let _ = ui.on_click(x + w * 0.5, y + h * 0.5);
    assert!(ui.state.gateway_prefs_open);
    assert!(ui.state.gateway_prefs_focus.is_some());
    assert!(ui.state.gateway_prefs_return_focus.is_some());

    let epoch = shared.auth_work_epoch();
    let gate_gen = shared.assets_operator_gate_gen();
    let gen = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        "https://assets.s1017-mismatch.example".into(),
        gate_gen,
        epoch,
        BootRestoreEvaluation::Blocked {
            decision: crate::api::operator::PreConnectDecision::Mismatch(
                crate::api::operator::PreConnectMismatch::SavedOperatorDisagree {
                    expected_operator_id: "op-expected".into(),
                    observed_operator_id: "op-other".into(),
                    observed_display_name: "Other Lab".into(),
                    observed_handle_domain: "other.example".into(),
                },
            ),
            notice: crate::api::operator::PreConnectNotice {
                category: crate::api::operator::PreConnectCategory::Mismatch,
                status_line: "operator mismatch".into(),
                affiliation_override: Some(crate::api::auth::AffiliationState::OperatorMismatch {
                    endpoint: auth_url.into(),
                    expected_operator_id: "op-expected".into(),
                    observed_operator_id: "op-other".into(),
                    observed_display_name: "Other Lab".into(),
                    observed_handle_domain: "other.example".into(),
                }),
            },
            mismatch_halt: Some(crate::api::operator::BootRestoreMismatchHalt {
                expected_operator_id: "op-expected".into(),
                observed_operator_id: "op-other".into(),
                observed_handle_domain: "other.example".into(),
            }),
        },
    );

    let mut auth_job = None;
    let mut affiliation_job = None;
    poll_boot_restore_with_vault_and_handoff(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
        || {},
    );

    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(!ui.state.gateway_prefs_open);
    assert_eq!(ui.state.gateway_prefs_focus, None);
    assert_eq!(ui.state.gateway_prefs_return_focus, None);
}
