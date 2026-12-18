//! Official default Facet set layout (x000f + x0018 Home + x0037 create panel).
//!
//! Facets: Chrome (top, Settings gear far-right) - Home - Inventory - Room - Exit (Pinned).
//! Home holds account / create-world form strings only - no auth/world HTTP here.
//! Create panel visuals are placeholders (swap later).
//! Onboarding shell: Step1 operator -> Step2 auth -> MainHub (Participation | Organizing).
//!
//! x0053: logical fields live in [`SharedDashLogic`] (SharedState); hover / canvas /
//! `hotswitch_available` / derived `hotswitch_label` stay per-surface. Chrome / enter /
//! page paint+hit are [`AdaptedLayout`] (x00ff); Context radial is also Adapted (x0100).
//!
//! **x010c / x011a split:** tab views → [`worlds`] / [`room`] / [`inventory`] / [`settings`],
//! layout pure fns → [`metrics`], state → [`state`], chrome → [`chrome`], Home/Exit → [`home`].
//! This `mod.rs` keeps glass constants, page-overlay dispatch, field paint helper, tests.

mod chrome;
mod home;
mod inventory;
mod metrics;
mod report;
mod room;
mod settings;
mod state;
mod tos;
mod worlds;

pub(crate) use self::chrome::{build_chrome_hud_view, build_chrome_view};
#[cfg(test)]
pub(crate) use self::chrome::{METER_H, METER_W};
#[cfg(test)]
pub(crate) use self::home::HOME_PANE_PAD;
pub(crate) use self::home::{build_exit_view, build_home_view};
pub(crate) use self::inventory::build_inventory_view;
#[cfg(test)]
pub(crate) use self::state::fold_chrome_ascii_punct;
#[cfg(test)]
pub use self::state::interact_color;
pub use self::state::{
    access_level_from_widget, access_widget, fresh_create_room_id, laser_float_nudge,
    rating_from_widget, rating_widget, ConnectionEdit, CustomEndpointField, DashState, DashTab,
    HomeField, HomeMode, MainHubTab, OnboardingShell, RoomSession, RoomSubTab, SettingsCategory,
    SharedDashLogic, SharedDashStore, DEFAULT_SESSION_NAME, SESSION_NAME_MAX,
};
// Child views (`use super::*`) resolve these through the dash namespace.
// Keep as private `use` (not `pub use`): metrics items are `pub(super)` and cannot
// be re-exported further; `allow` documents the intentional parent-namespace bridge.
#[allow(unused_imports)]
use self::metrics::{
    organizing_content_height, page_body_rect, settings_content_height, step1_content_rect,
    step1_float_shell_rect,
};
pub(crate) use self::report::{build_report_view, report_pick_index, report_reason_index};
#[cfg(test)]
use self::room::room_save_status_is_progress;
pub(crate) use self::room::{build_room_view, voice_peer_row_index};
pub use self::room::{HOST_CONNECTION_LOST_MSG, INTENT_BIND_PENDING_STATUS};
pub(crate) use self::settings::{
    build_settings_view, settings_input_device_index, settings_output_device_index,
};
pub(crate) use self::tos::build_tos_reconsent_view;
pub(crate) use self::worlds::{
    build_federation_stub_view, build_main_hub_view, build_step1_operator_view,
};
use super::facet::{facet_of, DashRoot, FacetId};
use super::layout::{Color, Rect, WidgetId};
use super::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::prefs::access_level::AccessLevel;
use crate::prefs::content_rating::ContentRating;
#[allow(unused_imports)]
use crate::prefs::operator::{
    expand_custom, OperatorKind, CUSTOM_DEFAULT_HOST, FRICK_PUBLIC_DISPLAY_HOST,
    FRICK_PUBLIC_DISPLAY_NAME,
};
#[allow(unused_imports)]
use crate::spatial_lens::LaserFloatParam;
pub(crate) const TOP_H: f32 = 44.0;
/// Bottom tab strip height — match top chrome bar (x0141; was 72).
pub(crate) const BOTTOM_H: f32 = TOP_H;
/// Screen-edge inset for floating chrome bars (Step1 / Sign in · x0142).
pub(crate) const CHROME_EDGE: f32 = 12.0;
/// Vertical air between floating chrome bars and center shell (x0142).
pub(crate) const CHROME_STACK_GAP: f32 = 12.0;

/// G0 glass tokens → Dash `Color` (RoundedBox corner/border via `push_card` / `push_control` · x0130).
const fn glass_color(c: crate::spatial_lens::GlassColor) -> Color {
    Color::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

const BG: Color = glass_color(crate::spatial_lens::glass::SHELL_FILL);
/// Translucent wash behind Step1 floating shell (not opaque SHELL_FILL · x0135).
const STEP1_SCENE_DIM: Color = Color::rgba(0.03, 0.04, 0.06, 0.42);
const ACCENT: Color = glass_color(crate::spatial_lens::glass::ACCENT);
const DANGER: Color = glass_color(crate::spatial_lens::glass::DANGER);
const TEXT: Color = glass_color(crate::spatial_lens::glass::TEXT);
const MUTED: Color = glass_color(crate::spatial_lens::glass::MUTED);
const BTN: Color = glass_color(crate::spatial_lens::glass::CONTROL_IDLE);
const BTN_DANGER: Color = glass_color(crate::spatial_lens::glass::CONTROL_DANGER);
const FIELD: Color = glass_color(crate::spatial_lens::glass::FIELD_IDLE);
const FIELD_FOCUS: Color = glass_color(crate::spatial_lens::glass::FIELD_FOCUS);
/// Soft accent wash for select-all (not CTA · x0134).
const FIELD_SELECT: Color = glass_color(crate::spatial_lens::glass::FIELD_SELECT);
const CARD: Color = glass_color(crate::spatial_lens::glass::CARD_FILL);

#[inline]
fn shell_border_packed() -> u32 {
    crate::spatial_lens::glass::SHELL_BORDER.packed()
}

fn field_value(state: &DashState, field: HomeField) -> String {
    match field {
        HomeField::Identifier => state.connection.home_identifier.clone(),
        HomeField::Password => "*".repeat(state.connection.home_password.chars().count()),
        HomeField::PasswordConfirm => {
            "*".repeat(state.connection.home_password_confirm.chars().count())
        }
        HomeField::Username => state.connection.home_username.clone(),
        HomeField::Email => state.connection.home_email.clone(),
        HomeField::Birthday => state.connection.home_birthday.clone(),
        HomeField::SessionName => state.room.home_session_name.clone(),
        HomeField::RoomId => state.room.home_room_id.clone(),
        HomeField::KickSub => state.room_kick_sub.clone(),
    }
}

// Chrome / enter live in build_chrome_view (x00ff) via AdaptedViewBuilder (paint · x0100).
type PageViewBuilder<'a> = AdaptedViewBuilder<'a>;

trait PageViewDashExt {
    /// G0 outer shell board (radius xl / soft glow · x0135).
    fn push_shell(&mut self, rect: Rect, color: Color);

    /// Center content board: shell when floating chrome, else flat fill (x0142).
    fn push_center_board(&mut self, state: &DashState, rect: Rect);

    /// G0 card panel (radius 8 / border 1 · x0130).
    fn push_card(&mut self, rect: Rect, color: Color);

    /// G0 card with selection edge (cyan border · x0130).
    #[allow(dead_code)] // Settings/Home still; Step1 uses UiBuilder list_row/card_ex.
    fn push_card_selected(&mut self, rect: Rect, color: Color);

    /// G0 control / field / button (radius 6 / border 1 · x0130).
    fn push_control(&mut self, rect: Rect, color: Color);

    /// Home text fields (G0 control · x0131).
    #[allow(clippy::too_many_arguments)]
    fn push_field(
        &mut self,
        state: &DashState,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        field: HomeField,
        id: WidgetId,
    ) -> f32;
}

impl PageViewDashExt for AdaptedViewBuilder<'_> {
    fn push_shell(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::shell_payload(false)),
            Some(shell_border_packed()),
        );
    }

    fn push_center_board(&mut self, state: &DashState, rect: Rect) {
        if state.connection.shell.float_chrome_bars() {
            self.push_shell(rect, BG);
        } else {
            self.push_rect(rect, Color::rgba(0.12, 0.13, 0.16, 1.0));
        }
    }

    fn push_card(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::card_payload()),
            Some(shell_border_packed()),
        );
    }

    #[allow(dead_code)]
    fn push_card_selected(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::card_selected_payload()),
            Some(crate::spatial_lens::glass::select_ring_border_packed()),
        );
    }

    fn push_control(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::control_payload()),
            Some(shell_border_packed()),
        );
    }

    fn push_field(
        &mut self,
        state: &DashState,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        field: HomeField,
        id: WidgetId,
    ) -> f32 {
        let h = 40.0;
        let field_err = state.home_field_error_for(field);
        self.push_label(Rect::new(x, y, w, 16.0), label, MUTED, 1.0);
        let r = Rect::new(x, y + 16.0, w, h);
        let focused = state.connection.home_focus == Some(field);
        let selected = focused && state.connection.field_select_all;
        let base = if selected {
            FIELD_SELECT
        } else if focused {
            FIELD_FOCUS
        } else if field_err.is_some() {
            // Soft highlight so the failing control is findable without shouting (#527).
            Color::rgba(0.42, 0.22, 0.22, 1.0)
        } else {
            FIELD
        };
        self.push_control(r, state.interact(id, base));
        let mut shown = field_value(state, field);
        if focused && !state.connection.ime_preedit_paint.is_empty() {
            shown.push_str(&state.connection.ime_preedit_paint);
        }
        let placeholder_text = match field {
            HomeField::Birthday => Some("YYYY-MM-DD"),
            HomeField::SessionName => Some(DEFAULT_SESSION_NAME),
            _ => None,
        };
        let placeholder = placeholder_text.is_some() && shown.is_empty() && !focused;
        if shown.is_empty() {
            shown = if focused {
                "_".into()
            } else {
                placeholder_text.unwrap_or("").into()
            };
        } else if focused && !selected {
            shown.push('_');
        }
        let color = if placeholder { MUTED } else { TEXT };
        self.push_label(
            Rect::new(x + 10.0, y + 26.0, w - 20.0, 20.0),
            &shown,
            color,
            1.5,
        );
        self.register_hit(id, r);
        let mut next_y = y + 16.0 + h + 10.0;
        if let Some(err) = field_err {
            // Keep the hint inside the column width; do not overlap the next label.
            self.push_label(Rect::new(x, next_y - 2.0, w, 12.0), err, DANGER, 0.85);
            next_y += 14.0;
        }
        next_y
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageOverlayKind {
    Settings,
    Home {
        step2: bool,
    },
    Exit,
    MainHub,
    Room,
    Inventory,
    Step1Operator,
    Step1FederationStub,
    /// Terms re-consent after world `tos_reconsent_required` (x014a).
    TosReconsent,
    /// Party-initiated voice report dialog (x0154).
    VoiceReport,
}

/// Which page body (if any) should occupy the single page overlay slot.
pub(crate) fn page_overlay_kind(state: &DashState) -> Option<PageOverlayKind> {
    if !state.open || state.room.session_enter_active {
        return None;
    }
    // x0154: an open report dialog owns the page slot (its own Cancel is always reachable).
    if state.report.modal.is_some() {
        return Some(PageOverlayKind::VoiceReport);
    }
    // x014a: the prompt only makes sense for a signed-in user (consent needs their access JWT).
    // Settings (endpoint / sign-out) and Exit stay reachable while the prompt is open.
    if state.room.tos_reconsent.is_some()
        && state.connection.home_logged_in_as.is_some()
        && !matches!(state.tab, DashTab::Settings | DashTab::Exit)
    {
        return Some(PageOverlayKind::TosReconsent);
    }
    let onboarding = !state.session_shell_active()
        && matches!(
            state.connection.shell,
            OnboardingShell::Step1Operator
                | OnboardingShell::Step1FederationStub
                | OnboardingShell::Step2Auth
                | OnboardingShell::MainHub
        );
    if onboarding {
        return match state.connection.shell {
            OnboardingShell::Step1Operator => Some(PageOverlayKind::Step1Operator),
            OnboardingShell::Step1FederationStub => Some(PageOverlayKind::Step1FederationStub),
            OnboardingShell::Step2Auth => Some(PageOverlayKind::Home { step2: true }),
            OnboardingShell::MainHub => Some(PageOverlayKind::MainHub),
            OnboardingShell::Dash => None,
        };
    }
    match state.tab {
        DashTab::Settings => Some(PageOverlayKind::Settings),
        DashTab::Exit => Some(PageOverlayKind::Exit),
        DashTab::Home | DashTab::Worlds => Some(PageOverlayKind::Home { step2: false }),
        DashTab::Inventory => Some(PageOverlayKind::Inventory),
        DashTab::Room => Some(PageOverlayKind::Room),
    }
}

pub(crate) fn build_page_view(out: &mut AdaptedLayout, state: &DashState, kind: PageOverlayKind) {
    match kind {
        PageOverlayKind::Settings => build_settings_view(out, state),
        PageOverlayKind::Exit => build_exit_view(out, state),
        PageOverlayKind::Home { step2 } => build_home_view(out, state, step2),
        PageOverlayKind::MainHub => build_main_hub_view(out, state),
        PageOverlayKind::Room => build_room_view(out, state),
        PageOverlayKind::Inventory => build_inventory_view(out, state),
        PageOverlayKind::Step1Operator => build_step1_operator_view(out, state),
        PageOverlayKind::Step1FederationStub => build_federation_stub_view(out, state),
        PageOverlayKind::TosReconsent => build_tos_reconsent_view(out, state),
        PageOverlayKind::VoiceReport => build_report_view(out, state),
    }
}

#[cfg(test)]
mod tests {
    use super::metrics::laser_show_reset_widths;
    use super::*;
    use alchemy_ui_core::PaintKind;

    fn settings_view(state: &DashState) -> AdaptedLayout {
        let mut view = AdaptedLayout::default();
        build_settings_view(&mut view, state);
        view
    }

    fn home_view(state: &DashState, step2: bool) -> AdaptedLayout {
        let mut view = AdaptedLayout::default();
        build_home_view(&mut view, state, step2);
        view
    }

    fn exit_view(state: &DashState) -> AdaptedLayout {
        let mut view = AdaptedLayout::default();
        build_exit_view(&mut view, state);
        view
    }

    #[test]
    fn laser_show_reset_widths_never_overflow_or_panic() {
        for row_w in [0.0_f32, 50.0, 100.0, 150.0, 199.0, 200.0, 400.0, 800.0] {
            let (show_w, gap, reset_w) = laser_show_reset_widths(row_w);
            assert!(show_w >= 0.0 && reset_w >= 0.0 && gap >= 0.0);
            if reset_w == 0.0 {
                assert!(
                    (show_w - row_w.max(0.0)).abs() < 1e-3,
                    "show-only row_w={row_w} show={show_w}"
                );
            } else {
                assert!(
                    show_w + gap + reset_w <= row_w + 1e-3,
                    "overflow row_w={row_w} show={show_w} gap={gap} reset={reset_w}"
                );
            }
        }
    }

    #[test]
    fn open_exit_tab_has_exit_hits() {
        let mut state = DashState {
            open: true,
            tab: DashTab::Exit,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut chrome = AdaptedLayout::default();
        let mut popup = AdaptedLayout::default();
        build_chrome_view(&mut chrome, &mut popup, &mut state);
        let view = exit_view(&state);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::ExitClientAndHost));
        assert!(chrome
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::TabHome));
        assert!(!chrome.paint.prims.is_empty());
    }

    #[test]
    fn open_home_tab_has_submit() {
        let mut state = DashState {
            open: true,
            tab: DashTab::Home,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut chrome = AdaptedLayout::default();
        let mut popup = AdaptedLayout::default();
        build_chrome_view(&mut chrome, &mut popup, &mut state);
        let view = home_view(&state, false);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeSubmit));
        assert!(chrome
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::TabHome));
    }

    #[test]
    fn logged_in_hub_points_to_worlds_not_join() {
        let state = DashState {
            open: true,
            tab: DashTab::Home,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_logged_in_as: Some("alice".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let view = home_view(&state, false);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeOpenWorlds));
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeNewWorld));
        assert!(!view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeJoinRoom));
    }

    #[test]
    fn settings_advanced_has_join_start_when_signed_in() {
        let mut state = DashState {
            open: true,
            tab: DashTab::Settings,
            settings_category: SettingsCategory::Debug,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_logged_in_as: Some("alice".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let view = settings_view(&state);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsRoomId));
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsJoinRoom));
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsStartSession));
        // Laser category overflows 540p and shows the scrollbar.
        state.settings_category = SettingsCategory::Laser;
        let laser_view = settings_view(&state);
        assert!(laser_view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsScrollTrack));
        assert!(laser_view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsScrollThumb));
    }

    #[test]
    fn settings_advanced_keeps_join_and_start_when_desktop_actions_disabled() {
        // x0123 Start + x0124 Join: both PCVR-delegable (HTTP stays on Desktop).
        let state = DashState {
            open: true,
            tab: DashTab::Settings,
            settings_category: SettingsCategory::Debug,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_logged_in_as: Some("alice".into()),
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let view = settings_view(&state);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsRoomId));
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsJoinRoom));
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsStartSession));
    }

    #[test]
    fn settings_advanced_room_id_not_editable_when_signed_out() {
        let state = DashState {
            open: true,
            tab: DashTab::Settings,
            settings_category: SettingsCategory::Debug,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_logged_in_as: None,
                ..Default::default()
            },
            ..Default::default()
        };
        let view = settings_view(&state);
        assert!(!view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsRoomId));
    }

    #[test]
    fn create_panel_has_all_access_levels_and_start_at_default_canvas() {
        let state = DashState {
            open: true,
            tab: DashTab::Home,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_logged_in_as: Some("alice".into()),
                ..Default::default()
            },
            room: RoomSession {
                home_create_open: true,
                home_access_level: AccessLevel::Friends,
                ..Default::default()
            },
            ..Default::default()
        };
        let view = home_view(&state, false);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeStartSession));
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeCreateBack));
        for level in AccessLevel::ALL {
            let id = access_widget(level);
            assert!(
                view.hits.iter().any(|hit| hit.widget == id),
                "missing hit for {level:?} ({})",
                level.as_str()
            );
        }
    }

    #[test]
    fn create_panel_xr_keeps_start_hit() {
        // x0123: XR still registers Start; surface delegates HTTP to Desktop.
        let state = DashState {
            open: true,
            tab: DashTab::Home,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_logged_in_as: Some("alice".into()),
                ..Default::default()
            },
            room: RoomSession {
                home_create_open: true,
                home_session_actions_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let view = home_view(&state, false);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeStartSession));
    }

    #[test]
    fn logged_in_hub_focus_cycle_does_not_touch_login_fields() {
        let mut state = DashState {
            connection: ConnectionEdit {
                home_logged_in_as: Some("alice".into()),
                home_focus: Some(HomeField::Identifier),
                home_identifier: "keep".into(),
                ..Default::default()
            },
            room: RoomSession {
                home_create_open: false,
                ..Default::default()
            },
            ..Default::default()
        };
        state.cycle_home_focus();
        assert_eq!(state.connection.home_focus, Some(HomeField::Identifier));
        state.home_backspace();
        assert_eq!(state.connection.home_identifier, "keep");
    }

    #[test]
    fn closed_has_no_hits() {
        let mut closed = DashState::default();
        let mut chrome = AdaptedLayout::default();
        let mut popup = AdaptedLayout::default();
        build_chrome_view(&mut chrome, &mut popup, &mut closed);
        assert!(chrome.hits.is_empty());
        assert!(chrome.paint.prims.is_empty());
        assert!(popup.hits.is_empty());
        assert!(popup.paint.prims.is_empty());
    }

    #[test]
    fn rebuild_heals_stale_room_tab_highlight() {
        let mut state = DashState {
            open: true,
            tab: DashTab::Room,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut chrome = AdaptedLayout::default();
        let mut popup = AdaptedLayout::default();
        build_chrome_view(&mut chrome, &mut popup, &mut state);
        assert_eq!(state.tab, DashTab::Home);
        assert_eq!(state.room_sub_tab, RoomSubTab::Settings);
        let home_hit = chrome
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::TabHome)
            .map(|hit| hit.rect)
            .expect("TabHome");
        let room_hit = chrome
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::TabRoom)
            .map(|hit| hit.rect)
            .expect("TabRoom");
        let home_active = alchemy_ui_core::Theme::DEFAULT.colors.tab_on;
        // Idle tabs get a transparent hit-sized rect (hit=paint); active uses Theme tab_on.
        assert!(
            chrome.paint.prims.iter().any(|p| {
                p.kind == PaintKind::Rect && p.rect == home_hit && p.color == home_active
            }),
            "Home tab should show active highlight after heal"
        );
        assert!(
            !chrome.paint.prims.iter().any(|p| {
                p.kind == PaintKind::Rect && p.rect == room_hit && p.color == home_active
            }),
            "Room tab must not keep active highlight after heal"
        );
    }

    #[test]
    fn settings_tab_shows_hotswitch_when_available() {
        let mut state = DashState {
            open: true,
            tab: DashTab::Settings,
            canvas_w: 960.0,
            canvas_h: 540.0,
            hotswitch_available: true,
            hotswitch_auto: true,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        state.refresh_hotswitch_label();
        let view = settings_view(&state);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HotswitchAutoToggle));
        state.toggle_hotswitch_auto();
        assert!(!state.hotswitch_auto);
        assert!(state.hotswitch_label.contains("OFF"));
    }

    #[test]
    fn settings_tab_shows_max_speed() {
        let state = DashState {
            open: true,
            tab: DashTab::Settings,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(
            state.max_speed_label.contains("Max speed"),
            "label={}",
            state.max_speed_label
        );
        assert!((state.max_speed - alchemy_protocol::DEFAULT_MOVE_SPEED).abs() < f32::EPSILON);
        assert!(state.turn_mode_label.contains("Snap"));
        assert!(state.snap_degrees_label.contains("30"));
        let view = settings_view(&state);
        assert!(view.paint.prims.len() > 5);
        assert!(view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::TurnModeToggle));
    }

    #[test]
    fn toggle_turn_mode_snap_to_smooth() {
        let mut state = DashState::default();
        assert_eq!(state.turn.mode, crate::turn::TurnMode::Snap);
        state.toggle_turn_mode();
        assert_eq!(state.turn.mode, crate::turn::TurnMode::Smooth);
        assert!(state.turn_mode_label.contains("Smooth"));
    }

    #[test]
    fn interact_color_hover_lightens_press_darkens() {
        let base = Color::rgba(0.40, 0.40, 0.40, 1.0);
        let h = interact_color(base, true, false);
        assert!(h.r > base.r && h.g > base.g);
        let p = interact_color(base, true, true);
        assert!(p.r < base.r);
    }

    #[test]
    fn hover_exit_button_changes_draw_color() {
        let mut state = DashState {
            open: true,
            tab: DashTab::Exit,
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        let id = WidgetId::ExitClientAndHost;
        let before = exit_view(&state);
        let hit_r = before
            .hits
            .iter()
            .find(|hit| hit.widget == id)
            .map(|hit| hit.rect)
            .expect("exit button hit");
        let color_at = |view: &AdaptedLayout| {
            view.paint
                .prims
                .iter()
                .rev()
                .find(|prim| prim.kind == PaintKind::Rect && prim.rect == hit_r)
                .map(|prim| prim.color)
        };
        let color_before = color_at(&before).expect("button rect");
        state.hover = Some(id);
        let after = exit_view(&state);
        let color_after = color_at(&after).expect("hovered button rect");
        assert!(
            color_after.rgba[0] > color_before.rgba[0]
                || color_after.rgba[1] > color_before.rgba[1],
            "hover should lighten button before={color_before:?} after={color_after:?}"
        );
    }

    #[test]
    fn shared_dash_logic_roundtrip_leaves_surface_locals() {
        let src = DashState {
            open: true,
            tab: DashTab::Settings,
            max_speed: 2.5,
            hotswitch_auto: true,
            hotswitch_available: true,
            hover: Some(WidgetId::CloseSession),
            pressed: Some(WidgetId::TabHome),
            time_label: "12:00".into(),
            fps_label: "60 FPS".into(),
            canvas_w: 1280.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                home_status: "from desktop".into(),
                home_logged_in_as: Some("alice".into()),
                home_password: "secret".into(),
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let logic = SharedDashLogic::from_state(&src);

        let mut dst = DashState {
            open: false,
            tab: DashTab::Home,
            hotswitch_auto: false,
            hotswitch_available: false,
            hover: Some(WidgetId::TabExit),
            pressed: Some(WidgetId::ExitClientAndHost),
            time_label: "xr-clock".into(),
            fps_label: "90 FPS".into(),
            canvas_w: 960.0,
            canvas_h: 540.0,
            connection: ConnectionEdit {
                shell: OnboardingShell::Step2Auth,
                home_password: "xr-local".into(),
                home_password_confirm: "xr-confirm".into(),
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_to(&mut dst);

        assert!(dst.open);
        assert_eq!(dst.tab, DashTab::Settings);
        assert_eq!(dst.connection.shell, OnboardingShell::Dash);
        assert!((dst.max_speed - 2.5).abs() < f32::EPSILON);
        assert_eq!(dst.connection.home_status, "from desktop");
        assert_eq!(dst.connection.home_logged_in_as.as_deref(), Some("alice"));
        // Password + hotswitch stay per-surface / Gate - not in SharedDashLogic.
        assert_eq!(dst.connection.home_password, "xr-local");
        assert_eq!(dst.connection.home_password_confirm, "xr-confirm");
        assert!(!dst.hotswitch_auto);
        assert!(!dst.hotswitch_available);
        assert!(!dst.room.home_session_actions_enabled);
        assert_eq!(dst.time_label, "xr-clock");
        assert_eq!(dst.fps_label, "90 FPS");
        assert!((dst.canvas_w - 960.0).abs() < f32::EPSILON);
        // Layout identity changed -> hover/pressed cleared.
        assert!(dst.hover.is_none());
        assert!(dst.pressed.is_none());
    }

    #[test]
    fn peer_home_mode_switch_clears_local_confirm_password() {
        let logic = SharedDashLogic {
            home_mode: HomeMode::Login,
            ..SharedDashLogic::default()
        };
        let mut dst = DashState {
            connection: ConnectionEdit {
                home_mode: HomeMode::Register,
                home_password_confirm: "stale".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_form_to(&mut dst);
        assert_eq!(dst.connection.home_mode, HomeMode::Login);
        assert!(dst.connection.home_password_confirm.is_empty());
    }

    #[test]
    fn apply_chrome_clears_hover_on_tab_change_while_open() {
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Settings,
            shell: OnboardingShell::Dash,
            ..Default::default()
        };
        let mut s = DashState {
            open: true,
            tab: DashTab::Home,
            hover: Some(WidgetId::HomeSubmit),
            pressed: Some(WidgetId::TabHome),
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(logic.apply_chrome_to(&mut s));
        assert_eq!(s.tab, DashTab::Settings);
        assert!(s.hover.is_none());
        assert!(s.pressed.is_none());
    }

    #[test]
    fn xr_apply_chrome_accepts_room_with_in_session_same_update() {
        // Regression (x00b6): tab=Room + in_session=true in one chrome update must
        // not reject Room because local in_session_peer was still false.
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Room,
            shell: OnboardingShell::Dash,
            in_session: true,
            inventory_live: false,
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                in_session_peer: false,
                inventory_live_peer: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut xr);
        assert!(xr.room.in_session_peer);
        assert_eq!(xr.tab, DashTab::Room);
    }

    #[test]
    fn xr_apply_chrome_latches_session_shell_worlds_flags() {
        // x0123: Desktop authors Waiting / Host Rescue eligibility; XR Room CTA reads local worlds_*.
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Room,
            shell: OnboardingShell::Dash,
            in_session: true,
            inventory_live: false,
            worlds_waiting_host: true,
            worlds_can_host_rescue: true,
            worlds_can_takeover: false,
            worlds_nominated_host: false,
            worlds_key_stale: false,
            worlds_host_disconnect: true,
            worlds_in_room: true,
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                worlds_waiting_host: false,
                worlds_can_host_rescue: false,
                worlds_in_room: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut xr);
        assert!(xr.room.worlds_waiting_host);
        assert!(xr.room.worlds_can_host_rescue);
        assert!(xr.room.worlds_host_disconnect);
        assert!(xr.room.worlds_in_room);
        assert!(!xr.room.worlds_can_takeover);
        assert!(!xr.room.worlds_key_stale);
    }

    #[test]
    fn room_kick_ui_enabled_on_xr_when_in_room_owner() {
        // x0124: Kick CTA is not gated on home_session_actions_enabled (Desktop owns HTTP).
        let xr = DashState {
            connection: ConnectionEdit {
                home_logged_in_as: Some("alice".into()),
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                worlds_in_room: true,
                home_room_id: "room-a".into(),
                worlds_rooms: vec![(
                    "room-a".into(),
                    "public".into(),
                    "owner".into(),
                    "alice".into(),
                )],
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(xr.room_kick_ui_enabled());
        let guest = DashState {
            connection: ConnectionEdit {
                home_logged_in_as: Some("bob".into()),
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                worlds_in_room: true,
                home_room_id: "room-a".into(),
                worlds_rooms: vec![(
                    "room-a".into(),
                    "public".into(),
                    "joinable".into(),
                    "alice".into(),
                )],
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!guest.room_kick_ui_enabled());
    }

    #[test]
    fn desktop_apply_chrome_does_not_latch_session_shell_worlds_flags() {
        let logic = SharedDashLogic {
            worlds_waiting_host: true,
            worlds_can_host_rescue: true,
            worlds_in_room: true,
            ..Default::default()
        };
        let mut desktop = DashState {
            room: RoomSession {
                home_session_actions_enabled: true,
                worlds_waiting_host: false,
                worlds_can_host_rescue: false,
                worlds_in_room: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut desktop);
        assert!(!desktop.room.worlds_waiting_host);
        assert!(!desktop.room.worlds_can_host_rescue);
        assert!(!desktop.room.worlds_in_room);
    }

    #[test]
    fn xr_chrome_push_does_not_clobber_desktop_session_shell_worlds() {
        // Production XR uses home_session_actions_enabled=false (peer latch path).
        let mut store = SharedDashLogic {
            worlds_waiting_host: true,
            worlds_can_host_rescue: true,
            worlds_in_room: true,
            worlds_nominated_host: true,
            ..Default::default()
        };
        let xr = DashState {
            open: true,
            room: RoomSession {
                home_session_actions_enabled: false,
                worlds_waiting_host: false,
                worlds_can_host_rescue: false,
                worlds_in_room: false,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(session_shell_unchanged_on_xr_write(
            &mut store, &xr, true, true, true, true
        ));
    }

    fn session_shell_unchanged_on_xr_write(
        store: &mut SharedDashLogic,
        xr: &DashState,
        waiting: bool,
        rescue: bool,
        in_room: bool,
        nominated: bool,
    ) -> bool {
        store.write_chrome_from(xr);
        store.worlds_waiting_host == waiting
            && store.worlds_can_host_rescue == rescue
            && store.worlds_in_room == in_room
            && store.worlds_nominated_host == nominated
            && store.chrome_eq(xr)
    }

    #[test]
    fn xr_apply_chrome_latches_session_enter_overlay() {
        // x0125: Desktop Start/Join enter modal reaches XR chrome for progress paint.
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Home,
            shell: OnboardingShell::Dash,
            session_enter_active: true,
            session_enter_progress: 0.42,
            session_enter_title: "Starting local host...".into(),
            session_enter_logs: vec![
                "Spawning host-server".into(),
                "Fetching host Room Token".into(),
            ],
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                session_enter_active: false,
                session_enter_progress: 0.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(logic.apply_chrome_to(&mut xr));
        assert!(xr.room.session_enter_active);
        assert!((xr.room.session_enter_progress - 0.42).abs() < f32::EPSILON);
        assert_eq!(xr.room.session_enter_title, "Starting local host...");
        assert_eq!(xr.room.session_enter_logs.len(), 2);
    }

    #[test]
    fn desktop_apply_chrome_does_not_latch_session_enter_overlay() {
        let logic = SharedDashLogic {
            session_enter_active: true,
            session_enter_progress: 0.9,
            session_enter_title: "peer".into(),
            session_enter_logs: vec!["x".into()],
            ..Default::default()
        };
        let mut desktop = DashState {
            room: RoomSession {
                home_session_actions_enabled: true,
                session_enter_active: false,
                session_enter_progress: 0.1,
                session_enter_title: "local".into(),
                session_enter_logs: Vec::new(),
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut desktop);
        assert!(!desktop.room.session_enter_active);
        assert!((desktop.room.session_enter_progress - 0.1).abs() < f32::EPSILON);
        assert_eq!(desktop.room.session_enter_title, "local");
        assert!(desktop.room.session_enter_logs.is_empty());
    }

    #[test]
    fn desktop_peer_open_during_enter_clears_live_auto_close() {
        // XR Menu toggled open via SharedDash while Desktop enter is active (#446).
        let logic = SharedDashLogic {
            open: true,
            ..Default::default()
        };
        let mut desktop = DashState {
            open: false,
            room: RoomSession {
                home_session_actions_enabled: true,
                session_enter_active: true,
                session_enter_close_dash_on_live: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(logic.apply_chrome_to(&mut desktop));
        assert!(desktop.open);
        assert!(!desktop.room.session_enter_close_dash_on_live);
        assert!(desktop.room.session_enter_active);
    }

    #[test]
    fn xr_chrome_push_does_not_clobber_desktop_session_enter() {
        let mut store = SharedDashLogic {
            session_enter_active: true,
            session_enter_progress: 0.55,
            session_enter_title: "Starting…".into(),
            session_enter_logs: vec!["a".into()],
            ..Default::default()
        };
        let xr = DashState {
            open: true,
            room: RoomSession {
                home_session_actions_enabled: false,
                session_enter_active: false,
                ..Default::default()
            },
            ..Default::default()
        };
        store.write_chrome_from(&xr);
        assert!(store.session_enter_active);
        assert!((store.session_enter_progress - 0.55).abs() < f32::EPSILON);
        assert_eq!(store.session_enter_title, "Starting…");
        assert_eq!(store.session_enter_logs, vec!["a".to_string()]);
        assert!(store.chrome_eq(&xr));
    }

    #[test]
    fn xr_apply_chrome_rejects_room_without_in_session() {
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Room,
            shell: OnboardingShell::Dash,
            in_session: false,
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                in_session_peer: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut xr);
        assert!(!xr.room.in_session_peer);
        assert_eq!(xr.tab, DashTab::Home);
    }

    #[test]
    fn xr_apply_chrome_accepts_inventory_when_live_same_update() {
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Inventory,
            shell: OnboardingShell::Dash,
            in_session: true,
            inventory_live: true,
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                in_session_peer: true,
                inventory_live_peer: false,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(xr.inventory_blocked());
        logic.apply_chrome_to(&mut xr);
        assert!(xr.room.inventory_live_peer);
        assert!(!xr.inventory_blocked());
        assert_eq!(xr.tab, DashTab::Inventory);
    }

    #[test]
    fn xr_apply_chrome_accepts_inventory_from_idle_same_update() {
        // Same shape as Room: both peer flags false -> in_session+live+Inventory.
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Inventory,
            shell: OnboardingShell::Dash,
            in_session: true,
            inventory_live: true,
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                in_session_peer: false,
                inventory_live_peer: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut xr);
        assert!(xr.room.in_session_peer);
        assert!(xr.room.inventory_live_peer);
        assert_eq!(xr.tab, DashTab::Inventory);
    }

    #[test]
    fn xr_apply_chrome_echoes_room_save_enable_and_status() {
        // x00b7: Desktop soft-enable + status must reach XR for armed look / feedback.
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Room,
            shell: OnboardingShell::Dash,
            in_session: true,
            inventory_live: true,
            room_save_enabled: true,
            room_save_status: "saved".into(),
            ..Default::default()
        };
        let mut xr = DashState {
            open: true,
            tab: DashTab::Home,
            room_save_enabled: false,
            room_save_status: String::new(),
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                home_session_actions_enabled: false,
                in_session_peer: false,
                inventory_live_peer: false,
                ..Default::default()
            },
            ..Default::default()
        };
        logic.apply_chrome_to(&mut xr);
        assert!(xr.room.inventory_live_peer);
        assert!(xr.room_save_enabled);
        assert_eq!(xr.room_save_status, "saved");
        assert!(xr.room_save_soft_enabled());
        assert!(xr.room_save_hit_enabled());
    }

    fn room_view(state: &DashState) -> AdaptedLayout {
        let mut view = AdaptedLayout::default();
        build_room_view(&mut view, state);
        view
    }

    fn has_room_save_hit(view: &AdaptedLayout) -> bool {
        view.hits
            .iter()
            .any(|hit| hit.widget == WidgetId::RoomSaveChanges)
    }

    #[test]
    fn room_save_soft_disabled_still_registers_hit() {
        // #329: Live soft-disable keeps muted look but hit remains so click can show a reason.
        let state = DashState {
            open: true,
            tab: DashTab::Room,
            room_sub_tab: RoomSubTab::Settings,
            canvas_w: 960.0,
            canvas_h: 540.0,
            room_save_enabled: false,
            room_save_status: String::new(),
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                worlds_in_room: true,
                home_session_actions_enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(state.room_save_live());
        assert!(!state.room_save_soft_enabled());
        assert!(state.room_save_hit_enabled());
        assert!(has_room_save_hit(&room_view(&state)));
    }

    #[test]
    fn room_save_busy_does_not_register_hit() {
        // #329: in-flight Save stays non-hit (debounce).
        let state = DashState {
            open: true,
            tab: DashTab::Room,
            room_sub_tab: RoomSubTab::Settings,
            canvas_w: 960.0,
            canvas_h: 540.0,
            room_save_enabled: true,
            room_save_status: "saving…".into(),
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                worlds_in_room: true,
                home_session_actions_enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(state.room_save_busy());
        assert!(!state.room_save_soft_enabled());
        assert!(!state.room_save_hit_enabled());
        assert!(!has_room_save_hit(&room_view(&state)));
    }

    #[test]
    fn room_save_not_live_does_not_register_hit() {
        // #329: Waiting / not-Live stays non-hit; only Live soft-disable gets click-reason.
        let state = DashState {
            open: true,
            tab: DashTab::Room,
            room_sub_tab: RoomSubTab::Settings,
            canvas_w: 960.0,
            canvas_h: 540.0,
            room_save_enabled: false,
            room_save_status: String::new(),
            connection: ConnectionEdit {
                shell: OnboardingShell::Dash,
                ..Default::default()
            },
            room: RoomSession {
                worlds_in_room: true,
                worlds_waiting_host: true,
                home_session_actions_enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!state.room_save_live());
        assert!(!state.room_save_soft_enabled());
        assert!(!state.room_save_hit_enabled());
        assert!(!has_room_save_hit(&room_view(&state)));
    }

    #[test]
    fn room_save_status_progress_classified_separately_from_fail() {
        assert!(room_save_status_is_progress(INTENT_BIND_PENDING_STATUS));
        assert!(room_save_status_is_progress("saving…"));
        // Free-text "in progress" must not classify as progress (avoid English coupling).
        assert!(!room_save_status_is_progress("upload in progress somehow"));
        assert!(!room_save_status_is_progress(
            "owner or host role required to Save (scene writer enforced by world)"
        ));
        assert!(!room_save_status_is_progress("saved"));
    }
}
