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
pub(crate) mod connection_status_i18n;
pub(crate) mod gateway_i18n;
mod home;
mod inventory;
mod metrics;
mod report;
mod room;
mod settings;
mod state;
mod tos;
mod uix_pages;
mod worlds;

pub(crate) use self::chrome::{build_chrome_hud_view, build_chrome_view};
pub(crate) use self::uix_pages::{is_uix_migrated_page, DashUixPages};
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
    access_level_from_widget, access_widget, fresh_create_room_id, is_replaceable_home_status,
    laser_float_nudge, rating_from_widget, rating_widget, ConnectionEdit, ConnectionPhase,
    ConnectionStatusState, CustomEndpointField, DashState, DashTab, GatewayPrefsReturnFocus,
    HomeField, HomeMode, MainHubTab, OnboardingShell, OperatorVerificationStatus, RoomSession,
    RoomSubTab, SettingsCategory, SharedDashLogic, SharedDashStore, DEFAULT_SESSION_NAME,
    SESSION_NAME_MAX,
};
pub(crate) use self::worlds::active_resume_room;
// Child views (`use super::*`) resolve these through the dash namespace.
// Keep as private `use` (not `pub use`): metrics items are `pub(super)` and cannot
// be re-exported further; `allow` documents the intentional parent-namespace bridge.
pub(crate) use self::metrics::welcome_layout_rects;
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
    build_gateway_prefs_view, build_settings_view, settings_input_device_index,
    settings_output_device_index,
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
        HomeField::VcsBranch => state.inventory_vcs.branch.clone(),
        HomeField::VcsMessage => state.inventory_vcs.message.clone(),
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

/// Shared scrollbar painter (outside content clip so the thumb stays visible · s-979).
pub(super) fn push_scrollbar(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    bar: self::metrics::SettingsScrollbarGeom,
    track_id: WidgetId,
    thumb_id: WidgetId,
) {
    let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
    let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
    let pill = |r: Rect| {
        let radius = 0.5 * r.w.min(r.h);
        crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
    };
    view.push_rect_styled(
        bar.track,
        state.interact(track_id, track_base),
        Some(pill(bar.track)),
        None,
    );
    view.register_hit(track_id, bar.track);
    view.push_rect_styled(
        bar.thumb,
        state.interact(thumb_id, thumb_base),
        Some(pill(bar.thumb)),
        None,
    );
    view.register_hit(thumb_id, bar.thumb);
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
    /// Pre-auth display & lightweight preferences modal (s-987).
    GatewayPrefs,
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
    // s-987: pre-auth display preferences modal sits over Welcome / Sign-in without changing shell.
    if state.gateway_prefs_open {
        return Some(PageOverlayKind::GatewayPrefs);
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
        PageOverlayKind::GatewayPrefs => build_gateway_prefs_view(out, state),
    }
}

#[cfg(test)]
mod tests;
