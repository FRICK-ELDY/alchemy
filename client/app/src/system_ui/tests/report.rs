//! Report dialog (x0154): blocks input behind it; navigation dismisses it.

use super::*;

fn ui_with_report_modal() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    // Debug shows the Advanced room_id field, so the focus is a real text target behind the dialog.
    ui.state.settings_category = SettingsCategory::Debug;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    // A text field of the page underneath holds focus when the dialog opens.
    ui.state.connection.home_focus = Some(HomeField::RoomId);
    let ring = std::sync::Arc::new(Mutex::new(alchemy_voice_clip::VoiceClipRingBuffer::new(
        alchemy_voice_clip::VoiceClipConfig::default(),
    )));
    let flow = crate::voice::report::ReportFlow::new(ring);
    let now = std::time::Instant::now();
    flow.open(None, now);
    ui.state.report = flow.snapshot("http://w", now);
    ui.rebuild();
    ui
}

#[test]
fn report_dialog_blocks_typing_scrolling_and_enter_behind_it() {
    let mut ui = ui_with_report_modal();
    assert!(ui.state.report.modal.is_some());
    assert!(!ui.accepts_text_input(), "no text reaches a hidden field");
    assert!(!ui.wants_ime());
    let before = ui.state.settings_scroll;
    ui.on_scroll(480.0, 270.0, 200.0);
    assert_eq!(ui.state.settings_scroll, before);
    assert_eq!(ui.on_home_enter(), UiAction::None);
}

#[test]
fn a_bottom_tab_press_dismisses_the_report_dialog_instead_of_navigating() {
    let mut ui = ui_with_report_modal();
    // A tab other than the current one: navigating would change `state.tab`.
    let rect = chrome_hit_rect(&ui, WidgetId::TabHome).expect("home tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::Report(ReportOp::Close));
    assert_eq!(
        ui.state.tab,
        DashTab::Settings,
        "the hidden tab is untouched"
    );
}
