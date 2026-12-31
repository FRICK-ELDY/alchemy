//! Desktop event-loop entrypoint (`run`) and frame-pacing env parser.
//!
//! Guarantees: initializes `App` with `SharedState` / `DesktopRole` and drives the winit
//! `EventLoop` until exit.
//! Non-guarantees: OpenXR runtime lifecycle or Zenoh transport setup outside `session_flow`.

use std::collections::HashSet;
use std::sync::Arc;

use anyhow::Result;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;

use crate::context_radial::{ContextRadialState, ContextRadialUix};
use crate::host_supervisor;
use crate::mesh::CpuMesh;
use crate::prefs;
use crate::scene::{DesktopPov, SharedState};
use crate::spatial_lens::SpatialLensController;
use crate::surface::hotswitch::DesktopRole;
use crate::system_ui::dash_panel::{DashPanelPack, DesktopViewportController};
use crate::system_ui::{DashTab, OnboardingShell, SystemUi};

use super::{hud_help, hud_toast, session_flow, App};

/// True when `ALCHEMY_REDUCED_MOTION` env explicitly requests reduced motion (cached once at boot).
pub(in crate::surface::desktop) fn env_reduced_motion_enabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        std::env::var("ALCHEMY_REDUCED_MOTION")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    })
}

/// Parse optional `ALCHEMY_MAX_FPS` env value into a per-frame pacing interval (#574).
///
/// Unset, empty, `0`, or non-numeric returns `None` (default uncapped `ControlFlow::Poll`).
pub(super) fn parse_max_fps_interval(raw: Option<&str>) -> Option<std::time::Duration> {
    let fps: u32 = raw?.trim().parse().ok()?;
    if fps == 0 {
        return None;
    }
    let clamped = fps.min(1000);
    Some(std::time::Duration::from_nanos(
        1_000_000_000 / u64::from(clamped),
    ))
}

pub fn run(
    mesh: CpuMesh,
    shared: Arc<SharedState>,
    zenoh: Option<zenoh::Session>,
    role: DesktopRole,
    #[cfg(feature = "xr-emulator")] emu: Option<Arc<crate::surface::xr_emu::EmuShared>>,
) -> Result<()> {
    let t_surface_setup = std::time::Instant::now();
    // Dev target/: build missing sibling host-server off the UI/Auth path (#433).
    host_supervisor::spawn_warm_dev_host_bin();
    let frame_interval = parse_max_fps_interval(std::env::var("ALCHEMY_MAX_FPS").ok().as_deref());
    if let Some(iv) = frame_interval {
        log::info!(
            "desktop frame pacing enabled: ALCHEMY_MAX_FPS (~{:.1} ms/frame)",
            iv.as_secs_f64() * 1000.0
        );
    }
    let event_loop = EventLoop::new()?;
    if let Some(iv) = frame_interval {
        event_loop.set_control_flow(ControlFlow::WaitUntil(std::time::Instant::now() + iv));
    } else {
        event_loop.set_control_flow(ControlFlow::Poll);
    }
    let mut ui = SystemUi::new();
    ui.state.room.home_room_id = shared.get_room_id().to_string();
    let prefs = prefs::operator::load();
    ui.state.connection.operator = prefs.operator;
    ui.state.connection.custom_host = prefs.custom_host.clone();
    // Restore Advanced individual mode only for Custom; otherwise re-expand from host.
    ui.state.connection.custom_endpoints_manual =
        prefs.custom_endpoints_manual && prefs.operator == prefs::operator::OperatorKind::Custom;
    if ui.state.connection.custom_endpoints_manual {
        ui.state.set_custom_endpoints(&prefs.endpoints());
    } else {
        ui.state.refresh_custom_endpoints_from_host();
    }
    ui.state.server_operator = prefs.server_operator;
    ui.state.show_desktop_hud_help = prefs.show_desktop_hud_help;
    ui.state.reduced_motion = prefs.reduced_motion;
    ui.state.lightweight_display = prefs.lightweight_display;
    ui.state.show_fps_hud = prefs.show_fps_hud;
    ui.state.locale = prefs.locale;
    ui.state.connection.connection_profiles = prefs.recent_profiles();
    let laser_cfg = crate::prefs::laser::load();
    ui.state.laser = laser_cfg;
    ui.state.hotswitch_available = role == DesktopRole::Companion;
    ui.state.hotswitch_auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    ui.state.hotswitch_suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    ui.state.refresh_hotswitch_label();
    let (joined, authenticated, username) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.is_joined(), g.is_authenticated(), g.username.clone()))
        .unwrap_or((false, false, None));
    // x0148: tier from the restored token (fail-closed → minor when none).
    session_flow::sync_viewer_age_tier(&mut ui, &shared);
    // Boot never auto-joins; `joined` is defensive only (should be false at surface start).
    if joined {
        ui.state.connection.home_logged_in_as = username;
        ui.state.connection.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.room.worlds_in_room = true;
        ui.state.connection.home_status = "In room - use Session for Leave / Host Rescue".into();
        ui.state.room.worlds_status = "In room - Leave or Host Rescue from Session".into();
    } else {
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        if authenticated {
            ui.state.connection.home_logged_in_as = username;
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            // ASCII hyphen (not em-dash) so this label stays on Tier1 MSDF until i18n lands.
            ui.state.connection.home_status = "Signed in - join a public session".into();
        } else if shared.boot_restore_active() {
            // s-974 / s-993: Remember Me restore is running off the UI thread; keep Step1/Step2
            // interactive and display a non-blocking status until it finishes or is cancelled.
            ui.state.connection.shell = if !prefs.operator_chosen {
                OnboardingShell::Step1Operator
            } else {
                OnboardingShell::Step2Auth
            };
            let boot_auth = shared.get_auth_url();
            let boot_world = shared.get_world_url();
            let boot_assets = shared.get_assets_url();
            ui.state.connection.connection_status.begin_probe(
                &boot_auth,
                &boot_world,
                &boot_assets,
                false,
            );
            ui.state.connection.home_status = session_flow::CHECKING_SIGN_IN_STATUS.into();
        } else if let Some(outcome) = shared.take_pre_connect_probe_outcome_if_current() {
            shared.record_assets_operator_decision(
                outcome.assets_gate_gen,
                &outcome.auth_url,
                &outcome.world_url,
                &outcome.assets_url,
                &outcome.decision,
            );
            let boot_gen = ui.state.connection.connection_status.begin_probe(
                &outcome.auth_url,
                &outcome.world_url,
                &outcome.assets_url,
                false,
            );
            let _ = ui.state.connection.connection_status.apply_decision(
                boot_gen,
                &outcome.auth_url,
                &outcome.world_url,
                &outcome.assets_url,
                &outcome.decision,
            );
            if let Some(notice) = outcome.notice {
                if let Some(aff) = notice.affiliation_override {
                    ui.state.connection.home_affiliation = aff;
                    ui.state.connection.shell = OnboardingShell::Step1Operator;
                } else {
                    ui.state.connection.shell = if !prefs.operator_chosen {
                        OnboardingShell::Step1Operator
                    } else {
                        OnboardingShell::Step2Auth
                    };
                }
                ui.state.connection.home_status = notice.status_line;
            } else {
                ui.state.connection.shell = if !prefs.operator_chosen {
                    OnboardingShell::Step1Operator
                } else {
                    OnboardingShell::Step2Auth
                };
            }
        } else if let Some(rec) = prefs.mismatch_record_for(&shared.get_auth_url()) {
            ui.state.connection.shell = OnboardingShell::Step1Operator;
            let boot_world = shared.get_world_url();
            let boot_assets = shared.get_assets_url();
            shared.assets_operator_gate.block_persisted_mismatch(
                &rec.auth_url,
                &boot_world,
                &boot_assets,
                &rec.expected_operator_id,
                &rec.observed_operator_id,
            );
            ui.state
                .connection
                .connection_status
                .set_persisted_mismatch(
                    &rec.auth_url,
                    &boot_world,
                    &boot_assets,
                    &rec.expected_operator_id,
                    &rec.observed_operator_id,
                );
            ui.state.connection.home_affiliation =
                crate::api::auth::AffiliationState::OperatorMismatch {
                    endpoint: rec.auth_url.clone(),
                    expected_operator_id: rec.expected_operator_id.clone(),
                    observed_operator_id: rec.observed_operator_id.clone(),
                    observed_display_name: String::new(),
                    observed_handle_domain: rec.observed_handle_domain.clone().unwrap_or_default(),
                };
            ui.state.connection.home_status =
                "Operator ID mismatch - auto sign-in halted; confirm or reset".into();
        } else if !prefs.operator_chosen {
            ui.state.connection.shell = OnboardingShell::Step1Operator;
            ui.state.connection.home_status = "Choose where to connect".into();
        } else {
            ui.state.connection.shell = OnboardingShell::Step2Auth;
            ui.state.connection.home_status = "Sign in to continue".into();
        }
    }
    // x0048: sticky asset failure → Home status (not Coin fixture).
    if shared.overlay_asset_home_status(&mut ui.state.connection.home_status) {
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        if ui.state.connection.shell == OnboardingShell::MainHub {
            ui.state.connection.shell = OnboardingShell::Dash;
        }
    }
    // Seed SharedState so XR can pull the same logical shell before first redraw.
    ui.mark_dash_logic_dirty();
    ui.push_dash_logic(&shared);
    let last_owns_input = role.owns_input(&shared.presentation);
    let boot_catalog = ui.state.connection.shell == OnboardingShell::MainHub
        && ui.state.connection.home_logged_in_as.is_some()
        && !joined;
    let mut app = App {
        mesh,
        shared,
        window: None,
        gpu: None,
        ui,
        zenoh,
        role,
        #[cfg(feature = "xr-emulator")]
        emu,
        cursor: (0.0, 0.0),
        primary_down: false,
        keys_down: HashSet::new(),
        modifiers: ModifiersState::default(),
        half_speed: false,
        desktop_pov: DesktopPov::FirstPerson,
        look_captured: false,
        device_look_active: false,
        pending_cursor_look: (0.0, 0.0),
        skip_cursor_warp: false,
        last_cursor: None,
        blank_cursor: None,
        held_grab: None,
        grab_needs_release: false,
        grab_down: false,
        context_radial: ContextRadialState::default(),
        context_uix: ContextRadialUix::new(),
        context_sync: crate::context_radial::ContextRadialSyncTracker::new(),
        context_board: None,
        context_pointer: (480.0, 270.0),
        context_leave_miss: 0,
        dash_pack: DashPanelPack::default(),
        world_ui: crate::world_ui::UixEngine::new(),
        world_ui_hover: crate::world_ui::WorldUiHoverState::default(),
        world_ui_volatile: crate::world_ui::WorldUiVolatileState::new(),
        dual_editor: crate::dual_editor::DualEditorInteraction::new(),
        node_browser: crate::node_browser::NodeBrowserController::new(),
        world_ui_hit: None,
        ui_upload_headers: Vec::new(),
        ui_upload_prims: Vec::new(),
        last_grab_miss_log: None,
        last_grab_scale_scrub: None,
        hud_toast: hud_toast::HudToastState::default(),
        hud_help: hud_help::HudHelpState::default(),
        auth_job: None,
        affiliation_job: None,
        waiting_session_job: None,
        last_owns_input,
        mesh_epoch: 0,
        pending_room_bind: None,
        room_bind_progress_painted: false,
        session_async: session_flow::SessionAsync::start(),
        ime_allowed_latched: false,
        ime_cursor_area_latched: None,
        viewport: DesktopViewportController::new(),
        viewport_pointer_cleared: false,
        catalog_thumbnails: crate::system_ui::catalog_thumbnails::CatalogThumbnailCache::new(),
        last_thumb_scope: None,
        garden: crate::gateway_scene::GardenInteractionState::default(),
        garden_locomotion: crate::gateway_scene::GardenLocomotionState::new(),
        garden_laser_grab: crate::gateway_scene::GardenLaserGrabController::new(),
        garden_laser_feedback: crate::gateway_scene::GardenLaserFeedback::OpenAir,
        garden_handoff: crate::gateway_scene::GardenHandoffController::new(),
        #[cfg(feature = "ai-experimental")]
        ai_consent: crate::ai_consent::AiConsentController::with_default_stdio(),
        garden_scenery: crate::gateway_scene::GardenSceneryController::new(),
        ime_suppress_key_text: None,
        ime_suppress_enter_at: None,
        lens: SpatialLensController::new(),
        tools: crate::tools::ToolEquipState::new(),
        gizmo_mesh_visible: false,
        frame_interval,
        next_redraw_at: None,
        avatar_import: crate::avatar_import::AvatarImportController::new(),
    };
    if app.ui.state.reduced_motion || env_reduced_motion_enabled() {
        app.garden
            .set_reduced_motion(true, std::time::Instant::now());
    }
    // silent / remember-me MainHub entry — same catalog load as LoginOk / RegisterOk.
    if boot_catalog {
        session_flow::start_worlds_catalog_refresh(&mut app.ui, &app.shared, &mut app.auth_job);
    }
    if authenticated {
        session_flow::start_affiliation_fetch(&mut app.ui, &app.shared, &mut app.affiliation_job);
    }
    app.shared
        .boot_timing
        .record_span(crate::boot_timing::BootSpan::SurfaceSetup, t_surface_setup);
    event_loop.run_app(&mut app)?;
    Ok(())
}
