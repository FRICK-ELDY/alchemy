//! Responsive Dash regression suite across 5 Desktop viewports (s-979).
//!
//! Guarantees:
//! - Settings, Room, Inventory, Home/Create, Exit, Voice Report, ToS, and SessionEnter
//!   remain reachable (including narrow Back navigation, long device names, warnings,
//!   and last scrollable items) at 480x800, 960x540, 1280x720, 1920x1080, and 3440x1440.
//! - Modal overlays block background elements from being clicked or scrolled.
//! - HUD (clock / FPS / voice meter), chrome hits, and focused IME rect stay inside
//!   the same logical viewport bounds.

use super::*;
use crate::voice::control::{DeviceRow, DeviceSnapshot, TransmitHaltNotice};
use crate::voice::report::{
    Avail, ClipSource, FrozenView, Reason, RecentRow, ReportView, StepView, Target,
};
use voice_ui::{VoicePeerRow, VoiceView};

const MATRIX: [(u32, u32); 5] = [
    (480, 800),
    (960, 540),
    (1280, 720),
    (1920, 1080),
    (3440, 1440),
];

fn assert_rect_in_viewport(rect: [f32; 4], w: u32, h: u32, ctx: &str) {
    let [x, y, rw, rh] = rect;
    let wf = w as f32;
    let hf = h as f32;
    assert!(
        rw > 0.0 && rh > 0.0,
        "{ctx} ({w}x{h}): non-positive rect {rect:?}"
    );
    assert!(
        x >= -1.0 && y >= -1.0 && x + rw <= wf + 1.0 && y + rh <= hf + 1.0,
        "{ctx} ({w}x{h}): rect {rect:?} escapes viewport"
    );
}

fn assert_all_hits_in_viewport(ui: &SystemUi, w: u32, h: u32, ctx: &str) {
    if let Some(chrome) = ui.chrome_overlay() {
        for hit in &chrome.hits {
            assert_rect_in_viewport(hit.rect, w, h, &format!("{ctx} chrome {:?}", hit.widget));
        }
    }
    if let Some(page) = ui.page_overlay() {
        for hit in &page.hits {
            assert_rect_in_viewport(hit.rect, w, h, &format!("{ctx} page {:?}", hit.widget));
        }
    }
}

fn click_center(ui: &mut SystemUi, rect: Rect) -> UiAction {
    ui.on_click(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}

fn scroll_page_to_find(ui: &mut SystemUi, id: WidgetId) -> Option<Rect> {
    ui.state.reset_page_scroll();
    ui.rebuild();
    if let Some(r) = page_hit_rect(ui, id) {
        return Some(r);
    }
    let (vp, _) = ui.state.page_scroll_metrics()?;
    let cx = vp.x + vp.w * 0.5;
    let cy = vp.y + vp.h * 0.5;
    for _ in 0..40 {
        let before = ui.state.page_scroll;
        ui.on_scroll(cx, cy, 80.0);
        if let Some(r) = page_hit_rect(ui, id) {
            return Some(r);
        }
        if (ui.state.page_scroll - before).abs() < 0.01 {
            break;
        }
    }
    None
}

fn signed_in_room_ui(w: u32, h: u32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.room.home_room_id = "demo-room-01".into();
    ui.state.time_label = "19:45".into();
    ui.state.fps_label = "60 FPS".into();
    ui.set_canvas_size(w, h);
    ui
}

#[test]
fn settings_responsive_narrow_back_long_device_and_last_item_across_matrix() {
    for (w, h) in MATRIX {
        let mut ui = signed_in_room_ui(w, h);
        ui.state.tab = DashTab::Settings;
        ui.state.settings_category = SettingsCategory::Safety;
        ui.state.settings_narrow_detail = false;
        ui.state.report.entry.recents = 2;
        ui.state.voice = VoiceView {
            devices: DeviceSnapshot {
                inputs: vec![DeviceRow {
                    id: "mic-long-01".into(),
                    name: "USB-C Studio Condenser Microphone Pro Ultra Long Name (48kHz)".into(),
                    is_default: true,
                }],
                outputs: vec![DeviceRow {
                    id: "spk-long-01".into(),
                    name: "Studio Monitor Headphones Spatial Audio Output Device".into(),
                    is_default: true,
                }],
                ..DeviceSnapshot::default()
            },
            transmit_halt: TransmitHaltNotice::RelayLost,
            ..VoiceView::default()
        };
        ui.rebuild();

        assert_all_hits_in_viewport(&ui, w, h, "settings initial");

        if w < 640 {
            // Narrow: list pane first, enter Safety detail, scroll to final item, then Back.
            let safety_btn = page_hit_rect(&ui, WidgetId::SettingsCatSafety)
                .unwrap_or_else(|| panic!("narrow category list at {w}x{h}"));
            let _ = click_center(&mut ui, safety_btn);
            assert!(ui.state.settings_narrow_detail, "entered narrow detail");
            let back = page_hit_rect(&ui, WidgetId::SettingsBack)
                .unwrap_or_else(|| panic!("SettingsBack visible at {w}x{h}"));
            assert_rect_in_viewport([back.x, back.y, back.w, back.h], w, h, "SettingsBack");

            scroll_settings_until_hit(&mut ui, WidgetId::SettingsReportOpen);
            assert!(page_has_hit(&ui, WidgetId::SettingsReportOpen));

            // Back header stays fixed and clickable even after scrolling down.
            let back_after = page_hit_rect(&ui, WidgetId::SettingsBack)
                .unwrap_or_else(|| panic!("Back fixed at {w}x{h}"));
            let _ = click_center(&mut ui, back_after);
            assert!(!ui.state.settings_narrow_detail, "returned to list");

            // Enter Voice category and confirm long device controls stay in viewport.
            let voice_btn = page_hit_rect(&ui, WidgetId::SettingsCatVoice)
                .unwrap_or_else(|| panic!("narrow Voice category at {w}x{h}"));
            let _ = click_center(&mut ui, voice_btn);
            assert!(ui.state.settings_narrow_detail);
            assert_all_hits_in_viewport(&ui, w, h, "settings narrow voice");
        } else {
            // Wide: 2-pane, category rail + scrollable detail reach final controls.
            assert!(page_has_hit(&ui, WidgetId::SettingsCatSafety));
            assert!(page_has_hit(&ui, WidgetId::SettingsCatConnection));
            scroll_settings_until_hit(&mut ui, WidgetId::SettingsReportOpen);
            assert!(page_has_hit(&ui, WidgetId::SettingsReportOpen));
        }
        assert_all_hits_in_viewport(&ui, w, h, "settings scrolled");
    }
}

#[test]
fn room_voice_and_session_scroll_reach_all_peers_and_leave_across_matrix() {
    for (w, h) in MATRIX {
        let mut ui = signed_in_room_ui(w, h);
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Settings;
        ui.state.voice = VoiceView {
            peers: (0..8)
                .map(|i| VoicePeerRow {
                    sub: format!("participant-long-display-name-{i:02}"),
                    speaking: i % 2 == 0,
                    ..Default::default()
                })
                .collect(),
            ..VoiceView::default()
        };
        ui.rebuild();

        // Session sub-tab: Leave room is reachable.
        let leave = scroll_page_to_find(&mut ui, WidgetId::WorldsLeave)
            .unwrap_or_else(|| panic!("WorldsLeave reachable at {w}x{h}"));
        assert_rect_in_viewport([leave.x, leave.y, leave.w, leave.h], w, h, "WorldsLeave");

        // Switch to Voice sub-tab via click.
        let voice_tab = page_hit_rect(&ui, WidgetId::RoomSubVoice)
            .unwrap_or_else(|| panic!("RoomSubVoice at {w}x{h}"));
        let _ = click_center(&mut ui, voice_tab);
        assert_eq!(ui.state.room_sub_tab, RoomSubTab::Voice);

        // Last peer row (index 5) is reachable via scroll.
        let last_peer = scroll_page_to_find(&mut ui, WidgetId::VoicePeerRow5)
            .unwrap_or_else(|| panic!("VoicePeerRow5 reachable at {w}x{h}"));
        assert_rect_in_viewport(
            [last_peer.x, last_peer.y, last_peer.w, last_peer.h],
            w,
            h,
            "VoicePeerRow5",
        );
        assert_all_hits_in_viewport(&ui, w, h, "room voice");
    }
}

#[test]
fn inventory_actions_and_last_rows_reachable_across_matrix() {
    for (w, h) in MATRIX {
        let mut ui = signed_in_room_ui(w, h);
        ui.state.room.worlds_in_room = false;
        ui.state.tab = DashTab::Inventory;
        ui.state.inventory_nodes = (0..8)
            .map(|i| {
                (
                    format!("node-{i:02}"),
                    "blob".into(),
                    format!("VeryLongAssetNameModel_{i:02}.glb"),
                )
            })
            .collect();
        ui.state.scene_meshes = (0..4)
            .map(|i| (i as u32 + 100, format!("SceneMeshObject_{i:02}.glb")))
            .collect();
        ui.rebuild();

        for action in [
            WidgetId::InventoryRefresh,
            WidgetId::InventoryTakeOut,
            WidgetId::InventoryPutBack,
            WidgetId::InventoryDespawn,
        ] {
            let r = page_hit_rect(&ui, action)
                .unwrap_or_else(|| panic!("{action:?} reachable at {w}x{h}"));
            assert_rect_in_viewport([r.x, r.y, r.w, r.h], w, h, "inventory action");
        }

        let last_drive = scroll_page_to_find(&mut ui, WidgetId::InventoryRow7)
            .unwrap_or_else(|| panic!("InventoryRow7 reachable at {w}x{h}"));
        assert_rect_in_viewport(
            [last_drive.x, last_drive.y, last_drive.w, last_drive.h],
            w,
            h,
            "InventoryRow7",
        );
        let last_mesh = scroll_page_to_find(&mut ui, WidgetId::SceneMeshRow3)
            .unwrap_or_else(|| panic!("SceneMeshRow3 reachable at {w}x{h}"));
        assert_rect_in_viewport(
            [last_mesh.x, last_mesh.y, last_mesh.w, last_mesh.h],
            w,
            h,
            "SceneMeshRow3",
        );
        assert_all_hits_in_viewport(&ui, w, h, "inventory");
    }
}

#[test]
fn home_create_and_exit_reachable_and_ime_stays_in_viewport_across_matrix() {
    for (w, h) in MATRIX {
        let mut ui = signed_in_room_ui(w, h);
        ui.state.room.worlds_in_room = false;
        ui.state.tab = DashTab::Home;
        ui.state.room.home_create_open = true;
        ui.state.connection.home_focus = Some(HomeField::SessionName);
        ui.rebuild();

        assert!(page_has_hit(&ui, WidgetId::HomeCreateBack));
        assert!(page_has_hit(&ui, WidgetId::HomeLogout));
        let start = scroll_page_to_find(&mut ui, WidgetId::HomeStartSession)
            .unwrap_or_else(|| panic!("HomeStartSession reachable at {w}x{h}"));
        assert_rect_in_viewport(
            [start.x, start.y, start.w, start.h],
            w,
            h,
            "HomeStartSession",
        );

        // Scroll back so SessionName is visible and verify IME rect is in viewport.
        let name_rect = scroll_page_to_find(&mut ui, WidgetId::HomeCreateName)
            .unwrap_or_else(|| panic!("HomeCreateName reachable at {w}x{h}"));
        assert_rect_in_viewport(
            [name_rect.x, name_rect.y, name_rect.w, name_rect.h],
            w,
            h,
            "HomeCreateName",
        );
        let ime_rect = ui
            .focused_ime_rect()
            .unwrap_or_else(|| panic!("IME rect present at {w}x{h}"));
        assert_rect_in_viewport(ime_rect, w, h, "Create SessionName IME");

        // Exit tab reachable.
        ui.state.room.home_create_open = false;
        ui.state.tab = DashTab::Exit;
        ui.rebuild();
        let exit_btn = page_hit_rect(&ui, WidgetId::ExitClientAndHost)
            .unwrap_or_else(|| panic!("ExitClientAndHost at {w}x{h}"));
        assert_rect_in_viewport(
            [exit_btn.x, exit_btn.y, exit_btn.w, exit_btn.h],
            w,
            h,
            "ExitClientAndHost",
        );
    }
}

fn sample_report_view(step: StepView) -> ReportView {
    ReportView {
        step,
        rows: (0..6)
            .map(|i| RecentRow {
                sub: format!("user-sub-{i:02}-long-identifier"),
                room_id: "room-alpha".into(),
                present: i % 2 == 0,
            })
            .collect(),
        page: 0,
        pages: 2,
        target: Some(Target {
            sub: "user-sub-01-long-identifier".into(),
            room_id: "room-alpha".into(),
        }),
        target_present: true,
        reason: Some(Reason::Harassment),
        avail: Avail {
            source: ClipSource::Live,
            target_frames: 150,
            own_frames: 100,
        },
        attach_target: true,
        include_own: false,
        own_selectable: true,
        in_room: true,
        draft_secs: Some(90),
        notice: None,
        frozen: Some(FrozenView {
            source: ClipSource::Live,
            target_frames: 150,
            own_frames: 0,
            bytes: 4096,
        }),
        dest: "https://world.example.test/reports".into(),
    }
}

#[test]
fn modals_block_background_clicks_and_scroll_and_keep_close_reachable_across_matrix() {
    for (w, h) in MATRIX {
        // 1) Voice Report modal across Pick / Details / Confirm / Failed.
        for step in [
            StepView::Pick,
            StepView::Details,
            StepView::Confirm,
            StepView::Failed {
                retryable: true,
                summary: "temporary network timeout".into(),
            },
        ] {
            let mut ui = signed_in_room_ui(w, h);
            ui.state.tab = DashTab::Settings;
            ui.state.report.modal = Some(sample_report_view(step));
            ui.rebuild();

            let close = scroll_page_to_find(&mut ui, WidgetId::ReportClose)
                .unwrap_or_else(|| panic!("ReportClose reachable at {w}x{h}"));
            assert_rect_in_viewport([close.x, close.y, close.w, close.h], w, h, "ReportClose");

            // Background chrome controls (MicModeOpen, Volume, Hearing) must be blocked.
            for bg_id in [WidgetId::MicModeOpen, WidgetId::Volume, WidgetId::Hearing] {
                if let Some(r) = chrome_hit_rect(&ui, bg_id) {
                    let act = click_center(&mut ui, r);
                    assert!(
                        matches!(act, UiAction::None),
                        "Report modal must block {bg_id:?} at {w}x{h}, got {act:?}"
                    );
                    assert!(!ui.state.mic_mode_menu_open);
                }
            }
            // Background Settings scroll must not move while Report modal is open.
            let settings_scroll_before = ui.state.settings_scroll;
            ui.on_scroll(w as f32 * 0.5, h as f32 * 0.5, 120.0);
            assert!(
                (ui.state.settings_scroll - settings_scroll_before).abs() < 1e-4,
                "Report modal leaked scroll to Settings at {w}x{h}"
            );
        }

        // 2) SessionEnter modal blocks every background element and exposes Cancel,
        // even if mic_mode_menu_open was true when entering (no popup deadlock).
        let mut ui = signed_in_room_ui(w, h);
        ui.state.tab = DashTab::Room;
        ui.state.mic_mode_menu_open = true;
        ui.state.room.session_enter_active = true;
        ui.state.room.session_enter_title = "Connecting to room...".into();
        ui.state.room.session_enter_progress = 0.45;
        ui.state.room.session_enter_logs = vec!["Dialing relay...".into(), "Syncing state".into()];
        ui.rebuild();
        assert!(
            !ui.state.mic_mode_menu_open,
            "SessionEnter must close mic mode popup at {w}x{h}"
        );

        let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel)
            .unwrap_or_else(|| panic!("SessionEnterCancel at {w}x{h}"));
        assert_rect_in_viewport(
            [cancel.x, cancel.y, cancel.w, cancel.h],
            w,
            h,
            "SessionEnterCancel",
        );
        let cancel_act = click_center(&mut ui, cancel);
        assert!(
            matches!(cancel_act, UiAction::WorldsLeave),
            "SessionEnterCancel must remain clickable at {w}x{h}, got {cancel_act:?}"
        );
        // Clicking where TabHome sits behind the blocker must NOT navigate.
        if let Some(tab_home) = chrome_hit_rect(&ui, WidgetId::TabHome) {
            let act = click_center(&mut ui, tab_home);
            assert!(matches!(act, UiAction::None));
            assert_eq!(ui.state.tab, DashTab::Room);
        }

        // 3) ToS re-consent modal blocks non-escape chrome controls and keeps Close reachable.
        let mut ui = signed_in_room_ui(w, h);
        ui.state.tab = DashTab::Home;
        let mut prompt = crate::api::tos_gate::TosPrompt::pending();
        prompt.show_info(
            crate::api::tos_gate::TosInfo {
                tos_version: "2026-12".into(),
                tos_url: "https://example.test/terms/2026-12".into(),
            },
            "Please review the updated terms.",
        );
        ui.state.room.tos_reconsent = Some(prompt);
        ui.rebuild();

        let close = scroll_page_to_find(&mut ui, WidgetId::TosReconsentClose)
            .unwrap_or_else(|| panic!("TosReconsentClose at {w}x{h}"));
        assert_rect_in_viewport(
            [close.x, close.y, close.w, close.h],
            w,
            h,
            "TosReconsentClose",
        );
        if let Some(mic) = chrome_hit_rect(&ui, WidgetId::MicModeOpen) {
            let act = click_center(&mut ui, mic);
            assert!(matches!(act, UiAction::None));
            assert!(!ui.state.mic_mode_menu_open);
        }
    }
}

#[test]
fn hud_and_viewport_bounds_hold_before_and_after_entering_room_across_matrix() {
    for (w, h) in MATRIX {
        let mut ui = signed_in_room_ui(w, h);
        ui.state.room.worlds_in_room = false;
        ui.rebuild();

        let before_size = (ui.state.canvas_w, ui.state.canvas_h);
        if let Some(hud) = ui.dash_hud_ref() {
            for prim in &hud.paint.prims {
                assert_rect_in_viewport(prim.rect, w, h, "HUD pre-room prim");
            }
        }

        // Transition into room: logical viewport dimensions stay unchanged and HUD stays in bounds.
        ui.state.room.worlds_in_room = true;
        ui.rebuild();
        assert_eq!((ui.state.canvas_w, ui.state.canvas_h), before_size);
        if let Some(hud) = ui.dash_hud_ref() {
            for prim in &hud.paint.prims {
                assert_rect_in_viewport(prim.rect, w, h, "HUD in-room prim");
            }
        }
    }
}
