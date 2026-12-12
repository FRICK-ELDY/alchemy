//! Official virtual keyboard, IME preedit / commit, secret-field bypass.

use super::*;

#[test]
fn ime_preedit_and_commit_into_home_field() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_focus = Some(HomeField::Identifier);
    ui.state.connection.home_logged_in_as = None;
    assert!(ui.accepts_text_input());
    assert_eq!(ui.wants_ime(), ui.accepts_text_input());
    ui.on_ime_preedit("あ", Some((0, 1)));
    assert_eq!(ui.ime_preedit(), "あ");
    ui.on_ime_commit("亜");
    assert!(ui.ime_preedit().is_empty());
    assert!(ui.state.connection.home_identifier.contains('亜'));
    ui.on_ime_disabled();
    assert!(ui.ime_preedit().is_empty());
}

#[test]
fn official_keyboard_hidden_without_text_focus() {
    let mut ui = SystemUi::new();
    ui.set_canvas_size(960, 540);
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_focus = None;
    ui.rebuild();
    assert!(ui.keyboard_overlay().is_none());
    assert!(!ui.keyboard.visible);
}

fn focus_home_identifier() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.set_canvas_size(960, 540);
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_focus = Some(HomeField::Identifier);
    ui.state.connection.home_logged_in_as = None;
    ui.rebuild();
    ui
}

fn focus_home_identifier_vr_kb() -> SystemUi {
    let mut ui = focus_home_identifier();
    ui.vr_keyboard_enabled = true;
    ui.rebuild();
    ui
}

fn click_key(ui: &mut SystemUi, id: crate::virtual_keyboard::KeyId) -> UiAction {
    use crate::virtual_keyboard::key_face_rects;
    let faces = key_face_rects(&mut ui.keyboard);
    let (rect, _) = faces.iter().find(|(_, k)| *k == id).expect("key");
    ui.on_keyboard_click(rect[0] + 1.0, rect[1] + 1.0)
}

#[test]
fn official_keyboard_hidden_on_desktop_even_with_focus() {
    let ui = focus_home_identifier();
    assert!(!ui.vr_keyboard_enabled);
    assert!(ui.accepts_text_input());
    assert!(ui.keyboard_overlay().is_none());
    assert!(!ui.keyboard.visible);
}

#[test]
fn official_keyboard_xr_queues_ime_inject_not_direct_write() {
    use crate::surface::ImeKeyInject;
    use crate::virtual_keyboard::KeyId;

    let mut ui = focus_home_identifier_vr_kb();
    assert!(ui.accepts_text_input());
    assert!(ui.wants_ime());
    assert!(!ui.focus_is_secret());
    assert!(ui.keyboard_overlay().is_some());
    assert_eq!(click_key(&mut ui, KeyId::Char('a')), UiAction::None);
    assert!(
        ui.state.connection.home_identifier.is_empty(),
        "XR KB must not direct-write; got {:?}",
        ui.state.connection.home_identifier
    );
    assert_eq!(ui.drain_ime_injects(), vec![ImeKeyInject::Char('a')]);
}

fn focus_home_password_vr_kb() -> SystemUi {
    let mut ui = focus_home_identifier_vr_kb();
    ui.state.connection.home_focus = Some(HomeField::Password);
    ui.rebuild();
    ui
}

#[test]
fn official_keyboard_xr_password_bypasses_ime_inject() {
    use crate::virtual_keyboard::KeyId;

    let mut ui = focus_home_password_vr_kb();
    assert!(ui.accepts_text_input());
    assert!(ui.focus_is_secret());
    assert!(
        !ui.wants_ime(),
        "secret focus must keep Desktop IME allowed=false"
    );
    assert_eq!(click_key(&mut ui, KeyId::Char('s')), UiAction::None);
    assert_eq!(click_key(&mut ui, KeyId::Char('e')), UiAction::None);
    assert_eq!(ui.state.connection.home_password, "se");
    assert!(
        ui.drain_ime_injects().is_empty(),
        "password must never enter pending_ime_injects / SendInput"
    );
    assert_eq!(click_key(&mut ui, KeyId::Backspace), UiAction::None);
    assert_eq!(ui.state.connection.home_password, "s");
    assert!(ui.drain_ime_injects().is_empty());
    // IME chrome keys are no-ops on secret fields (still no inject queue).
    assert_eq!(click_key(&mut ui, KeyId::ImeToggle), UiAction::None);
    assert_eq!(click_key(&mut ui, KeyId::ImeLang), UiAction::None);
    assert!(ui.drain_ime_injects().is_empty());
}

#[test]
fn focusing_password_cancels_prior_ime_composition() {
    use crate::surface::ImeKeyInject;

    let mut ui = focus_home_identifier_vr_kb();
    ui.ime_preedit = "にほん".into();
    let hit = ui
        .page_overlay()
        .expect("home page")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::HomeFieldPassword)
        .cloned()
        .expect("password field hit");
    let [x, y, _, _] = hit.rect;
    let _ = ui.on_click(x + 1.0, y + 1.0);
    assert!(ui.ime_preedit.is_empty());
    assert!(ui.focus_is_secret());
    let injects = ui.drain_ime_injects();
    assert_eq!(
        injects,
        vec![ImeKeyInject::CancelComposition],
        "entering password must cancel leftover OS composition only"
    );
}

#[test]
fn wants_ime_false_while_password_focused() {
    let mut ui = focus_home_identifier();
    assert!(ui.wants_ime());
    ui.state.connection.home_focus = Some(HomeField::Password);
    assert!(ui.accepts_text_input());
    assert!(
        !ui.wants_ime(),
        "password must keep set_ime_allowed(false) on Desktop"
    );
    ui.on_text_input("secret");
    assert_eq!(ui.state.connection.home_password, "secret");
}

#[test]
fn ime_commit_and_preedit_rejected_on_secret_focus() {
    let mut ui = focus_home_identifier();
    ui.on_ime_preedit("に", Some((0, 1)));
    assert_eq!(ui.ime_preedit(), "に");
    assert_eq!(ui.state.connection.ime_preedit_paint, "に");
    ui.state.connection.home_focus = Some(HomeField::Password);
    // Late Preedit / Commit after focus move must not touch home_password.
    ui.on_ime_preedit("にほん", Some((0, 3)));
    assert!(ui.ime_preedit().is_empty());
    assert!(
        ui.state.connection.ime_preedit_paint.is_empty(),
        "secret Preedit reject must clear field paint suffix"
    );
    ui.on_ime_commit("日本");
    assert!(
        ui.state.connection.home_password.is_empty(),
        "OS IME Commit must not write secret fields; got {:?}",
        ui.state.connection.home_password
    );
}

#[test]
fn password_reclick_does_not_requeue_cancel() {
    let mut ui = focus_home_identifier();
    let hit = ui
        .page_overlay()
        .expect("home page")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::HomeFieldPassword)
        .cloned()
        .expect("password field hit");
    let [x, y, _, _] = hit.rect;
    let _ = ui.on_click(x + 1.0, y + 1.0);
    assert_eq!(ui.drain_ime_injects().len(), 1);
    let _ = ui.on_click(x + 1.0, y + 1.0);
    assert!(
        ui.drain_ime_injects().is_empty(),
        "already-secret re-click must not re-queue CancelComposition"
    );
}

#[test]
fn tab_into_password_cancels_composition_like_click() {
    use crate::surface::ImeKeyInject;

    let mut ui = focus_home_identifier();
    ui.ime_preedit = "にほん".into();
    ui.state.connection.home_mode = HomeMode::Login;
    ui.on_home_tab_key();
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    assert!(ui.ime_preedit.is_empty());
    assert_eq!(
        ui.drain_ime_injects(),
        vec![ImeKeyInject::CancelComposition],
        "Tab → Password must cancel OS composition (not click-only)"
    );
}

#[test]
fn desktop_password_click_cancels_without_vr_keyboard() {
    use crate::surface::ImeKeyInject;

    let mut ui = focus_home_identifier();
    assert!(!ui.vr_keyboard_enabled);
    ui.ime_preedit = "あ".into();
    let hit = ui
        .page_overlay()
        .expect("home page")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::HomeFieldPassword)
        .cloned()
        .expect("password field hit");
    let [x, y, _, _] = hit.rect;
    let _ = ui.on_click(x + 1.0, y + 1.0);
    assert!(ui.focus_is_secret());
    assert!(ui.ime_preedit.is_empty());
    assert_eq!(
        ui.drain_ime_injects(),
        vec![ImeKeyInject::CancelComposition],
        "Desktop Solo password click must cancel composition too"
    );
}

#[test]
fn ime_snapshot_ignored_while_secret_focused() {
    use crate::surface::{ImeFace, ImeSnapshot};

    let mut ui = focus_home_password_vr_kb();
    ui.ime_preedit = "stale".into();
    ui.keyboard.set_ime_chrome(true, "あ");
    assert!(ui.apply_ime_snapshot(ImeSnapshot {
        generation: 1,
        preedit: "にほん".into(),
        candidates: vec!["日本".into()],
        selected: Some(0),
        ime_open: true,
        face: ImeFace::Japanese,
    }));
    assert!(
        ui.ime_preedit().is_empty(),
        "secret focus must not adopt OS preedit"
    );
    assert!(!ui.candidates.visible);
    assert!(!ui.keyboard.ime_on);
}

#[test]
fn official_keyboard_shift_uppercase_and_hit_paint() {
    use crate::surface::ImeKeyInject;
    use crate::virtual_keyboard::{key_face_rects, KeyId};

    let mut ui = focus_home_identifier_vr_kb();
    let faces = key_face_rects(&mut ui.keyboard);
    let paint_rects: Vec<[f32; 4]> = ui
        .keyboard_overlay()
        .expect("keyboard")
        .paint
        .prims
        .iter()
        .map(|p| p.rect)
        .collect();
    assert!(!faces.is_empty());
    for (rect, _) in &faces {
        assert!(
            paint_rects.iter().any(|p| p == rect),
            "key face {:?} missing from keyboard paint",
            rect
        );
    }
    assert_eq!(click_key(&mut ui, KeyId::Shift), UiAction::None);
    assert_eq!(click_key(&mut ui, KeyId::Char('a')), UiAction::None);
    assert_eq!(ui.drain_ime_injects(), vec![ImeKeyInject::Char('A')]);
    assert!(ui.state.connection.home_identifier.is_empty());
}

#[test]
fn official_keyboard_backspace_enter_hide_sink() {
    use crate::surface::ImeKeyInject;
    use crate::virtual_keyboard::KeyId;

    let mut ui = focus_home_identifier_vr_kb();
    assert_eq!(click_key(&mut ui, KeyId::Char('a')), UiAction::None);
    assert_eq!(click_key(&mut ui, KeyId::Backspace), UiAction::None);
    assert_eq!(
        ui.drain_ime_injects(),
        vec![ImeKeyInject::Char('a'), ImeKeyInject::Backspace]
    );

    let mut via_key = focus_home_identifier_vr_kb();
    assert_eq!(click_key(&mut via_key, KeyId::Enter), UiAction::None);
    assert_eq!(via_key.drain_ime_injects(), vec![ImeKeyInject::Enter]);

    let mut ui = focus_home_identifier_vr_kb();
    assert_eq!(click_key(&mut ui, KeyId::Hide), UiAction::None);
    assert!(ui.state.connection.home_focus.is_none());
    assert!(!ui.accepts_text_input());
    assert!(ui.keyboard_overlay().is_none());
    assert_eq!(
        ui.drain_ime_injects(),
        vec![ImeKeyInject::CancelComposition],
        "Hide must cancel IME only — never Escape/Dash-toggle inject"
    );
    assert!(ui.state.open, "Hide must not close Dash");
}

#[test]
fn official_keyboard_ime_toggle_and_lang_queue_inject() {
    use crate::surface::ImeKeyInject;
    use crate::virtual_keyboard::KeyId;

    let mut ui = focus_home_identifier_vr_kb();
    assert_eq!(click_key(&mut ui, KeyId::ImeToggle), UiAction::None);
    assert_eq!(click_key(&mut ui, KeyId::ImeLang), UiAction::None);
    assert_eq!(
        ui.drain_ime_injects(),
        vec![ImeKeyInject::ImeToggle, ImeKeyInject::ImeCycleProfile]
    );
}

#[test]
fn preedit_fallback_candidates_paint_strip() {
    use crate::surface::{ImeFace, ImeSnapshot};

    // Desktop publish path fills empty OS lists from preedit before XR pull.
    let mut snap = ImeSnapshot {
        preedit: "にほん".into(),
        ime_open: true,
        face: ImeFace::Japanese,
        ..Default::default()
    };
    snap.ensure_visible_composition_candidates();
    let mut ui = focus_home_identifier_vr_kb();
    ui.keyboard
        .set_ime_chrome(snap.ime_open, snap.face.on_label());
    ui.candidates
        .set_candidates(&snap.candidates, snap.selected);
    ui.sync_candidates_view();
    assert!(ui.keyboard.ime_on);
    assert_eq!(ui.keyboard.ime_on_label, "あ");
    assert!(ui.candidates.visible);
    assert!(ui.candidates_overlay().is_some());
    let faces = crate::ime_candidates::candidate_face_rects(&ui.candidates);
    assert_eq!(
        ui.on_candidates_click(faces[0].0[0] + 1.0, faces[0].0[1] + 1.0),
        Some(0)
    );
}

#[test]
fn ime_preedit_paints_into_focused_field() {
    let mut ui = focus_home_identifier();
    ui.on_ime_preedit("あ", Some((0, 1)));
    assert_eq!(ui.ime_preedit(), "あ");
    assert!(
        ui.state.connection.ime_preedit_paint == "あ"
            || ui
                .page_overlay()
                .map(|p| p.meta.iter().any(|m| {
                    m.label
                        .as_ref()
                        .map(|l| l.text.as_str().contains('あ'))
                        .unwrap_or(false)
                }))
                .unwrap_or(false),
        "preedit should be visible on focused field paint"
    );
}

#[test]
fn on_ime_disabled_clears_preedit_paint() {
    let mut ui = focus_home_identifier();
    ui.on_ime_preedit("あ", Some((0, 1)));
    assert!(!ui.ime_preedit().is_empty());
    assert_eq!(ui.state.connection.ime_preedit_paint, "あ");
    ui.on_ime_disabled();
    assert!(ui.ime_preedit().is_empty());
    assert!(
        ui.state.connection.ime_preedit_paint.is_empty(),
        "Disabled must clear field paint suffix"
    );
}

#[test]
fn candidate_click_forwards_os_index_to_bridge() {
    use crate::surface::ImeBridge;

    // Contract: XR click index is forwarded as-is for Desktop select+CPS_COMPLETE.
    let mut ui = focus_home_identifier_vr_kb();
    ui.candidates
        .set_candidates(&["亜".into(), "阿".into(), String::new()], Some(0));
    ui.sync_candidates_view();
    let faces = crate::ime_candidates::candidate_face_rects(&ui.candidates);
    let idx = ui
        .on_candidates_click(faces[1].0[0] + 1.0, faces[1].0[1] + 1.0)
        .expect("candidate 1");
    assert_eq!(idx, 1);
    let bridge = ImeBridge::default();
    bridge.request_candidate_select(idx);
    assert_eq!(bridge.take_candidate_select(), Some(1));
}

#[test]
fn candidates_click_returns_index_and_hit_paint() {
    use crate::ime_candidates::candidate_face_rects;

    let mut ui = focus_home_identifier_vr_kb();
    ui.candidates
        .set_candidates(&["亜".into(), "阿".into()], Some(0));
    ui.sync_candidates_view();
    assert!(ui.candidates_overlay().is_some());
    let faces = candidate_face_rects(&ui.candidates);
    let paint: Vec<[f32; 4]> = ui
        .candidates_overlay()
        .unwrap()
        .paint
        .prims
        .iter()
        .map(|p| p.rect)
        .collect();
    for (rect, _) in &faces {
        assert!(paint.iter().any(|p| p == rect));
    }
    assert_eq!(
        ui.on_candidates_click(faces[1].0[0] + 1.0, faces[1].0[1] + 1.0),
        Some(1)
    );
}
