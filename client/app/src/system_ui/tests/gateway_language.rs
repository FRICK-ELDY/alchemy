//! Gateway JA/EN locale switching, persistence, proper-noun preservation, and fallback tests (s-988).
//!
//! Guarantees verified:
//! - Switching JA / EN via `Step1LocaleToggle` updates Welcome, connection picker, auth, ToS,
//!   pre-auth display preferences, warnings, and the client-local garden hint while emitting
//!   `UiAction::LocaleChanged` without mutating endpoints or triggering network actions.
//! - Selected locale persists across restarts via `OnboardingPrefs` (with safe fallback on legacy
//!   or unknown locale codes) and synchronizes across Desktop <-> XR via `SharedDashLogic`.
//! - Proper nouns and identifiers (usernames, operator display names, handles, URLs, hosts) are
//!   never translated, and secret inputs (passwords) are never exposed or passed to translation.
//! - Missing-translation fallbacks and mixed JA/EN labels produce no dropped buttons or omitted
//!   Tier-2 glyphs across the responsive viewport matrix.

use super::*;
use crate::api::auth::{
    AffiliatedMember, AffiliationBadge, AffiliationState, MemberId, OperatorIdentity,
};
use crate::api::tos_gate::{TosInfo, TosPrompt};
use crate::prefs::operator::{
    ConnectionProfile, GatewayLocale, OnboardingPrefs, OperatorKind, FRICK_PUBLIC_DISPLAY_HOST,
    FRICK_PUBLIC_DISPLAY_NAME,
};
use crate::system_ui::dash::gateway_i18n;

const VIEWPORT_MATRIX: [(f32, f32); 5] = [
    (480.0, 800.0),
    (960.0, 540.0),
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (3440.0, 1440.0),
];

fn click_center(ui: &mut SystemUi, r: Rect) -> UiAction {
    ui.on_click(r.x + r.w * 0.5, r.y + r.h * 0.5)
}

fn rect_in_bounds(r: Rect, w: f32, h: f32) -> bool {
    r.w > 1.0
        && r.h > 1.0
        && r.x >= -0.5
        && r.y >= -0.5
        && r.x + r.w <= w + 0.5
        && r.y + r.h <= h + 0.5
}

fn welcome_ui(w: f32, h: f32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = w;
    ui.state.canvas_h = h;
    ui.rebuild();
    ui
}

#[test]
fn welcome_and_garden_hint_switch_between_ja_and_en_and_preserve_proper_nouns() {
    let mut ui = welcome_ui(1280.0, 720.0);
    let initial_operator = ui.state.connection.operator;
    let initial_endpoints = ui.state.current_connection_endpoints();

    // Default JA copy + garden hint + proper nouns intact.
    assert_eq!(ui.state.locale, GatewayLocale::Ja);
    assert!(chrome_label_contains(&ui, "JA"));
    assert!(chrome_label_contains(&ui, "表示設定"));
    assert!(chrome_label_contains(&ui, "終了"));
    assert!(page_label_contains(&ui, "Alchemy"));
    assert!(page_label_contains(&ui, "想像を、みんなの世界に。"));
    assert!(page_label_contains(&ui, "はじめる"));
    assert!(page_label_contains(&ui, "別のサーバーに接続"));
    assert!(page_label_contains(&ui, "結晶を台座に置いてみよう"));
    assert!(page_label_contains(&ui, "端末内のお試し・保存なし"));
    assert!(page_label_contains(&ui, FRICK_PUBLIC_DISPLAY_NAME));
    assert!(page_label_contains(&ui, FRICK_PUBLIC_DISPLAY_HOST));

    // Toggle to EN via Welcome utility bar: emits LocaleChanged only, no endpoint mutation.
    let Some(locale_btn) = chrome_hit_rect(&ui, WidgetId::Step1LocaleToggle) else {
        panic!("Welcome utility bar must expose Step1LocaleToggle");
    };
    assert_eq!(click_center(&mut ui, locale_btn), UiAction::LocaleChanged);
    assert_eq!(ui.state.locale, GatewayLocale::En);
    assert_eq!(ui.state.connection.operator, initial_operator);
    assert_eq!(ui.state.current_connection_endpoints(), initial_endpoints);

    assert!(chrome_label_contains(&ui, "EN"));
    assert!(chrome_label_contains(&ui, "Display"));
    assert!(chrome_label_contains(&ui, "Exit"));
    assert!(page_label_contains(&ui, "Alchemy"));
    assert!(page_label_contains(
        &ui,
        "Turn imagination into shared worlds."
    ));
    assert!(page_label_contains(&ui, "Get started"));
    assert!(page_label_contains(&ui, "Connect to another server"));
    assert!(page_label_contains(
        &ui,
        "Place the crystal on the pedestal"
    ));
    assert!(page_label_contains(&ui, "Local preview only · not saved"));
    assert!(page_label_contains(&ui, FRICK_PUBLIC_DISPLAY_NAME));
    assert!(page_label_contains(&ui, FRICK_PUBLIC_DISPLAY_HOST));

    // Toggle back to JA.
    let Some(locale_btn_en) = chrome_hit_rect(&ui, WidgetId::Step1LocaleToggle) else {
        panic!("Welcome utility bar must keep Step1LocaleToggle in EN");
    };
    assert_eq!(
        click_center(&mut ui, locale_btn_en),
        UiAction::LocaleChanged
    );
    assert_eq!(ui.state.locale, GatewayLocale::Ja);
    assert!(page_label_contains(&ui, "はじめる"));
}

#[test]
fn picker_auth_tos_warnings_and_prefs_switch_between_ja_and_en() {
    let mut ui = welcome_ui(1280.0, 720.0);

    // 1. Pre-auth display preferences panel switches JA <-> EN.
    ui.state.gateway_prefs_open = true;
    ui.rebuild();
    assert!(page_label_contains(&ui, "表示設定"));
    assert!(page_label_contains(&ui, "動きを減らす: OFF"));
    assert!(page_label_contains(&ui, "軽量表示: OFF"));
    assert!(page_label_contains(&ui, "閉じる"));

    ui.state.locale = GatewayLocale::En;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Display preferences"));
    assert!(page_label_contains(&ui, "Reduce motion: OFF"));
    assert!(page_label_contains(&ui, "Lightweight display: OFF"));
    assert!(page_label_contains(&ui, "Close"));
    ui.state.gateway_prefs_open = false;

    // 2. Step1 connection picker + cleartext & mismatch warnings.
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_direct_open = true;
    ui.state.connection.custom_host = "http://remote-plain.example".into();
    ui.state.refresh_custom_endpoints_from_host();
    assert!(ui.state.block_unconfirmed_cleartext_remote());
    ui.state.connection.home_affiliation = AffiliationState::OperatorMismatch {
        endpoint: "https://hub-a.example".into(),
        expected_operator_id: "op-alpha".into(),
        observed_operator_id: "op-beta".into(),
        observed_display_name: "東京 Lab Studio".into(),
        observed_handle_domain: "tokyo.example".into(),
    };

    ui.state.locale = GatewayLocale::Ja;
    ui.rebuild();
    assert!(page_label_contains(&ui, "接続先を選択"));
    assert!(page_label_contains(&ui, "直接接続"));
    assert!(page_label_contains(
        &ui,
        "暗号化されていないリモート接続です"
    ));
    assert!(page_label_contains(&ui, "運営 ID 不一致"));
    assert!(page_label_contains(&ui, "確認してリセット"));

    ui.state.locale = GatewayLocale::En;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Choose where to connect"));
    assert!(page_label_contains(&ui, "Direct connect"));
    assert!(page_label_contains(
        &ui,
        "Unencrypted link to a remote host"
    ));
    assert!(page_label_contains(&ui, "Operator ID mismatch"));
    assert!(page_label_contains(&ui, "Confirm & reset"));

    // 3. Signed-out Auth (Login & Register).
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Login;
    ui.state.locale = GatewayLocale::Ja;
    ui.rebuild();
    assert!(page_label_contains(&ui, "サインイン"));
    assert!(page_label_contains(&ui, "接続先を変更"));
    assert!(page_label_contains(&ui, "ユーザー名またはメール"));
    assert!(page_label_contains(&ui, "パスワード"));
    assert!(page_label_contains(&ui, "サインイン状態を保持"));

    ui.state.locale = GatewayLocale::En;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Sign in"));
    assert!(page_label_contains(&ui, "Change server"));
    assert!(page_label_contains(&ui, "Username or email"));
    assert!(page_label_contains(&ui, "Password"));
    assert!(page_label_contains(&ui, "Remember me"));

    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.auth_scroll = ui.state.auth_max_scroll();
    ui.state.locale = GatewayLocale::Ja;
    ui.rebuild();
    assert!(page_label_contains(&ui, "アカウント作成"));
    assert!(page_label_contains(&ui, "利用規約に同意する"));

    ui.state.locale = GatewayLocale::En;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Create account"));
    assert!(page_label_contains(&ui, "I agree to the Terms of Service"));

    // 4. ToS re-consent modal preserves version & URL verbatim.
    let mut prompt = TosPrompt::pending();
    prompt.show_info(
        TosInfo {
            tos_version: "2026-12-v2".into(),
            tos_url: "https://frick-eldy.com/terms/v2".into(),
        },
        "",
    );
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.connection.home_logged_in_as = Some("田中_Alice".into());
    ui.state.room.tos_reconsent = Some(prompt);

    ui.state.locale = GatewayLocale::Ja;
    ui.rebuild();
    assert!(page_label_contains(&ui, "利用規約が更新されました"));
    assert!(page_label_contains(&ui, "バージョン: 2026-12-v2"));
    assert!(page_label_contains(
        &ui,
        "規約URL: https://frick-eldy.com/terms/v2"
    ));
    assert!(page_label_contains(&ui, "同意する"));
    assert!(page_label_contains(&ui, "今はしない"));

    ui.state.locale = GatewayLocale::En;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Terms of Service updated"));
    assert!(page_label_contains(&ui, "Version: 2026-12-v2"));
    assert!(page_label_contains(
        &ui,
        "Read: https://frick-eldy.com/terms/v2"
    ));
    assert!(page_label_contains(&ui, "I agree"));
    assert!(page_label_contains(&ui, "Not now"));
}

#[test]
fn locale_persists_across_restart_and_syncs_via_shared_dash_logic() {
    // 1. Default prefs locale is JA.
    let mut prefs = OnboardingPrefs::default();
    assert_eq!(prefs.locale, GatewayLocale::Ja);

    // 2. Legacy JSON without `locale` deserializes cleanly to JA.
    let legacy_json = r#"{
        "operator_chosen": true,
        "operator": "official",
        "custom_host": "127.0.0.1",
        "auth_url": "https://frick-eldy.com",
        "world_url": "https://frick-eldy.com",
        "assets_url": "https://frick-eldy.com",
        "zenoh_connect": "tls/relay.frick-eldy.com:7447"
    }"#;
    let legacy: OnboardingPrefs = match serde_json::from_str(legacy_json) {
        Ok(parsed) => parsed,
        Err(err) => panic!("legacy onboarding prefs must deserialize: {err}"),
    };
    assert_eq!(legacy.locale, GatewayLocale::Ja);

    // 3. Unknown locale code falls back safely to JA without dropping other prefs.
    let unknown_json = r#"{
        "operator_chosen": true,
        "operator": "official",
        "custom_host": "127.0.0.1",
        "auth_url": "https://frick-eldy.com",
        "world_url": "https://frick-eldy.com",
        "assets_url": "https://frick-eldy.com",
        "zenoh_connect": "tls/relay.frick-eldy.com:7447",
        "locale": "fr-FR"
    }"#;
    let unknown: OnboardingPrefs = match serde_json::from_str(unknown_json) {
        Ok(parsed) => parsed,
        Err(err) => panic!("unknown locale code must fall back safely: {err}"),
    };
    assert_eq!(unknown.locale, GatewayLocale::Ja);
    assert!(unknown.operator_chosen);

    // 4. Round-trip persistence of EN across simulated restart.
    prefs.locale = GatewayLocale::En;
    let encoded = match serde_json::to_string(&prefs) {
        Ok(raw) => raw,
        Err(err) => panic!("encode onboarding prefs: {err}"),
    };
    let reloaded: OnboardingPrefs = match serde_json::from_str(&encoded) {
        Ok(parsed) => parsed,
        Err(err) => panic!("decode onboarding prefs: {err}"),
    };
    assert_eq!(reloaded.locale, GatewayLocale::En);

    // 5. SharedDashLogic mirrors locale across Desktop <-> XR chrome sync.
    let mut desktop = SystemUi::new();
    desktop.state.locale = GatewayLocale::En;
    let snap = SharedDashLogic::from_state(&desktop.state);

    let mut xr = SystemUi::new();
    assert_eq!(xr.state.locale, GatewayLocale::Ja);
    assert!(snap.apply_chrome_to(&mut xr.state));
    assert_eq!(xr.state.locale, GatewayLocale::En);
}

#[test]
fn proper_nouns_urls_mixed_names_and_secrets_are_never_translated_or_leaked() {
    let mut ui = welcome_ui(1280.0, 720.0);
    let mixed_operator = "東京 Lab Studio";
    let mixed_user = "田中_Alice";
    let custom_url = "https://hub-jp.example/auth";
    let secret_pw = "SuperSecret!Pass#988";

    // Step1 Recent profile preserves mixed display_name and URL verbatim in both JA and EN.
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.connection_profiles = vec![ConnectionProfile {
        id: "auth:https://hub-jp.example/auth".into(),
        display_name: mixed_operator.into(),
        auth_url: custom_url.into(),
        world_url: "https://hub-jp.example/world".into(),
        assets_url: "https://hub-jp.example/assets".into(),
        zenoh_connect: "tls/hub-jp.example:7447".into(),
        last_used: 10,
        confirmed_operator_id: None,
        confirmed_handle_domain: None,
    }];
    for locale in [GatewayLocale::Ja, GatewayLocale::En] {
        ui.state.locale = locale;
        ui.rebuild();
        assert!(
            page_label_contains(&ui, mixed_operator),
            "{locale:?}: operator display name must not be translated"
        );
        assert!(
            page_label_contains(&ui, custom_url),
            "{locale:?}: URL must not be translated"
        );
    }

    // Auth view never leaks or translates password inputs and preserves mixed server/handle names.
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "hub-jp.example".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.connection.home_username = mixed_user.into();
    ui.state.connection.home_password = secret_pw.into();
    ui.state.connection.home_password_confirm = secret_pw.into();
    let Some(op) = OperatorIdentity::new("op-tokyo", mixed_operator, "tokyo.example") else {
        panic!("valid operator identity");
    };
    let Some(mid) = MemberId::new("op-tokyo", "u-1") else {
        panic!("valid member id");
    };
    let member = AffiliatedMember {
        member_id: mid,
        username: mixed_user.into(),
        operator: op,
        badge: AffiliationBadge::Lab,
    };
    ui.state.connection.home_affiliation = AffiliationState::Confirmed(member);

    for locale in [GatewayLocale::Ja, GatewayLocale::En] {
        ui.state.locale = locale;
        ui.rebuild();
        assert!(
            page_label_contains(&ui, "hub-jp.example"),
            "{locale:?}: host must stay verbatim"
        );
        assert!(
            page_label_contains(&ui, mixed_user),
            "{locale:?}: mixed username must stay verbatim"
        );
        assert!(
            !page_label_contains(&ui, secret_pw),
            "{locale:?}: secret password must never be rendered in plaintext or translated"
        );
    }
}

#[test]
fn fallback_and_tier2_shaping_prevent_missing_glyphs_and_dropped_buttons_across_viewports() {
    // 1. Untranslated / empty entries always fall back to a non-empty string.
    assert_eq!(
        gateway_i18n::translate_or_fallback(GatewayLocale::Ja, "", "Fallback EN"),
        "Fallback EN"
    );
    assert_eq!(
        gateway_i18n::translate_or_fallback(GatewayLocale::En, "フォールバック JA", "   "),
        "フォールバック JA"
    );
    assert_eq!(
        gateway_i18n::translate_or_fallback(GatewayLocale::En, "", ""),
        "-"
    );

    // 2. All primary controls remain present, in-bounds, and hit == paint in both JA and EN.
    for (w, h) in VIEWPORT_MATRIX {
        for locale in [GatewayLocale::Ja, GatewayLocale::En] {
            let mut ui = welcome_ui(w, h);
            ui.state.locale = locale;
            ui.rebuild();
            assert_overlay_hits_match_paint(&ui, &format!("welcome-{locale:?}-{w}x{h}"));
            for id in [WidgetId::WelcomeStart, WidgetId::WelcomeOtherServer] {
                let Some(r) = page_hit_rect(&ui, id) else {
                    panic!("{w}x{h} {locale:?}: missing Welcome button {id:?}");
                };
                assert!(
                    rect_in_bounds(r, w, h),
                    "{w}x{h} {locale:?}: {id:?} out of bounds: {r:?}"
                );
            }
            for id in [
                WidgetId::Step1LocaleToggle,
                WidgetId::GatewayPrefsOpen,
                WidgetId::TabExit,
            ] {
                let Some(r) = chrome_hit_rect(&ui, id) else {
                    panic!("{w}x{h} {locale:?}: missing utility button {id:?}");
                };
                assert!(
                    rect_in_bounds(r, w, h),
                    "{w}x{h} {locale:?}: utility {id:?} out of bounds: {r:?}"
                );
            }

            // Step1 picker (via Welcome -> Other server so Back is also rendered)
            let Some(other_r) = page_hit_rect(&ui, WidgetId::WelcomeOtherServer) else {
                panic!("{w}x{h} {locale:?}: missing WelcomeOtherServer");
            };
            let _ = ui.on_click(other_r.x + 2.0, other_r.y + 2.0);
            ui.rebuild();
            assert_overlay_hits_match_paint(&ui, &format!("step1-{locale:?}-{w}x{h}"));
            for id in [WidgetId::Step1Back, WidgetId::OperatorOfficial] {
                let Some(r) = page_hit_rect(&ui, id) else {
                    panic!("{w}x{h} {locale:?}: missing Step1 button {id:?}");
                };
                assert!(rect_in_bounds(r, w, h));
            }

            // Auth (Login + Register status localization)
            ui.state.connection.shell = OnboardingShell::Step2Auth;
            ui.state.connection.home_mode = HomeMode::Register;
            ui.state.connection.home_status = "Create an account (* required)".into();
            ui.rebuild();
            assert_overlay_hits_match_paint(&ui, &format!("auth-{locale:?}-{w}x{h}"));
            if locale == GatewayLocale::Ja {
                assert!(page_label_contains(&ui, "アカウントを作成（* 必須）"));
            }
            for id in [WidgetId::HomeModeLogin, WidgetId::HomeModeRegister] {
                let Some(r) = page_hit_rect(&ui, id) else {
                    panic!("{w}x{h} {locale:?}: missing auth tab {id:?}");
                };
                assert!(rect_in_bounds(r, w, h));
            }

            // Display prefs overlay
            ui.state.gateway_prefs_open = true;
            ui.rebuild();
            assert_overlay_hits_match_paint(&ui, &format!("prefs-{locale:?}-{w}x{h}"));
            let Some(close_r) = page_hit_rect(&ui, WidgetId::GatewayPrefsClose) else {
                panic!("{w}x{h} {locale:?}: missing GatewayPrefsClose");
            };
            assert!(rect_in_bounds(close_r, w, h));
            ui.state.gateway_prefs_open = false;

            // ToS re-consent
            let mut prompt = TosPrompt::pending();
            prompt.show_info(
                TosInfo {
                    tos_version: "2026-12-v2".into(),
                    tos_url: "https://frick.example/tos".into(),
                },
                "",
            );
            ui.state.connection.shell = OnboardingShell::Dash;
            ui.state.connection.home_logged_in_as = Some("田中_Alice".into());
            ui.state.room.tos_reconsent = Some(prompt);
            ui.rebuild();
            assert_overlay_hits_match_paint(&ui, &format!("tos-{locale:?}-{w}x{h}"));
            for id in [WidgetId::TosReconsentAgree, WidgetId::TosReconsentClose] {
                let Some(r) = page_hit_rect(&ui, id) else {
                    panic!("{w}x{h} {locale:?}: missing ToS button {id:?}");
                };
                assert!(rect_in_bounds(r, w, h));
            }
        }
    }

    // 3. Tier-2 CJK atlas shapes JA, EN, mixed names, hints, and warnings with zero omitted glyphs.
    let mut atlas = alchemy_ui_text::Tier2Atlas::new();
    atlas.begin_frame();
    let samples = [
        gateway_i18n::welcome_tagline(GatewayLocale::Ja),
        gateway_i18n::welcome_garden_hint(GatewayLocale::Ja),
        gateway_i18n::welcome_garden_note(GatewayLocale::Ja),
        gateway_i18n::step1_title(GatewayLocale::Ja),
        gateway_i18n::step1_advanced_toggle(GatewayLocale::Ja, true),
        gateway_i18n::auth_field_birthday(GatewayLocale::Ja),
        gateway_i18n::auth_tos_agree(GatewayLocale::Ja, true),
        gateway_i18n::auth_submit_label(GatewayLocale::Ja, true, HomeMode::Register),
        gateway_i18n::tos_title(GatewayLocale::Ja),
        gateway_i18n::tos_explanation(GatewayLocale::Ja),
        gateway_i18n::tos_close_label(GatewayLocale::Ja),
        gateway_i18n::prefs_title(GatewayLocale::Ja),
        gateway_i18n::prefs_subtitle(GatewayLocale::Ja),
        gateway_i18n::cleartext_remote_warning(GatewayLocale::Ja),
        gateway_i18n::operator_mismatch_label(GatewayLocale::Ja),
        gateway_i18n::affiliation_unconfirmed_label(GatewayLocale::Ja),
        gateway_i18n::localize_known_status(GatewayLocale::Ja, "Create an account (* required)"),
        gateway_i18n::welcome_tagline(GatewayLocale::En),
        gateway_i18n::welcome_garden_hint(GatewayLocale::En),
        gateway_i18n::welcome_garden_note(GatewayLocale::En),
        "田中 Alice · 東京 Lab Studio · https://hub-jp.example",
        gateway_i18n::translate_or_fallback(GatewayLocale::Ja, "", "Fallback EN"),
    ];
    for sample in samples {
        let laid_out = atlas.layout_glyphs(sample, 0.0, 0.0, 16.0);
        assert!(
            !laid_out.omitted_glyphs,
            "Tier2Atlas must not omit glyphs for {sample:?}"
        );
        assert!(
            !laid_out.quads.is_empty(),
            "Tier2Atlas must emit visible quads for {sample:?}"
        );
    }
}
