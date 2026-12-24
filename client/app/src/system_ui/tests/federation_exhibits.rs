//! MainHub federated exhibits section & visit confirmation modal tests (s-1115).

use super::*;
use crate::api::federation::FederatedExhibit;
use crate::prefs::operator::GatewayLocale;

fn sample_exhibit() -> FederatedExhibit {
    FederatedExhibit {
        operator_id: "22222222-2222-4222-8222-222222222222".into(),
        operator_name: "Mori Town".into(),
        exhibit_id: "lamp-01".into(),
        title: "Lamp Studio".into(),
        entry_endpoint: "https://mori.example".into(),
        content_rating: "all_ages".into(),
        updated_at: "2026-12-25T00:00:00Z".into(),
        expires_at: "2026-12-25T00:05:00Z".into(),
    }
}

fn main_hub_with_exhibit() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.canvas_w = 1280.0;
    ui.state.canvas_h = 760.0;
    ui.state.open = true;
    ui.state.locale = GatewayLocale::Ja;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.home_password = "site-a-secret-password".into();
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.room.worlds_rooms = vec![WorldsCatalogRow::new(
        "local-room-1",
        "public",
        "joinable",
        "owner-a",
    )];
    ui.state.room.federated_exhibits = vec![sample_exhibit()];
    ui.rebuild();
    ui
}

fn page_texts(ui: &SystemUi) -> Vec<&str> {
    let Some(page) = ui.page_overlay() else {
        return Vec::new();
    };
    page.meta
        .iter()
        .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
        .collect()
}

#[test]
fn s1115_main_hub_renders_separate_federation_section_and_confirm_modal() {
    let mut ui = main_hub_with_exhibit();
    let texts = page_texts(&ui);
    assert!(
        texts.iter().any(|t| t.contains("交流先（外部案内）")),
        "expected external exhibits section heading, got: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("[Mori Town] Lamp Studio")),
        "expected exhibit row text, got: {texts:?}"
    );
    assert_eq!(ui.state.room.worlds_rooms.len(), 1);
    assert!(ui.state.room.federation_visit_confirm.is_none());

    // Clicking the exhibit row opens the confirmation modal without switching yet.
    let Some(row0) = page_hit_rect(&ui, WidgetId::MainHubFedRow0) else {
        panic!("expected MainHubFedRow0 hit rect");
    };
    let action = ui.on_click(row0.x + 8.0, row0.y + 8.0);
    assert_eq!(action, UiAction::None);
    assert!(ui.state.room.federation_visit_confirm.is_some());
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);

    let modal_texts = page_texts(&ui);
    assert!(
        modal_texts
            .iter()
            .any(|t| t.contains("ここから先は相手の運営です")),
        "expected operator-boundary confirmation title, got: {modal_texts:?}"
    );
    assert!(
        modal_texts
            .iter()
            .any(|t| t.contains("https://mori.example")),
        "expected target entry_endpoint in confirmation modal, got: {modal_texts:?}"
    );

    // Cancel closes the modal and stays on site A.
    let Some(cancel) = page_hit_rect(&ui, WidgetId::FederationVisitCancel) else {
        panic!("expected FederationVisitCancel hit rect");
    };
    let cancel_action = ui.on_click(cancel.x + 8.0, cancel.y + 8.0);
    assert_eq!(cancel_action, UiAction::None);
    assert!(ui.state.room.federation_visit_confirm.is_none());
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
    assert_eq!(
        ui.state.connection.home_logged_in_as.as_deref(),
        Some("alice")
    );
}

#[test]
fn s1115_confirming_federation_visit_switches_endpoints_and_clears_site_a_secrets() {
    let mut ui = main_hub_with_exhibit();
    let Some(row0) = page_hit_rect(&ui, WidgetId::MainHubFedRow0) else {
        panic!("expected MainHubFedRow0 hit rect");
    };
    assert_eq!(ui.on_click(row0.x + 8.0, row0.y + 8.0), UiAction::None);

    let Some(confirm) = page_hit_rect(&ui, WidgetId::FederationVisitConfirm) else {
        panic!("expected FederationVisitConfirm hit rect");
    };
    let action = ui.on_click(confirm.x + 8.0, confirm.y + 8.0);
    assert_eq!(action, UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    assert_eq!(ui.state.connection.custom_host, "https://mori.example");
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.home_logged_in_as.is_none());
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.room.federation_visit_confirm.is_none());
}

#[test]
fn s1115_federation_visit_switch_is_blocked_while_in_session() {
    let mut ui = main_hub_with_exhibit();
    ui.state.room.worlds_in_room = true;
    ui.state.room.federation_visit_confirm = Some(sample_exhibit());

    let action = ui.dispatch_widget_click(WidgetId::FederationVisitConfirm);
    assert_eq!(action, UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
}
