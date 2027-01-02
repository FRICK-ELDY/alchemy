//! Desktop authentication actions: login, register, logout, age-tier sync, and session prefs.
//!
//! Guarantees: runs login/register/logout HTTP on the auth worker, bumps auth epoch on logout
//! before closing Zenoh/stopping local host, syncs viewer age tier fail-closed (minor default),
//! and persists or clears remember-me vault keys outside prefs locks.
//! Non-guarantees: room join / host lifecycle (see `enter_join` / `worlds_host`).

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::api::auth;
use crate::prefs;
use crate::prefs::operator::{endpoints_for, OperatorKind};
use crate::scene::SharedState;
use crate::system_ui::SystemUi;

use super::session_tick::clear_worlds_session_shell;
use super::worlds_catalog::clear_worlds_catalog;
use crate::surface::desktop::job::{arm_auth_job, spawn_auth_http, AuthJobOutcome};
use crate::surface::desktop::support::publish_inventory_mirror_from_ui;

/// Clear all operator/session-scoped RAM caches in `SystemUi` and `SharedState` (s-965).
///
/// Guarantees: after logout, operator switch (A→B→A), or mismatch reset, no own profile,
/// Worlds catalog, Inventory list, room selection, age-tier / permission cache, ToS prompt,
/// or RAM voice/block/friend state leaks into the next operator connection.
pub(in crate::surface::desktop) fn clear_operator_runtime_caches(
    ui: &mut SystemUi,
    shared: &SharedState,
) {
    clear_worlds_session_shell(ui);
    clear_worlds_catalog(ui, shared);
    ui.state.inventory_nodes.clear();
    ui.state.inventory_selected = None;
    ui.state.inventory_vcs.clear();
    ui.state.scene_meshes.clear();
    ui.state.scene_selected.clear();
    ui.state.inventory_status.clear();
    publish_inventory_mirror_from_ui(ui, shared);
    ui.state.room.viewer_age_tier = crate::prefs::content_rating::AgeTier::default();
    ui.state.room.home_content_rating = crate::prefs::content_rating::ContentRating::AllAges;
    ui.state.room.home_room_id.clear();
    ui.state.room.home_session_name.clear();
    ui.state.room.tos_reconsent = None;
    ui.state.room.home_create_open = false;
    ui.state.room.home_resume_room = None;
    ui.state.connection.home_logged_in_as = None;
    ui.state.connection.home_affiliation = auth::AffiliationState::Pending;
    ui.state.connection.connection_status.clear();
    ui.state.connection.home_password.clear();
    ui.state.connection.home_password_confirm.clear();
    shared.voice.on_sign_out();
    shared.avatar_wear.clear_account_state();
}

/// x0148 / s-965: refresh the UI-visible age tier from the current access token (fail-closed → minor)
/// and reset the create-rating selection to `all_ages`. Call after Login / Register / boot, so
/// a previous account's selection never carries over. Operator-scoped persistent voice blocks are
/// applied later by `affiliation_fetch` only after `/me` confirms a matching `operator_id`.
pub(in crate::surface::desktop) fn sync_viewer_age_tier(ui: &mut SystemUi, shared: &SharedState) {
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let tier = access
        .as_deref()
        .map(crate::api::jwt_sub::age_tier_unverified)
        .unwrap_or_default();
    ui.state.room.home_content_rating = crate::prefs::content_rating::ContentRating::AllAges;
    ui.state.apply_viewer_age_tier(tier);
    // Drop any previous session's RAM voice policy before latching the new session's tier.
    shared.voice.on_sign_out();
    shared.voice.control.set_viewer_tier(tier.into());
}

pub(super) fn persist_session_prefs(ui: &SystemUi, shared: &SharedState, username: &str) {
    let operator = ui.state.connection.operator;
    let custom_host = ui.state.connection.custom_host.clone();
    let custom_manual = ui.state.connection.custom_endpoints_manual;
    let custom_ep = ui.state.custom_endpoints();
    let remember_me = ui.state.connection.home_remember_me;
    let refresh = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.refresh_token.clone());
    let username = username.to_string();
    let vault = crate::api::refresh_vault::OsRefreshVault;
    let resolved_ep = endpoints_for(
        operator,
        &custom_host,
        operator == OperatorKind::Custom && custom_manual,
        &custom_ep,
    );
    let expected_op = prefs::operator::load()
        .expected_operator_id_for_auth_url(&resolved_ep.auth_url)
        .map(str::to_string);
    let apply_endpoints = |prefs: &mut prefs::operator::OnboardingPrefs| {
        prefs.operator_chosen = true;
        prefs.operator = operator;
        prefs.custom_host = custom_host.clone();
        // Individual mode is Custom-only; Official must not leave the flag set (x0127).
        prefs.custom_endpoints_manual = operator == OperatorKind::Custom && custom_manual;
        prefs.apply_endpoints(&resolved_ep);
        prefs.sync_active_confirmed_operator_from_history(&resolved_ep.auth_url);
    };
    if remember_me {
        match refresh.as_deref() {
            Some(rt) if !rt.is_empty() => {
                // Vault I/O outside prefs lock; disk RMW afterward.
                let _ = prefs::operator::persist_remember_me_for_binding(
                    &resolved_ep.auth_url,
                    expected_op.as_deref(),
                    &username,
                    rt,
                    &vault,
                    apply_endpoints,
                );
            }
            _ => {
                let key = prefs::operator::update_prefs(|prefs| {
                    apply_endpoints(prefs);
                    let key = prefs::operator::clear_remember_me_fields(prefs);
                    prefs.username = Some(username.clone());
                    key
                });
                prefs::operator::delete_refresh_vault_key(key, &vault);
            }
        }
    } else {
        let key = prefs::operator::update_prefs(|prefs| {
            apply_endpoints(prefs);
            let key = prefs::operator::clear_remember_me_fields(prefs);
            prefs.username = Some(username.clone());
            key
        });
        prefs::operator::delete_refresh_vault_key(key, &vault);
    }
}

/// User-visible Login failure text (#503). 401 gets a recovery hint instead of the raw URL.
///
/// The auth server has `/forgot-password` + `/reset-password`, but the client has no UI for
/// them yet, so the hint must not promise an in-app reset. Kept short: the status line is one
/// clipped row.
pub(super) fn login_failure_message(err: &anyhow::Error) -> String {
    if auth::is_http_status(err, 401) {
        "wrong username/email or password (no in-app reset yet)".to_string()
    } else {
        format!("{err:#}")
    }
}

/// Dash Sign in: `auth::login` on the auth worker (no auto-join).
pub(in crate::surface::desktop) fn auth_login(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &super::session_worker::SessionAsync,
) {
    if session.busy_for_new_session_op() {
        ui.state.connection.home_status = "Signing out…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        ui.state.connection.home_status = "Auth busy…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let identifier = ui.state.connection.home_identifier.clone();
    let password = ui.state.connection.home_password.clone();
    let remember = ui.state.connection.home_remember_me;
    let auth_url = shared.get_auth_url();
    let shared_job = Arc::clone(shared);
    // `arm_auth_job` invalidates any in-flight pre-connect probe; clear its busy phase so
    // `Checking` / `Retrying` cannot stay stuck if manual login fails (s-993).
    ui.state.connection.connection_status.cancel_in_flight();
    ui.state.connection.home_status = "Signing in…".into();
    ui.mark_dash_form_dirty();
    ui.rebuild();
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        match auth::login(&auth_url, &identifier, &password, remember) {
            Ok(session) => {
                if !shared_job.auth_work_is_current(epoch) {
                    return;
                }
                let username = session.user.username.clone();
                let applied_access = session.access_token.clone();
                // Clone push payload under lock, then release before IPC retry (x009f).
                let push = {
                    let Ok(mut gate) = shared_job.auth.lock() else {
                        return;
                    };
                    if !shared_job.auth_work_is_current(epoch) {
                        return;
                    }
                    gate.apply_auth_session(session);
                    shared_job.avatar_wear.clear_account_state();
                    gate.access_token
                        .clone()
                        .zip(gate.access_expires_in_remaining())
                };
                // Guest Leave/Logout keep supervised host — re-login must refresh child JWT.
                if let Some((tok, exp)) = push {
                    shared_job
                        .host_supervisor
                        .push_access_token_retry(&tok, exp);
                }
                if !shared_job.auth_work_is_current(epoch) {
                    if let Ok(mut gate) = shared_job.auth.lock() {
                        if gate.access_token.as_deref() == Some(applied_access.as_str()) {
                            gate.clear_session();
                        }
                    }
                    return;
                }
                let _ = tx.send(AuthJobOutcome::LoginOk { username });
            }
            Err(err) => {
                if shared_job.auth_work_is_current(epoch) {
                    log::debug!("login failed (raw): {err:#}");
                    let _ = tx.send(AuthJobOutcome::LoginFailed(login_failure_message(&err)));
                }
            }
        }
    });
}

/// Dash Create account: `auth::register` on the auth worker (ToS gate first).
pub(in crate::surface::desktop) fn auth_register(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &super::session_worker::SessionAsync,
) {
    if session.busy_for_new_session_op() {
        ui.state.connection.home_status = "Signing out…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        ui.state.connection.home_status = "Auth busy…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let username = ui.state.connection.home_username.clone();
    let email = ui.state.connection.home_email.clone();
    let password = ui.state.connection.home_password.clone();
    let birthday = ui.state.connection.home_birthday.clone();
    let remember = ui.state.connection.home_remember_me;
    let tos_agreed = ui.state.connection.home_tos_agreed;
    // Required fields before ToS so empty forms surface field hints first (#527 review).
    // PasswordConfirm mismatch is gated earlier in `home_submit_action` (per-surface confirm).
    if let Some((field, msg)) = register_client_gate(&username, &email, &password, &birthday) {
        ui.state.set_home_field_error(field, msg.clone());
        ui.state.connection.home_status = msg;
        let prev_focus = ui.state.connection.home_focus;
        ui.state.focus_home_field(field);
        if field.is_secret() {
            ui.maybe_enter_secret_focus(prev_focus);
        }
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    if !tos_agreed {
        ui.state.clear_home_field_error();
        ui.state.connection.home_status = "Agree to the Terms of Service to register".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    ui.state.clear_home_field_error();
    let auth_url = shared.get_auth_url();
    let shared_job = Arc::clone(shared);
    // `arm_auth_job` invalidates any in-flight pre-connect probe; clear its busy phase so
    // `Checking` / `Retrying` cannot stay stuck if manual register fails (s-993).
    ui.state.connection.connection_status.cancel_in_flight();
    ui.state.connection.home_status = "Creating account…".into();
    ui.mark_dash_form_dirty();
    ui.rebuild();
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        match auth::register(
            &auth_url, &username, &email, &password, &birthday, tos_agreed, remember,
        ) {
            Ok(session) => {
                if !shared_job.auth_work_is_current(epoch) {
                    return;
                }
                let username = session.user.username.clone();
                let email_verified = session.user.email_verified;
                let applied_access = session.access_token.clone();
                // Clone push payload under lock, then release before IPC retry (x009f).
                let push = {
                    let Ok(mut gate) = shared_job.auth.lock() else {
                        return;
                    };
                    if !shared_job.auth_work_is_current(epoch) {
                        return;
                    }
                    gate.apply_auth_session(session);
                    shared_job.avatar_wear.clear_account_state();
                    gate.access_token
                        .clone()
                        .zip(gate.access_expires_in_remaining())
                };
                // Guest Leave/Logout keep supervised host — register must refresh child JWT.
                if let Some((tok, exp)) = push {
                    shared_job
                        .host_supervisor
                        .push_access_token_retry(&tok, exp);
                }
                if !shared_job.auth_work_is_current(epoch) {
                    if let Ok(mut gate) = shared_job.auth.lock() {
                        if gate.access_token.as_deref() == Some(applied_access.as_str()) {
                            gate.clear_session();
                        }
                    }
                    return;
                }
                let _ = tx.send(AuthJobOutcome::RegisterOk {
                    username,
                    email_verified,
                });
            }
            Err(err) => {
                if shared_job.auth_work_is_current(epoch) {
                    let (message, field_key) = register_failure_parts(&err);
                    let _ = tx.send(AuthJobOutcome::RegisterFailed { message, field_key });
                }
            }
        }
    });
}

/// Local required-field gate before the auth HTTP call (#527).
///
/// Empty Username/Email/Password/Birthday only. Confirm mismatch lives in
/// `SystemUi::home_submit_action` (per-surface confirm must not run on Desktop after XR hand-off).
pub(super) fn register_client_gate(
    username: &str,
    email: &str,
    password: &str,
    birthday: &str,
) -> Option<(crate::system_ui::HomeField, String)> {
    use crate::system_ui::HomeField;
    if username.trim().is_empty() {
        return Some((HomeField::Username, "Username is required".into()));
    }
    if email.trim().is_empty() {
        return Some((HomeField::Email, "Email is required".into()));
    }
    if password.is_empty() {
        return Some((HomeField::Password, "Password is required".into()));
    }
    if birthday.trim().is_empty() {
        return Some((
            HomeField::Birthday,
            "Birthday is required (YYYY-MM-DD)".into(),
        ));
    }
    None
}

/// Prefer [`auth::AuthHttpError`] message + first field key; else full chain (`{#}`) (#527).
fn register_failure_parts(err: &anyhow::Error) -> (String, Option<String>) {
    if let Some(http) = err.downcast_ref::<auth::AuthHttpError>() {
        (
            http.message.clone(),
            http.field_keys.iter().find_map(|k| {
                home_field_from_wire(k)?;
                Some(k.clone())
            }),
        )
    } else {
        (format!("{err:#}"), None)
    }
}

fn home_field_from_wire(key: &str) -> Option<crate::system_ui::HomeField> {
    use crate::system_ui::HomeField;
    match key {
        "email" => Some(HomeField::Email),
        "username" => Some(HomeField::Username),
        "password" => Some(HomeField::Password),
        "birthday" => Some(HomeField::Birthday),
        _ => None,
    }
}

/// Focus / annotate from wire field key when present; else first message segment (#527).
pub(super) fn apply_register_field_error(
    ui: &mut SystemUi,
    message: &str,
    field_key: Option<&str>,
) {
    let hint = message
        .split(';')
        .next()
        .unwrap_or(message)
        .trim()
        .to_string();
    let field = field_key.and_then(home_field_from_wire).or_else(|| {
        let lower = hint.to_ascii_lowercase();
        if lower.starts_with("email") {
            Some(crate::system_ui::HomeField::Email)
        } else if lower.starts_with("username") {
            Some(crate::system_ui::HomeField::Username)
        } else if lower.starts_with("password") {
            Some(crate::system_ui::HomeField::Password)
        } else if lower.starts_with("birthday") {
            Some(crate::system_ui::HomeField::Birthday)
        } else {
            None
        }
    });
    if let Some(field) = field {
        ui.state.set_home_field_error(field, hint);
        let prev_focus = ui.state.connection.home_focus;
        ui.state.focus_home_field(field);
        if field.is_secret() {
            ui.maybe_enter_secret_focus(prev_focus);
        }
    } else {
        ui.state.clear_home_field_error();
    }
}
