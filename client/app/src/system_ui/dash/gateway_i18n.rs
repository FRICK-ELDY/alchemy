//! Gateway onboarding JA/EN string catalog and fallback contract (s-988).
//!
//! Guarantees:
//! - Resolves JA/EN UI copy for Welcome, connection picker, authentication, ToS re-consent,
//!   pre-auth display preferences, connection/affiliation warnings, and garden interaction hints.
//! - Never translates proper nouns or identifiers (usernames, operator display names, handles,
//!   URLs, hosts, operator IDs, or ToS versions) — callers pass them as opaque values.
//! - Never accepts, translates, or logs secret fields (passwords or confirmation inputs).
//! - Falls back deterministically to the non-empty sibling string (or a fixed non-empty sentinel)
//!   when a translation entry is empty so no control ever loses its label.
//!
//! Non-guarantees:
//! - Full-application i18n (Inspector, Room, Inventory, or post-auth Settings categories).
//! - External translation file loading or additional crate dependencies.

use super::HomeMode;
use crate::api::auth::{AffiliationBadge, AffiliationState};
use crate::api::operator::CHECKING_SIGN_IN_STATUS;
use crate::api::tos_gate::TosPhase;
use crate::prefs::operator::GatewayLocale;

/// Select the localized copy for `locale`, falling back to the sibling language when empty.
#[inline]
pub(crate) fn translate_or_fallback(
    locale: GatewayLocale,
    ja: &'static str,
    en: &'static str,
) -> &'static str {
    let primary = match locale {
        GatewayLocale::Ja => ja,
        GatewayLocale::En => en,
    };
    if !primary.trim().is_empty() {
        return primary;
    }
    let fallback = match locale {
        GatewayLocale::Ja => en,
        GatewayLocale::En => ja,
    };
    if !fallback.trim().is_empty() {
        fallback
    } else {
        "-"
    }
}

/// Convenience wrapper for static JA/EN string pairs.
#[inline]
fn tr(locale: GatewayLocale, ja: &'static str, en: &'static str) -> &'static str {
    translate_or_fallback(locale, ja, en)
}

// ── Welcome & Utility Chrome ──────────────────────────────────────────────────

pub(crate) fn welcome_tagline(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "想像を、みんなの世界に。",
        "Turn imagination into shared worlds.",
    )
}

pub(crate) fn welcome_start(locale: GatewayLocale) -> &'static str {
    tr(locale, "はじめる", "Get started")
}

pub(crate) fn welcome_other_server(locale: GatewayLocale) -> &'static str {
    tr(locale, "別のサーバーに接続", "Connect to another server")
}

pub(crate) fn welcome_target_line(locale: GatewayLocale, name: &str, host: &str) -> String {
    let prefix = tr(locale, "接続先", "Server");
    format!("{prefix}: {name} · {host}")
}

/// Concise client-local garden interaction hint shown on Welcome (s-988).
pub(crate) fn welcome_garden_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "結晶を台座に置いてみよう",
        "Place the crystal on the pedestal",
    )
}

/// Secondary local-only note paired with [`welcome_garden_hint`] so both lines fit narrow cards.
pub(crate) fn welcome_garden_note(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "端末内のお試し・保存なし",
        "Local preview only · not saved",
    )
}

pub(crate) fn utility_display_prefs(locale: GatewayLocale) -> &'static str {
    tr(locale, "表示設定", "Display")
}

pub(crate) fn utility_exit(locale: GatewayLocale) -> &'static str {
    tr(locale, "終了", "Exit")
}

// ── Step1 Connection Picker & Federation ──────────────────────────────────────

pub(crate) fn step1_stepper_labels(locale: GatewayLocale) -> [&'static str; 3] {
    [
        tr(locale, "1 接続先", "1 Server"),
        tr(locale, "2 サインイン", "2 Sign in"),
        tr(locale, "3 ホーム", "3 Home"),
    ]
}

pub(crate) fn step1_title(locale: GatewayLocale) -> &'static str {
    tr(locale, "接続先を選択", "Choose where to connect")
}

pub(crate) fn step1_back(locale: GatewayLocale) -> &'static str {
    tr(locale, "戻る", "Back")
}

pub(crate) fn step1_default_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "設定からいつでも変更できます。",
        "You can change this later in Settings.",
    )
}

pub(crate) fn step1_section_connections(locale: GatewayLocale) -> &'static str {
    tr(locale, "接続先", "Connections")
}

pub(crate) fn step1_section_recent(locale: GatewayLocale) -> &'static str {
    tr(locale, "最近の接続先", "Recent")
}

pub(crate) fn step1_connect(locale: GatewayLocale) -> &'static str {
    tr(locale, "接続", "Connect")
}

pub(crate) fn step1_delete(locale: GatewayLocale) -> &'static str {
    tr(locale, "削除", "Delete")
}

pub(crate) fn step1_direct_title(locale: GatewayLocale) -> &'static str {
    tr(locale, "直接接続", "Direct connect")
}

pub(crate) fn step1_direct_toggle(locale: GatewayLocale, open: bool) -> &'static str {
    if open {
        tr(locale, "閉じる", "Hide")
    } else {
        tr(locale, "アドレスを入力", "Enter address")
    }
}

pub(crate) fn step1_advanced_toggle(locale: GatewayLocale, open: bool) -> &'static str {
    if open {
        tr(locale, "詳細を閉じる", "Advanced (hide)")
    } else {
        tr(locale, "詳細設定", "Advanced")
    }
}

pub(crate) fn federation_kicker(locale: GatewayLocale) -> &'static str {
    tr(locale, "連合サーバーを探す", "Browse federation")
}

pub(crate) fn federation_heading(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "連合ディレクトリ（準備中）",
        "Federation directory (Coming soon)",
    )
}

pub(crate) fn federation_body(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "掲載済みの連合ハブはまだありません（準備中）。",
        "No federation hubs listed yet. Coming soon.",
    )
}

// ── Warnings & Affiliation ────────────────────────────────────────────────────

pub(crate) fn cleartext_remote_warning(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "暗号化されていないリモート接続です。確認のためもう一度押してください。",
        "Unencrypted link to a remote host. Press again to confirm.",
    )
}

pub(crate) fn operator_mismatch_label(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        AffiliationState::MISMATCH_LABEL,
        "Operator ID mismatch - automatic retry halted",
    )
}

pub(crate) fn operator_mismatch_reset(locale: GatewayLocale) -> &'static str {
    tr(locale, "確認してリセット", "Confirm & reset")
}

pub(crate) fn operator_mismatch_reset_sign_out(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "確認してリセット（サインアウト）",
        "Confirm & reset (sign out)",
    )
}

pub(crate) fn affiliation_unconfirmed_label(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        AffiliationState::UNCONFIRMED_LABEL,
        "Affiliation unconfirmed",
    )
}

pub(crate) fn affiliation_badge_label(
    locale: GatewayLocale,
    badge: AffiliationBadge,
) -> &'static str {
    match badge {
        AffiliationBadge::Lab => tr(locale, "ラボ", "Lab"),
        AffiliationBadge::SelfDeclared => tr(locale, "自己申告", "Self-declared"),
    }
}

pub(crate) fn affiliation_confirmed_line(
    locale: GatewayLocale,
    operator_display_name: &str,
    badge: AffiliationBadge,
) -> String {
    let prefix = tr(locale, "所属", "Affiliation");
    format!(
        "{prefix}: {operator_display_name} ({})",
        affiliation_badge_label(locale, badge)
    )
}

pub(crate) fn affiliation_endpoint_line(locale: GatewayLocale, endpoint: &str) -> String {
    let prefix = tr(locale, "接続先", "Endpoint");
    format!("{prefix}: {endpoint}")
}

pub(crate) fn affiliation_endpoint_with_observed(
    locale: GatewayLocale,
    endpoint: &str,
    observed_display_name: &str,
    observed_handle_domain: &str,
) -> String {
    let prefix = tr(locale, "接続先", "Endpoint");
    match (observed_display_name.trim(), observed_handle_domain.trim()) {
        ("", "") => format!("{prefix}: {endpoint}"),
        (name, "") => format!("{prefix}: {endpoint} ({name})"),
        ("", dom) => format!("{prefix}: {endpoint} ({dom})"),
        (name, dom) => format!("{prefix}: {endpoint} ({name} / {dom})"),
    }
}

pub(crate) fn affiliation_expected_line(locale: GatewayLocale, expected_id: &str) -> String {
    let prefix = tr(locale, "期待", "Expected");
    format!("{prefix}: {expected_id}")
}

pub(crate) fn affiliation_observed_line(locale: GatewayLocale, observed_id: &str) -> String {
    let prefix = tr(locale, "実測", "Observed");
    format!("{prefix}: {observed_id}")
}

pub(crate) fn affiliation_id_pair_line(
    locale: GatewayLocale,
    expected_id: &str,
    observed_id: &str,
) -> String {
    let exp = tr(locale, "期待 ID", "Expected ID");
    let obs = tr(locale, "実測 ID", "Observed ID");
    format!("{exp}: {expected_id} / {obs}: {observed_id}")
}

// ── Authentication & ToS ──────────────────────────────────────────────────────

pub(crate) fn auth_title(locale: GatewayLocale, mode: HomeMode) -> &'static str {
    match mode {
        HomeMode::Login => tr(locale, "サインイン", "Sign in"),
        HomeMode::Register => tr(locale, "アカウント作成", "Create account"),
    }
}

pub(crate) fn auth_change_server(locale: GatewayLocale) -> &'static str {
    tr(locale, "接続先を変更", "Change server")
}

pub(crate) fn auth_server_line(locale: GatewayLocale, display_name: &str) -> String {
    let prefix = tr(locale, "接続先", "Server");
    format!("{prefix}: {display_name}")
}

pub(crate) fn auth_tab_login(locale: GatewayLocale) -> &'static str {
    tr(locale, "ログイン", "Login")
}

pub(crate) fn auth_tab_register(locale: GatewayLocale) -> &'static str {
    tr(locale, "新規登録", "Register")
}

/// Localize known default onboarding status strings while passing dynamic server/user messages
/// through untouched.
pub(crate) fn localize_known_status(locale: GatewayLocale, raw: &str) -> &str {
    if !matches!(locale, GatewayLocale::Ja) {
        return raw;
    }
    match raw.trim() {
        "Sign in to create or join a world" => "サインインしてワールドを作成または参加",
        "Sign in or register to unlock rooms" => "サインインまたは新規登録してください",
        "Sign in to continue" => "サインインして続行",
        "Sign in or create an account" => "サインインまたは新規登録",
        "Create an account (* required)" => "アカウントを作成（* 必須）",
        "Choose where to connect" => "接続先を選択してください",
        "Signed out — choose where to connect" => "サインアウトしました — 接続先を選択",
        "Operator binding reset - confirm endpoint and sign in again" => {
            "運営の紐づけをリセットしました — 接続先を確認して再サインイン"
        }
        s if s == CHECKING_SIGN_IN_STATUS => "サインインを確認中...",
        _ => raw,
    }
}

pub(crate) fn auth_field_identifier(locale: GatewayLocale) -> &'static str {
    tr(locale, "ユーザー名またはメール", "Username or email")
}

pub(crate) fn auth_field_password(locale: GatewayLocale, required: bool) -> &'static str {
    if required {
        tr(locale, "パスワード *", "Password *")
    } else {
        tr(locale, "パスワード", "Password")
    }
}

pub(crate) fn auth_field_username(locale: GatewayLocale) -> &'static str {
    tr(locale, "ユーザー名 *", "Username *")
}

pub(crate) fn auth_field_email(locale: GatewayLocale) -> &'static str {
    tr(locale, "メールアドレス *", "Email *")
}

pub(crate) fn auth_field_password_confirm(locale: GatewayLocale) -> &'static str {
    tr(locale, "パスワード（確認） *", "Confirm password *")
}

pub(crate) fn auth_field_birthday(locale: GatewayLocale) -> &'static str {
    tr(locale, "生年月日 * (YYYY-MM-DD)", "Birthday * (YYYY-MM-DD)")
}

pub(crate) fn auth_remember_me(locale: GatewayLocale, checked: bool) -> &'static str {
    if checked {
        tr(locale, "[x] サインイン状態を保持", "[x] Remember me")
    } else {
        tr(locale, "[ ] サインイン状態を保持", "[ ] Remember me")
    }
}

pub(crate) fn auth_tos_agree(locale: GatewayLocale, checked: bool) -> &'static str {
    if checked {
        tr(
            locale,
            "[x] 利用規約に同意する",
            "[x] I agree to the Terms of Service",
        )
    } else {
        tr(
            locale,
            "[ ] 利用規約に同意する",
            "[ ] I agree to the Terms of Service",
        )
    }
}

pub(crate) fn auth_submit_label(
    locale: GatewayLocale,
    step2: bool,
    mode: HomeMode,
) -> &'static str {
    if step2 {
        match mode {
            HomeMode::Login => tr(locale, "はじめる", "Start"),
            HomeMode::Register => tr(locale, "登録してはじめる", "Create & Start"),
        }
    } else {
        match mode {
            HomeMode::Login => tr(locale, "サインイン", "Sign in"),
            HomeMode::Register => tr(locale, "アカウント作成", "Create account"),
        }
    }
}

pub(crate) fn auth_keyboard_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "Tab: 移動  Space/Enter: 選択",
        "Tab: move  Space/Enter: select",
    )
}

pub(crate) fn tos_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "利用規約が更新されました",
        "Terms of Service updated",
    )
}

pub(crate) fn tos_version_line(locale: GatewayLocale, version: &str) -> String {
    let prefix = tr(locale, "バージョン", "Version");
    format!("{prefix}: {version}")
}

pub(crate) fn tos_url_line(locale: GatewayLocale, url: &str) -> String {
    let prefix = tr(locale, "規約URL", "Read");
    format!("{prefix}: {url}")
}

pub(crate) fn tos_explanation(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "同意すると上記のバージョンへの同意のみ記録されます。その後もう一度入室してください。",
        "Agreeing records consent to the version shown above only. Then join the room again.",
    )
}

pub(crate) fn tos_agree_label(locale: GatewayLocale, phase: TosPhase) -> &'static str {
    match phase {
        TosPhase::Ready => tr(locale, "同意する", "I agree"),
        TosPhase::Accepting => tr(locale, "送信中...", "Sending..."),
        TosPhase::Pending | TosPhase::Loading => tr(locale, "読み込み中...", "Loading..."),
        TosPhase::Failed => tr(locale, "利用不可", "Unavailable"),
    }
}

pub(crate) fn tos_close_label(locale: GatewayLocale) -> &'static str {
    tr(locale, "今はしない", "Not now")
}

// ── Pre-auth Display Preferences Panel ────────────────────────────────────────

pub(crate) fn prefs_title(locale: GatewayLocale) -> &'static str {
    tr(locale, "表示設定", "Display preferences")
}

pub(crate) fn prefs_subtitle(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "端末に保存され、通信や接続先は変更しません。",
        "Saved locally. Does not send data or change your server.",
    )
}

pub(crate) fn prefs_reduced_motion(locale: GatewayLocale, on: bool) -> &'static str {
    if on {
        tr(locale, "動きを減らす: ON", "Reduce motion: ON")
    } else {
        tr(locale, "動きを減らす: OFF", "Reduce motion: OFF")
    }
}

pub(crate) fn prefs_lightweight_display(locale: GatewayLocale, on: bool) -> &'static str {
    if on {
        tr(locale, "軽量表示: ON", "Lightweight display: ON")
    } else {
        tr(locale, "軽量表示: OFF", "Lightweight display: OFF")
    }
}

pub(crate) fn prefs_close(locale: GatewayLocale) -> &'static str {
    tr(locale, "閉じる", "Close")
}
