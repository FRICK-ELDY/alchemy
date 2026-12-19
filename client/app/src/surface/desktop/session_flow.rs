//! Desktop auth / session / Worlds / host orchestration (x002e / x0080 / x00a1).
//!
//! Guarantees: Sign in / Register / Logout, Start / Join, Worlds Join · Host · Rescue ·
//! Takeover · Leave · Rejoin, the deferred room-bus bind (one painted "Binding…" frame
//! before `bind_room_after_join`), the Waiting host-session poll and the per-frame
//! Live / stall shell. HTTP runs on the auth worker (`super::job`); the UI thread only
//! applies outcomes. Leave precedes `set_room_id`; Logout / Leave bump the auth epoch
//! before touching Zenoh.
//! Non-guarantee: host claim / lease / ACL authority stays on world / auth servers; this
//! module only mirrors their results into `SystemUi`.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::api::auth;
use crate::api::world;
use crate::prefs;
use crate::prefs::operator::{endpoints_for, OperatorKind};
use crate::room::install_host_inventory_token;
use crate::scene::SharedState;
use crate::system_ui::{
    DashTab, MainHubTab, OnboardingShell, SystemUi, WorldsPeerRequest, HOST_CONNECTION_LOST_MSG,
};
use crate::{bind_room_after_join, close_zenoh, join_room_with_access, leave_room};

use super::inventory_flow::{
    apply_inventory_job_outcome, shared_has_host_inventory_token, sync_room_save_ui,
};
use super::job::{
    arm_auth_job, discard_auth_job, send_enter_progress, spawn_auth_http, stop_host_if_job_current,
    AuthJobOutcome,
};
use super::support::{
    publish_inventory_mirror_from_ui, publish_worlds_mirror_from_ui, stop_supervised_host,
};
use super::tos_flow;

/// Success UI after a deferred [`bind_room_after_join`] (one frame of enter overlay).
enum PendingBindSuccess {
    StartGuestNotOwner {
        wanted: String,
    },
    Host {
        name: String,
        wanted: String,
    },
    Join {
        ok_status: String,
        ok_log: String,
        can_host_rescue: bool,
        enter_log_detail: String,
    },
}

pub(super) struct PendingRoomBind {
    stop_host_on_fail: bool,
    success: PendingBindSuccess,
}

/// Mut refs for deferred bind scheduling (keeps `handle_ui_action` under clippy arity).
pub(super) struct RoomBindDefer<'a> {
    pub(super) pending: &'a mut Option<PendingRoomBind>,
    pub(super) painted: &'a mut bool,
}

impl RoomBindDefer<'_> {
    pub(super) fn clear(&mut self) {
        *self.pending = None;
        *self.painted = false;
    }
}

/// Non-blocking poll of Auth worker (x002e). Safe to call every frame.
/// Drains `EnterProgress` without clearing the job; finals clear it.
pub(super) fn poll_auth_job(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    room_bind: RoomBindDefer<'_>,
) {
    // x014a: a prompt must not outlive its signed-in user, whatever the auth slot is doing.
    tos_flow::drop_prompt_if_signed_out(ui);
    let Some((epoch, _)) = auth_job.as_ref() else {
        // Idle slot: x014a Terms prompt upkeep (orphan recovery + Terms fetch).
        tos_flow::tick_idle(ui, shared, auth_job);
        return;
    };
    if !shared.auth_work_is_current(*epoch) {
        // Logout / Leave discarded this generation — drop without UI noise.
        *auth_job = None;
        return;
    }
    let epoch = *epoch;
    loop {
        let Some((_, rx)) = auth_job.as_ref() else {
            return;
        };
        let next = match rx.try_recv() {
            Ok(outcome) => Ok(outcome),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(()),
        };
        match next {
            Err(()) => {
                *auth_job = None;
                if ui.state.room.session_enter_active {
                    ui.state.end_session_enter();
                }
                ui.state.connection.home_status = "Auth worker disconnected".into();
                ui.mark_dash_form_dirty();
                ui.rebuild();
                log::warn!("auth worker disconnected before result");
                return;
            }
            Ok(AuthJobOutcome::EnterProgress {
                progress,
                title,
                log,
            }) => {
                if !shared.auth_work_is_current(epoch) {
                    *auth_job = None;
                    return;
                }
                ui.state
                    .apply_session_enter_progress(progress, &title, &log);
                // Mirror folded enter title (not raw job text) so status stays Tier1 (#330).
                if !title.is_empty() {
                    ui.state.mirror_session_enter_title_to_status();
                }
                ui.mark_dash_chrome_dirty();
                ui.rebuild();
                // Keep draining progress / possible final in the same frame.
            }
            Ok(outcome) if outcome.is_inventory_outcome() => {
                if !shared.auth_work_is_current(epoch) {
                    *auth_job = None;
                    return;
                }
                let clear_job = !outcome.is_mid_flight_progress();
                apply_inventory_job_outcome(ui, shared, outcome);
                if clear_job {
                    *auth_job = None;
                    return;
                }
            }
            Ok(outcome) => {
                if !shared.auth_work_is_current(epoch) {
                    *auth_job = None;
                    return;
                }
                let refresh_main_hub = matches!(
                    &outcome,
                    AuthJobOutcome::LoginOk { .. } | AuthJobOutcome::RegisterOk { .. }
                );
                // #434: failed Start/Join lands on hub with a stale worlds_rooms snapshot.
                let refresh_after_enter_attempt = matches!(
                    &outcome,
                    AuthJobOutcome::StartSession { .. } | AuthJobOutcome::JoinRoom { .. }
                );
                let worlds_list_mine = match &outcome {
                    AuthJobOutcome::WorldsList { mine_only, .. } => Some(*mine_only),
                    _ => None,
                };
                *auth_job = None;
                apply_auth_outcome(ui, shared, room_bind, outcome);
                let refresh_hub = refresh_main_hub
                    || (refresh_after_enter_attempt && !ui.state.session_shell_active());
                if refresh_hub {
                    start_worlds_catalog_refresh(ui, shared, auth_job);
                } else if let Some(mine_only) = worlds_list_mine {
                    // Tab switched while GET was in flight — drop mismatched payload (already
                    // ignored in apply) and load the list for the tab now visible.
                    let organizing =
                        ui.state.main_hub_tab == crate::system_ui::MainHubTab::Organizing;
                    if !worlds_list_matches_hub_tab(mine_only, organizing) {
                        start_worlds_catalog_refresh(ui, shared, auth_job);
                    }
                }
                return;
            }
        }
    }
}

fn apply_auth_outcome(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    room_bind: RoomBindDefer<'_>,
    outcome: AuthJobOutcome,
) {
    if outcome.is_mid_flight_progress() || outcome.is_inventory_outcome() {
        // EnterProgress: poll_auth_job. Inventory*: inventory_flow via poll_auth_job.
        return;
    }
    match outcome {
        AuthJobOutcome::EnterProgress { .. }
        | AuthJobOutcome::InventoryTakeOutProgress { .. }
        | AuthJobOutcome::InventoryTakeOutDone { .. } => {}
        AuthJobOutcome::TosInfo(result) => tos_flow::apply_info(ui, result),
        AuthJobOutcome::TosAccepted(result) => tos_flow::apply_accepted(ui, result),
        AuthJobOutcome::LoginOk { username } => {
            ui.state.room.tos_reconsent = None; // a new sign-in is a new account / consent context
            persist_session_prefs(ui, shared, &username);
            ui.state.connection.home_logged_in_as = Some(username);
            sync_viewer_age_tier(ui, shared);
            ui.state.connection.home_password.clear();
            ui.state.connection.home_password_confirm.clear();
            ui.state.room.home_create_open = false;
            ui.state.clear_home_field_error();
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            ui.state.connection.home_status = "Signed in — join a public session".into();
            ui.mark_dash_logic_dirty();
            ui.rebuild();
            log::info!("auth login ok (no auto-join)");
        }
        AuthJobOutcome::RegisterOk {
            username,
            email_verified,
        } => {
            ui.state.room.tos_reconsent = None;
            persist_session_prefs(ui, shared, &username);
            ui.state.connection.home_logged_in_as = Some(username);
            sync_viewer_age_tier(ui, shared);
            ui.state.connection.home_password.clear();
            ui.state.connection.home_password_confirm.clear();
            ui.state.room.home_create_open = false;
            ui.state.clear_home_field_error();
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            ui.state.connection.home_status = if email_verified {
                "Account created — join a public session".into()
            } else {
                "Account created — check your email to verify, then join a public session".into()
            };
            ui.mark_dash_logic_dirty();
            ui.rebuild();
            log::info!("auth register ok (no auto-join, email_verified={email_verified})");
        }
        AuthJobOutcome::LoginFailed(err) => {
            ui.state.connection.home_status = format!("Login failed: {err}");
            ui.state.clear_home_field_error();
            ui.mark_dash_form_dirty();
            ui.rebuild();
            log::warn!("login failed: {err}");
        }
        AuthJobOutcome::RegisterFailed { message, field_key } => {
            ui.state.connection.home_status = format!("Register failed: {message}");
            apply_register_field_error(ui, &message, field_key.as_deref());
            ui.mark_dash_form_dirty();
            ui.rebuild();
            log::warn!("register failed: {message}");
        }
        AuthJobOutcome::StartSession { visibility, join } => {
            apply_start_session_result(
                ui,
                shared,
                room_bind.pending,
                room_bind.painted,
                visibility,
                join,
            );
        }
        AuthJobOutcome::JoinRoom {
            result,
            enter_waiting_shell,
            can_host_rescue_on_ok,
        } => {
            apply_join_result(
                ui,
                room_bind.pending,
                room_bind.painted,
                result,
                JoinUiOpts {
                    ok_status: "Joined — waiting for host if space is still empty",
                    ok_log: "join room ok",
                    enter_waiting_shell,
                    can_host_rescue_on_ok,
                },
            );
        }
        AuthJobOutcome::WorldsList { result, mine_only } => {
            // Stale completion after logout / account switch — drop payload.
            if ui.state.connection.home_logged_in_as.is_none() {
                clear_worlds_catalog(ui, shared);
                ui.mark_dash_logic_dirty();
                ui.rebuild();
                return;
            }
            let organizing = ui.state.main_hub_tab == MainHubTab::Organizing;
            if !worlds_list_matches_hub_tab(mine_only, organizing) {
                // Mismatched tab (Participation ↔ Organizing race). poll_auth_job re-refreshes.
                return;
            }
            ui.state.room.worlds_mine_only = mine_only;
            match result {
                Ok(rooms) => {
                    ui.state.room.worlds_rooms = rooms
                        .into_iter()
                        .map(|r| (r.room_id, r.visibility, r.role_hint, r.owner_sub))
                        .collect();
                    if let Some(sel) = ui.state.room.worlds_selected.as_ref() {
                        if !ui.state.room.worlds_rooms.iter().any(|(id, ..)| id == sel) {
                            ui.state.room.worlds_selected = None;
                        }
                    }
                    ui.state.clamp_worlds_catalog_scroll();
                    ui.state.room.worlds_status =
                        format!("{} visible room(s)", ui.state.room.worlds_rooms.len());
                    publish_worlds_mirror_from_ui(ui, shared);
                    ui.mark_dash_logic_dirty();
                    ui.rebuild();
                }
                Err(err) => {
                    // #434: do not keep prior rows after a failed GET (ghost join targets).
                    ui.state.room.worlds_rooms.clear();
                    ui.state.room.worlds_selected = None;
                    ui.state.room.worlds_catalog_scroll = 0;
                    ui.state.room.worlds_catalog_scroll_accum = 0.0;
                    ui.state.room.worlds_status = format!("Catalog failed: {err}");
                    publish_worlds_mirror_from_ui(ui, shared);
                    ui.mark_dash_logic_dirty();
                    ui.rebuild();
                    log::warn!("worlds catalog failed: {err}");
                }
            }
        }
    }
}

/// x0148: `content_rating` to send on room create.
///
/// The picker selection counts only while the Home create panel is actually open; every other
/// route (Settings Advanced Start, Worlds Host) creates `all_ages`. The value is then clamped
/// to what the **token's** age tier may hold (minor → `all_ages`). World still gates (x0146).
fn create_rating_for(
    ui: &SystemUi,
    access_token: &str,
) -> crate::prefs::content_rating::ContentRating {
    let tier = crate::api::jwt_sub::age_tier_unverified(access_token);
    let panel_open = ui.state.room.home_create_open
        && ui.state.tab == DashTab::Home
        && ui.state.connection.shell == OnboardingShell::Dash;
    resolve_create_rating(panel_open, ui.state.room.home_content_rating, tier)
}

/// Pure core of [`create_rating_for`] (unit-tested).
fn resolve_create_rating(
    panel_open: bool,
    selected: crate::prefs::content_rating::ContentRating,
    tier: crate::prefs::content_rating::AgeTier,
) -> crate::prefs::content_rating::ContentRating {
    if panel_open {
        selected.clamp_for(tier)
    } else {
        crate::prefs::content_rating::ContentRating::AllAges
    }
}

/// x0148: refresh the UI-visible age tier from the current access token (fail-closed → minor)
/// and reset the create-rating selection to `all_ages`. Call after Login / Register / boot, so
/// a previous account's selection never carries over. The UI tier is **not** re-read on silent
/// token refresh; sends and catalog filtering re-evaluate the token every time.
pub(super) fn sync_viewer_age_tier(ui: &mut SystemUi, shared: &SharedState) {
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let tier = access
        .as_deref()
        .map(crate::api::jwt_sub::age_tier_unverified)
        .unwrap_or_default();
    ui.state.room.home_content_rating = crate::prefs::content_rating::ContentRating::AllAges;
    ui.state.apply_viewer_age_tier(tier);
    // Same claim drives the personal-space shield's minor lock (x0152). Unverified here, which
    // is acceptable: a wrong claim can only change this client's own protection preference; the
    // default (no/unknown token) is Minor = shield forced on.
    shared.voice.control.set_viewer_tier(tier.into());
    // Per-account persistent blocks (x0152 Phase 3): arm Fast Discard / avatar hide on sign-in.
    if let Some(token) = access.as_deref() {
        if let Ok(account) = crate::api::jwt_sub::sub_unverified(token) {
            shared.voice.apply_persisted_blocks(&account);
        }
    }
}

fn persist_session_prefs(ui: &SystemUi, shared: &SharedState, username: &str) {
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
    let apply_endpoints = |prefs: &mut prefs::operator::OnboardingPrefs| {
        prefs.operator_chosen = true;
        prefs.operator = operator;
        prefs.custom_host = custom_host.clone();
        // Individual mode is Custom-only; Official must not leave the flag set (x0127).
        prefs.custom_endpoints_manual = operator == OperatorKind::Custom && custom_manual;
        let ep = endpoints_for(
            prefs.operator,
            &prefs.custom_host,
            prefs.custom_endpoints_manual,
            &custom_ep,
        );
        prefs.apply_endpoints(&ep);
    };
    if remember_me {
        match refresh.as_deref() {
            Some(rt) if !rt.is_empty() => {
                // Vault I/O outside prefs lock; disk RMW afterward.
                let _ =
                    prefs::operator::persist_remember_me(&username, rt, &vault, apply_endpoints);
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
fn login_failure_message(err: &anyhow::Error) -> String {
    if auth::is_http_status(err, 401) {
        "wrong username/email or password (no in-app reset yet)".to_string()
    } else {
        format!("{err:#}")
    }
}

/// Dash Sign in: `auth::login` on the auth worker (no auto-join).
pub(super) fn auth_login(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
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
                    gate.access_token
                        .clone()
                        .zip(gate.access_expires_in_remaining())
                };
                // Leave/Logout keep supervised host — re-login must refresh child JWT.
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
pub(super) fn auth_register(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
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
                    gate.access_token
                        .clone()
                        .zip(gate.access_expires_in_remaining())
                };
                // Leave/Logout keep supervised host — register must refresh child JWT.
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
fn register_client_gate(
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
fn apply_register_field_error(ui: &mut SystemUi, message: &str, field_key: Option<&str>) {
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

/// Sign out: bump epoch, Leave, stop supervised host, clear session + refresh vault key.
pub(super) fn auth_logout(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
) {
    let (access, refresh) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.refresh_token.clone()))
        .unwrap_or((None, None));
    // Bump epoch first so in-flight join cannot commit past Logout.
    // HTTP logout is best-effort on a worker (does not gate UI).
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    leave_room(shared, zenoh);
    stop_supervised_host(shared);
    clear_worlds_session_shell(ui);
    clear_worlds_catalog(ui, shared);
    if let Ok(mut gate) = shared.auth.lock() {
        gate.clear_session();
    }
    // Per-account voice policy and any report draft do not outlive the session (x0151).
    shared.voice.on_sign_out();
    let key = prefs::operator::clear_session_rmw();
    prefs::operator::delete_refresh_vault_key(key, &crate::api::refresh_vault::OsRefreshVault);
    ui.state.connection.home_logged_in_as = None;
    ui.state.room.tos_reconsent = None;
    ui.state.room.home_create_open = false;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.home_status = "Signed out — choose where to connect".into();
    ui.state.tab = DashTab::Home;
    ui.state.reload_connection_profiles();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
    log::info!("auth logout — Leave + local session cleared; back to connection select");
    if let Some(access) = access {
        let auth_url = shared.get_auth_url();
        spawn_auth_http(move || {
            let _ = auth::logout(&auth_url, &access, refresh.as_deref());
        });
    }
}

/// Home Create / Start: visibility ensure, local host when owner, then join (worker).
pub(super) fn start_session(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if !ui.state.server_operator {
        ui.state.connection.home_status =
            "Enable Server Operator in Settings to start a host".into();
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
    // Create panel must not reuse an existing room (e.g. `local`) — that keeps
    // prior take-out/despawn scene. Mint once more if the field was never refreshed.
    if ui.state.room.home_create_open {
        let cur = ui.state.room.home_room_id.trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("local") {
            ui.state.room.home_room_id = crate::system_ui::fresh_create_room_id();
        }
    }
    let room = ui.state.room.home_room_id.trim().to_string();
    if room.is_empty() {
        ui.state.connection.home_status =
            "Set room_id before Start (Settings Advanced or create panel)".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Auth gate before Leave (same order as Worlds Join/Host).
    let (access, access_expires_in) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.access_expires_in_remaining()))
        .unwrap_or((None, None));
    let Some(access) = access else {
        ui.state.connection.home_status = "Sign in before starting a session".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    };
    // Contract: Leave before set_room_id.
    leave_room(shared, zenoh);
    clear_worlds_session_shell(ui);
    shared.set_room_id(Arc::<str>::from(room.as_str()));
    ui.state.room.home_room_id = room;
    let level = ui.state.room.home_access_level;
    let rating = create_rating_for(ui, &access);
    let shared_job = Arc::clone(shared);
    begin_enter_ui(
        ui,
        &format!("Starting host + session ({})…", level.as_str()),
        "Ensuring room visibility…",
    );
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        send_enter_progress(
            &tx,
            &shared_job,
            epoch,
            0.15,
            "Ensuring room…",
            "PUT/create room visibility",
        );
        let world_url = shared_job.get_world_url();
        let visibility = world::ensure_room_visibility(
            &world_url,
            &shared_job.get_room_id(),
            &access,
            level,
            rating,
        )
        .map_err(|e| format!("{e:#}"));
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        // Spawn local host only when we own/create the room. Existing rooms → guest Join.
        let room_id = shared_job.get_room_id();
        let mut host_started = false;
        let join = match &visibility {
            Ok(world::VisibilityEnsure::Applied) => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.40,
                    "Starting local host…",
                    "Spawning host-server (cargo run can take a while)",
                );
                match shared_job.host_supervisor.ensure_running_for_room(
                    room_id.as_ref(),
                    Some(access.as_str()),
                    access_expires_in,
                ) {
                    Ok(()) => {
                        host_started = true;
                        send_enter_progress(
                            &tx,
                            &shared_job,
                            epoch,
                            0.72,
                            "Joining room…",
                            "host-server ready — fetching Room Token",
                        );
                        if !shared_job.auth_work_is_current(epoch) {
                            // Stale: Leave keeps host; do not stop a possible re-Host.
                            Err("start aborted: signed out".into())
                        } else {
                            match join_room_with_access(&shared_job, &access, epoch) {
                                Ok(()) => {
                                    if let Err(err) =
                                        install_host_inventory_token(&shared_job, &access)
                                    {
                                        log::warn!(
                                                    "host inventory Token after StartSession host failed: {err:#}"
                                                );
                                    }
                                    Ok(())
                                }
                                Err(e) => Err(format!("{e:#}")),
                            }
                        }
                    }
                    Err(err) => Err(format!("local host-server start failed: {err:#}")),
                }
            }
            Ok(world::VisibilityEnsure::LeftExisting) => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.55,
                    "Joining existing room…",
                    "Not owner — guest Join path",
                );
                if !shared_job.auth_work_is_current(epoch) {
                    Err("join aborted: signed out".into())
                } else {
                    join_room_with_access(&shared_job, &access, epoch).map_err(|e| format!("{e:#}"))
                }
            }
            Err(_) => Err("skipped join (visibility step failed)".into()),
        };
        if join.is_err() && host_started {
            stop_host_if_job_current(&shared_job, epoch);
        }
        if join.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.85,
                "Binding session…",
                "Room Token OK — opening Zenoh bus",
            );
        }
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::StartSession { visibility, join });
        }
        // Stale: do not leave_room / stop host — same access Leave→re-Host must stay intact.
    });
}

/// Home / Settings Advanced Join by `room_id` (guest Room Token on the worker).
pub(super) fn join_room(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if auth_job.is_some() {
        ui.state.connection.home_status = "Auth busy…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let room = ui.state.room.home_room_id.trim().to_string();
    if room.is_empty() {
        ui.state.connection.home_status = "Set room_id before Join (Settings Advanced)".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Auth gate before Leave (same order as Worlds Join/Host).
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.connection.home_status = "Sign in before joining".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    };
    // Owner Rescue CTA only if catalog already marked this room as ours.
    let catalog_role = ui
        .state
        .room
        .worlds_rooms
        .iter()
        .find(|(id, _, _, _)| id == &room)
        .map(|(_, _, role, _)| role.as_str());
    let can_host_rescue_on_ok = catalog_role == Some("owner");
    // Tip only when ownership is unknown (room missing from loaded catalog).
    let ownership_unknown = catalog_role.is_none();
    // Contract: Leave before set_room_id.
    leave_room(shared, zenoh);
    clear_worlds_session_shell(ui);
    shared.set_room_id(Arc::<str>::from(room.as_str()));
    ui.state.room.home_room_id = room;
    let shared_job = Arc::clone(shared);
    let tip = if ownership_unknown {
        "Joining… (Refresh catalog if you need Host Rescue as owner)"
    } else {
        "Fetching guest Room Token…"
    };
    begin_enter_ui(ui, "Joining room…", tip);
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        send_enter_progress(
            &tx,
            &shared_job,
            epoch,
            0.35,
            "Joining room…",
            "Requesting guest Room Token + mTLS",
        );
        let result =
            join_room_with_access(&shared_job, &access, epoch).map_err(|e| format!("{e:#}"));
        if result.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.80,
                "Binding session…",
                "Ticket OK — opening Zenoh bus",
            );
        }
        if shared_job.auth_work_is_current(epoch) {
            // Align with Worlds Join: Waiting/Live shell after ticket OK.
            let _ = tx.send(AuthJobOutcome::JoinRoom {
                result,
                enter_waiting_shell: true,
                can_host_rescue_on_ok,
            });
        }
    });
}

/// Worlds catalog Join as guest for the selected room.
pub(super) fn worlds_join_guest(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if auth_job.is_some() {
        ui.state.room.worlds_status = "Auth busy…".into();
        ui.rebuild();
        return;
    }
    let Some(room_id) = ui.state.room.worlds_selected.clone() else {
        ui.state.room.worlds_status = "Select a room first".into();
        ui.rebuild();
        return;
    };
    let Some((_, _, role_hint, _)) = ui
        .state
        .room
        .worlds_rooms
        .iter()
        .find(|(id, ..)| id == &room_id)
        .cloned()
    else {
        ui.state.room.worlds_status = "Select a room first".into();
        ui.rebuild();
        return;
    };
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.room.worlds_status = "Sign in before joining".into();
        ui.rebuild();
        return;
    };
    let can_host_rescue_on_ok = role_hint == "owner";
    leave_room(shared, zenoh);
    shared.set_room_id(Arc::<str>::from(room_id.as_str()));
    ui.state.room.home_room_id = room_id;
    // Only set can_host_rescue after successful join (see AuthJobOutcome::JoinRoom).
    clear_worlds_session_shell(ui);
    let shared_job = Arc::clone(shared);
    begin_enter_ui(ui, "Joining as guest…", "Fetching guest Room Token…");
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        send_enter_progress(
            &tx,
            &shared_job,
            epoch,
            0.35,
            "Joining as guest…",
            "Requesting guest Room Token + mTLS",
        );
        let result =
            join_room_with_access(&shared_job, &access, epoch).map_err(|e| format!("{e:#}"));
        if result.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.80,
                "Binding session…",
                "Ticket OK — opening Zenoh bus",
            );
        }
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::JoinRoom {
                result,
                enter_waiting_shell: true,
                can_host_rescue_on_ok,
            });
        }
    });
}

/// Worlds Host for an owned room (Server Operator only).
pub(super) fn worlds_host_room(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if !ui.state.server_operator {
        ui.state.room.worlds_status = "Enable Server Operator in Settings to host".into();
        ui.rebuild();
        return;
    }
    let room_id = match ui
        .state
        .room
        .worlds_selected
        .as_ref()
        .and_then(|sel| ui.state.room.worlds_rooms.iter().find(|(id, ..)| id == sel))
    {
        Some((id, _, role, _)) if role == "owner" => id.clone(),
        Some(_) => {
            ui.state.room.worlds_status = "Only the owner can host this room".into();
            ui.rebuild();
            return;
        }
        None => {
            ui.state.room.worlds_status = "Select a room to host".into();
            ui.rebuild();
            return;
        }
    };
    start_worlds_host(ui, shared, zenoh, auth_job, room_id, HostStartKind::Owner);
}

/// Host Rescue for the joined room (owner, or nominated handover candidate).
pub(super) fn worlds_host_rescue(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    // Ignore catalog selection — always the actually joined room.
    if !ui.state.server_operator {
        ui.state.room.worlds_status = "Enable Server Operator in Settings to host this room".into();
        ui.rebuild();
        return;
    }
    // Prefer accept when local is the nominated candidate (even if also owner).
    let kind = if ui.state.room.worlds_nominated_host {
        HostStartKind::Nominated
    } else if ui.state.room.worlds_can_host_rescue {
        HostStartKind::Owner
    } else {
        ui.state.room.worlds_status = "Not allowed to host this room".into();
        ui.rebuild();
        return;
    };
    let room_id = shared.get_room_id().to_string();
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Not in a room to host".into();
        ui.rebuild();
        return;
    }
    start_worlds_host(ui, shared, zenoh, auth_job, room_id, kind);
}

/// Take over a dormant room's compute host (x0080).
pub(super) fn worlds_takeover(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if !ui.state.server_operator {
        ui.state.room.worlds_status = "Enable Server Operator in Settings to take over host".into();
        ui.rebuild();
        return;
    }
    if !ui.state.room.worlds_can_takeover {
        ui.state.room.worlds_status = "Takeover unavailable (session still active)".into();
        ui.rebuild();
        return;
    }
    let room_id = shared.get_room_id().to_string();
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Not in a room to take over".into();
        ui.rebuild();
        return;
    }
    start_worlds_host(
        ui,
        shared,
        zenoh,
        auth_job,
        room_id,
        HostStartKind::Takeover,
    );
}

/// Leave the room (handover first when this client runs the local host).
pub(super) fn worlds_leave(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
) {
    // Invalidate in-flight Join/Host so Leave status is not overwritten by Auth busy.
    // #434: after Leave, re-fetch catalog (auth_job is free post-discard) so kicked /
    // ended rooms do not linger as joinable rows. Brief Auth busy is preferred over ghosts.
    let aborting_enter = ui.state.room.session_enter_active && !ui.state.room.worlds_in_room;
    let local_host = shared.host_supervisor.owns_local_host();
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    // x0080: local compute host Leave must handover (or dormant) then stop host.
    if local_host && !aborting_enter {
        maybe_handover_before_leave(shared);
    }
    leave_room(shared, zenoh);
    // Abort mid-Create/Join: stop in-flight local host.
    // Live Leave while local host: stop after handover (no longer keep host for re-Host).
    if aborting_enter || local_host {
        stop_supervised_host(shared);
    }
    clear_worlds_session_shell(ui);
    ui.state.connection.home_status = if aborting_enter {
        "Enter cancelled — back to Main hub".into()
    } else if local_host {
        "Left as host — session dormant".into()
    } else {
        "Left session — back to Main hub".into()
    };
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.mark_dash_chrome_dirty();
    // Clear stale rows immediately, then replace via GET (status set by refresh helper).
    clear_worlds_catalog(ui, shared);
    start_worlds_catalog_refresh(ui, shared, auth_job);
    ui.rebuild();
}

/// KeyStale Rejoin: Leave + synchronous join, then deferred room bus bind.
pub(super) fn worlds_rejoin(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
) {
    let room_id = shared.get_room_id().to_string();
    let (access, restore_host_inventory) = {
        let Ok(auth) = shared.auth.lock() else {
            ui.state.room.worlds_status = "Rejoin failed: auth lock".into();
            ui.rebuild();
            return;
        };
        (auth.access_token.clone(), auth.host_room_token.is_some())
    };
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    leave_room(shared, zenoh);
    clear_worlds_session_shell(ui);
    let Some(access) = access else {
        ui.state.room.worlds_status = "Rejoin failed: not signed in".into();
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
        ui.rebuild();
        return;
    };
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Rejoin failed: no room".into();
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
        ui.rebuild();
        return;
    }
    shared.set_room_id(std::sync::Arc::<str>::from(room_id));
    let epoch = shared.auth_work_epoch();
    let join = match join_room_with_access(shared, &access, epoch) {
        Ok(()) => {
            if restore_host_inventory {
                if let Err(err) = install_host_inventory_token(shared, &access) {
                    log::warn!("host inventory Token after Rejoin failed: {err:#}");
                }
            }
            Ok(())
        }
        Err(e) => Err(format!("{e:#}")),
    };
    apply_join_result(
        ui,
        room_bind.pending,
        room_bind.painted,
        join,
        JoinUiOpts {
            ok_status: "Rejoined — waiting for host frames",
            ok_log: "KeyStale rejoin ok",
            enter_waiting_shell: true,
            can_host_rescue_on_ok: false,
        },
    );
    ui.state.room.worlds_key_stale = false;
    ui.mark_dash_chrome_dirty();
    ui.rebuild();
}

/// Per-frame Worlds session UI (RedrawRequested): KeyStale, enter-wait details, Room Save
/// gate, Live / stall edges, Waiting host-session poll and nominated auto-host.
pub(super) fn tick_worlds_session_ui(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    waiting_session_job: &mut Option<Receiver<WaitingSessionSnapshot>>,
) {
    let tick = shared.world.lock().ok().and_then(|w| w.last_frame_tick);
    let now = std::time::Instant::now();
    let mut dirty = false;
    // x00d5: pending grace → hard KeyStale even when no wire sample arrives.
    let _ = shared.poll_pending_room_aead_grace();
    let stale = shared.key_stale();
    if ui.state.room.worlds_key_stale != stale {
        ui.state.room.worlds_key_stale = stale;
        if stale {
            ui.state.room.worlds_status = "Room updated — reconnect required".into();
            ui.state.tab = DashTab::Home;
            ui.state.connection.shell = OnboardingShell::Dash;
            ui.state.open = true;
        }
        dirty = true;
    }
    if poll_session_enter_wait_details(ui, shared) {
        dirty = true;
    }
    if sync_room_save_ui(ui, shared) {
        dirty = true;
    }
    if let Some(t) = tick {
        if ui.state.room.worlds_seen_frame_tick != Some(t) {
            ui.state.room.worlds_seen_frame_tick = Some(t);
            ui.state.room.worlds_last_frame_at = Some(now);
            if ui.state.room.session_enter_active
                && ui.state.room.session_enter_first_frame_at.is_none()
            {
                ui.state.room.session_enter_first_frame_at = Some(now);
            }
            if ui.state.room.worlds_waiting_host && !ui.state.room.session_enter_active {
                ui.state.room.worlds_waiting_host = false;
                ui.state.room.worlds_host_disconnect = false;
                ui.state
                    .set_enter_time_status("Live — host frames arriving");
                dirty = true;
            }
        }
    }
    if ui.state.room.session_enter_active
        && should_finish_session_enter(
            ui.state.room.session_enter_first_frame_at,
            shared.local_user_root(),
            now,
        )
    {
        ui.state.room.worlds_waiting_host = false;
        ui.state.room.worlds_host_disconnect = false;
        // Last enter-time status write (modal still up) — fold then end (#330).
        ui.state
            .set_enter_time_status("Live — host frames arriving");
        let waited = ui
            .state
            .room
            .session_enter_wait_since
            .map(|t0| now.duration_since(t0).as_secs())
            .unwrap_or(0);
        ui.state.set_session_enter_progress(1.0);
        let tick_label = ui.state.room.worlds_seen_frame_tick.unwrap_or(0);
        ui.state.push_session_enter_log(format!(
            "Live — first Frame tick={tick_label} after {waited}s"
        ));
        // Enter opened the dash; dismiss only if the user did not Esc/Menu
        // toggle in the meantime (#446).
        let close_dash = ui.state.room.session_enter_close_dash_on_live;
        ui.state.end_session_enter();
        if close_dash {
            ui.state.open = false;
        }
        dirty = true;
    }
    // Live stall / recovery: host skips empty Frame deltas without advancing
    // net_tick (x0024). Presence/Manifest keepalive must count as alive.
    const FRAME_STALL: std::time::Duration = std::time::Duration::from_secs(10);
    if ui.state.room.worlds_waiting_host
        && ui.state.room.worlds_host_disconnect
        && shared
            .last_host_alive_at()
            .is_some_and(|at| now.duration_since(at) < FRAME_STALL)
    {
        ui.state.room.worlds_waiting_host = false;
        ui.state.room.worlds_host_disconnect = false;
        ui.state.room.worlds_status = "Live — host signals arriving".into();
        ui.state.connection.home_status = "Live — host signals arriving".into();
        dirty = true;
    }
    if ui.state.room.worlds_in_room
        && !ui.state.room.worlds_waiting_host
        && ui.state.room.worlds_seen_frame_tick.is_some()
        && shared
            .last_host_alive_at()
            .is_some_and(|at| now.duration_since(at) > FRAME_STALL)
    {
        // One-shot recovery: Presence may be invisible if RX stalled; still
        // re-bind Intent + liveliness so a transient liveliness Delete can heal.
        let stall_secs = FRAME_STALL.as_secs();
        log::warn!(
            "Host connection lost: no accepted Frame/Presence/Manifest for >{stall_secs}s; requesting Intent+liveliness rebind"
        );
        shared.request_intent_rebind("host alive stall");
        ui.state.room.worlds_waiting_host = true;
        ui.state.room.worlds_host_disconnect = true;
        // Single canonical copy (#525); Room body paints it — status mirrors for Settings.
        ui.state.room.worlds_status = HOST_CONNECTION_LOST_MSG.into();
        ui.state.connection.home_status = HOST_CONNECTION_LOST_MSG.into();
        // Inventory is Live-only (x007f): stall → Waiting opens Room so
        // Leave / host CTA stay reachable (x00b6). Settings may stay.
        if matches!(
            ui.state.tab,
            DashTab::Inventory | DashTab::Home | DashTab::Worlds | DashTab::Room
        ) {
            ui.state.tab = DashTab::Room;
            ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
        }
        ui.state.connection.shell = OnboardingShell::Dash;
        ui.state.open = true;
        dirty = true;
    }
    kick_waiting_host_session_poll(ui, shared, waiting_session_job, now);
    let (session_dirty, auto_nominated) =
        apply_waiting_host_session_poll(ui, shared, waiting_session_job);
    if session_dirty {
        dirty = true;
    }
    if auto_nominated {
        let room_id = shared.get_room_id().to_string();
        start_worlds_host(
            ui,
            shared,
            zenoh,
            auth_job,
            room_id,
            HostStartKind::Nominated,
        );
        dirty = true;
    }
    if dirty {
        ui.mark_dash_logic_dirty();
        ui.rebuild();
    }
}

/// Maximum grace after the first Frame to wait for Presence `local_user_root`
/// before auto-closing the enter overlay (s-828). Prevents Box-only movement on
/// frame 1 when Frame beats Presence by an RTT, while ensuring spectators / full
/// rooms never stall on the enter modal.
const SESSION_ENTER_PRESENCE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

fn should_finish_session_enter(
    first_frame_at: Option<std::time::Instant>,
    local_user_root: u32,
    now: std::time::Instant,
) -> bool {
    let Some(first_frame_at) = first_frame_at else {
        return false;
    };
    local_user_root != crate::scene::LOCAL_USER_ROOT_UNSET
        || now.duration_since(first_frame_at) >= SESSION_ENTER_PRESENCE_GRACE
}

/// Show enter modal on the dash (Create / Join / Host until first frame).
fn begin_enter_ui(ui: &mut SystemUi, title: &str, first_log: &str) {
    ui.state.begin_session_enter(title);
    if !first_log.is_empty() {
        ui.state.push_session_enter_log(first_log);
    }
    ui.state.mirror_session_enter_title_to_status();
    ui.state.open = true;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.mark_dash_chrome_dirty();
    ui.rebuild();
}

/// While enter overlay waits for first Frame: Manifest detection + elapsed heartbeats.
/// Returns true when UI was updated (caller should rebuild).
fn poll_session_enter_wait_details(ui: &mut SystemUi, shared: &SharedState) -> bool {
    if !ui.state.room.session_enter_active || !ui.state.room.worlds_in_room {
        return false;
    }
    let now = std::time::Instant::now();
    let mut dirty = false;

    if ui.state.room.session_enter_wait_since.is_none() {
        ui.state.room.session_enter_wait_since = Some(now);
    }

    // Manifest accepted before first Frame (host seal/publish often dominates wait).
    if !ui.state.room.session_enter_seen_manifest {
        if let Ok(guard) = shared.manifest_gen_rev.lock() {
            if let Some(gr) = *guard {
                ui.state.room.session_enter_seen_manifest = true;
                // Typographic punct OK here — fold runs in apply / status helper (#330).
                ui.state.apply_session_enter_progress(
                    0.96,
                    "Manifest OK — waiting for Frame…",
                    &format!(
                        "Manifest accepted gen={} rev={} — waiting for first Frame",
                        gr.host_generation, gr.revision
                    ),
                );
                ui.state.room.session_enter_last_detail_at = Some(now);
                // Distinct from modal title; still enter-time status → fold (#330).
                ui.state
                    .set_enter_time_status("Manifest received — waiting for Frame…");
                dirty = true;
            }
        }
    }

    const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(2);
    let due = ui
        .state
        .room
        .session_enter_last_detail_at
        .map(|t| now.duration_since(t) >= HEARTBEAT)
        .unwrap_or(true);
    if due {
        ui.state.room.session_enter_last_detail_at = Some(now);
        let elapsed = ui
            .state
            .room
            .session_enter_wait_since
            .map(|t| now.duration_since(t).as_secs())
            .unwrap_or(0);
        let bus = shared
            .room_bus_started
            .load(std::sync::atomic::Ordering::SeqCst);
        let host_key = shared.host_pub.lock().ok().is_some_and(|g| g.is_some());
        let phase = if ui.state.room.session_enter_first_frame_at.is_some() {
            "Frame received — waiting for Presence user_root"
        } else if ui.state.room.session_enter_seen_manifest {
            "host Frame not yet applied (tick)"
        } else if host_key {
            "host_pub set; Manifest watermark pending"
        } else if bus {
            "subscribed — waiting Manifest (host seal / Zenoh put)"
        } else {
            "room bus not started"
        };
        ui.state
            .push_session_enter_log(format!("{elapsed}s — {phase}"));
        if !ui.state.room.session_enter_seen_manifest {
            ui.state.set_session_enter_progress(0.92);
            // Title only — do not mirror. Bus-bind / Manifest distinct status stays
            // until set_enter_time_status or first Frame (#330).
            ui.state.set_session_enter_title("Waiting for Manifest…");
        } else {
            ui.state.set_session_enter_progress(0.97);
        }
        dirty = true;
    }
    dirty
}

/// Clear Worlds in-room / Waiting / stall / enter state (Leave, Logout, failed join/host).
pub(super) fn clear_worlds_session_shell(ui: &mut SystemUi) {
    ui.state.room.worlds_waiting_host = false;
    ui.state.room.worlds_host_disconnect = false;
    ui.state.room.worlds_can_host_rescue = false;
    ui.state.room.worlds_can_takeover = false;
    ui.state.room.worlds_nominated_host = false;
    ui.state.room.worlds_session_poll_at = None;
    ui.state.room.worlds_seen_frame_tick = None;
    ui.state.room.worlds_last_frame_at = None;
    ui.state.room.worlds_in_room = false;
    ui.state.room.worlds_key_stale = false;
    ui.state.room_save_enabled = false;
    ui.state.room_save_status.clear();
    ui.state.end_session_enter();
    // Drop peer bit so Leave/Logout can push in_session=false (XR Inventory unblocks).
    ui.state.room.in_session_peer = false;
    // Room tab is in-session only (x00b6).
    if ui.state.tab == DashTab::Room {
        ui.state.tab = DashTab::Home;
        ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
    }
    ui.mark_dash_chrome_dirty();
}

/// Drop catalog + selection (logout / XR leave). Does not touch session shell flags.
/// Publishes an empty [`WorldsMirror`] so XR drops stale rows (x0124).
pub(super) fn clear_worlds_catalog(ui: &mut SystemUi, shared: &SharedState) {
    ui.state.room.worlds_rooms.clear();
    ui.state.room.worlds_selected = None;
    ui.state.room.worlds_catalog_scroll = 0;
    ui.state.room.worlds_catalog_scroll_accum = 0.0;
    ui.state.room.worlds_status.clear();
    publish_worlds_mirror_from_ui(ui, shared);
}

/// Apply XR Worlds payloads into Desktop Dash (no SharedState). Used by unit tests + drain.
///
/// Returns `None` when the request cannot proceed (status already set on `ui`).
fn prepare_worlds_peer_ui(
    ui: &mut SystemUi,
    req: &WorldsPeerRequest,
) -> Option<crate::system_ui::UiAction> {
    use crate::system_ui::UiAction;
    match req {
        WorldsPeerRequest::Refresh { mine_only } => {
            ui.state.room.worlds_mine_only = *mine_only;
            ui.state.main_hub_tab = if *mine_only {
                MainHubTab::Organizing
            } else {
                MainHubTab::Participation
            };
            Some(UiAction::WorldsRefresh)
        }
        WorldsPeerRequest::JoinRoom => Some(UiAction::JoinRoom),
        WorldsPeerRequest::JoinGuest { room_id } => {
            if room_id.trim().is_empty() {
                ui.state.room.worlds_status = "Select a room first".into();
                ui.rebuild();
                return None;
            }
            if !ui
                .state
                .room
                .worlds_rooms
                .iter()
                .any(|(id, ..)| id == room_id)
            {
                ui.state.room.worlds_status =
                    "Select a room first (refresh catalog if empty)".into();
                ui.rebuild();
                return None;
            }
            ui.state.room.worlds_selected = Some(room_id.clone());
            Some(UiAction::WorldsJoinGuest)
        }
        WorldsPeerRequest::HostRoom { room_id } => {
            if room_id.trim().is_empty() {
                ui.state.room.worlds_status = "Select a room to host".into();
                ui.rebuild();
                return None;
            }
            if !ui
                .state
                .room
                .worlds_rooms
                .iter()
                .any(|(id, ..)| id == room_id)
            {
                ui.state.room.worlds_status =
                    "Select a room to host (refresh catalog if empty)".into();
                ui.rebuild();
                return None;
            }
            ui.state.room.worlds_selected = Some(room_id.clone());
            Some(UiAction::WorldsHostRoom)
        }
        WorldsPeerRequest::Takeover => Some(UiAction::WorldsTakeover),
        WorldsPeerRequest::Kick { target_sub } => {
            let target = target_sub.trim();
            if target.is_empty() {
                ui.state.room_kick_status = "Enter a target sub to kick".into();
                ui.mark_dash_form_dirty();
                ui.rebuild();
                return None;
            }
            ui.state.room_kick_sub = target.to_string();
            Some(UiAction::RoomKick)
        }
    }
}

/// Map XR Worlds peer request → Desktop `UiAction`, applying XR payloads into local state.
///
/// Returns `None` when the request cannot run (missing selection / form lock); status is set.
pub(super) fn apply_worlds_peer_request(
    ui: &mut SystemUi,
    shared: &SharedState,
    req: &WorldsPeerRequest,
) -> Option<crate::system_ui::UiAction> {
    match req {
        WorldsPeerRequest::JoinRoom => {
            // Form (`home_room_id`) must be pulled before take — lock failure re-queues.
            if !ui.force_pull_dash_form(&shared.dash) {
                log::warn!("worlds peer: defer JoinRoom — dash lock failed (re-queued)");
                if let Ok(mut q) = shared.worlds_peer_actions.lock() {
                    q.push(WorldsPeerRequest::JoinRoom);
                }
                return None;
            }
            let _ = ui.pull_dash_store(&shared.dash);
        }
        WorldsPeerRequest::HostRoom { room_id } => {
            // server_operator lives in form; force-pull so XR toggle is not lost to Desktop dirty.
            if !ui.force_pull_dash_form(&shared.dash) {
                log::warn!("worlds peer: defer HostRoom — dash lock failed (re-queued)");
                if let Ok(mut q) = shared.worlds_peer_actions.lock() {
                    q.push(WorldsPeerRequest::HostRoom {
                        room_id: room_id.clone(),
                    });
                }
                return None;
            }
            let _ = ui.pull_dash_store(&shared.dash);
        }
        WorldsPeerRequest::Takeover => {
            if !ui.force_pull_dash_form(&shared.dash) {
                log::warn!("worlds peer: defer Takeover — dash lock failed (re-queued)");
                if let Ok(mut q) = shared.worlds_peer_actions.lock() {
                    q.push(WorldsPeerRequest::Takeover);
                }
                return None;
            }
            let _ = ui.pull_dash_store(&shared.dash);
        }
        WorldsPeerRequest::JoinGuest { .. }
        | WorldsPeerRequest::Refresh { .. }
        | WorldsPeerRequest::Kick { .. } => {}
    }
    let action = prepare_worlds_peer_ui(ui, req);
    if action.is_none() {
        // Catalog miss / empty selection — keep XR mirror in sync with Desktop status.
        match req {
            WorldsPeerRequest::JoinGuest { .. } | WorldsPeerRequest::HostRoom { .. } => {
                publish_worlds_mirror_from_ui(ui, shared);
            }
            _ => {}
        }
    }
    action
}

/// `GET /rooms` used `?mine=1` iff Organizing is showing; mismatched results must not paint.
fn worlds_list_matches_hub_tab(mine_only: bool, organizing_tab: bool) -> bool {
    mine_only == organizing_tab
}

/// Failed Start / guest path: cancel in-flight spawn; allow a later ensure retry.
/// External / CI hosts are never touched.
/// Result of one background Waiting host-session GET (x0080).
pub(super) struct WaitingSessionSnapshot {
    nominated: bool,
    can_takeover: bool,
    /// Server Operator ON + nominated + not already hosting.
    auto_start: bool,
}

/// Kick a background GET when Waiting; apply via [`apply_waiting_host_session_poll`].
fn kick_waiting_host_session_poll(
    ui: &mut SystemUi,
    shared: &SharedState,
    job: &mut Option<Receiver<WaitingSessionSnapshot>>,
    now: std::time::Instant,
) {
    if !ui.state.room.worlds_in_room || !ui.state.room.worlds_waiting_host {
        *job = None;
        return;
    }
    if job.is_some() {
        return;
    }
    if shared.host_supervisor.owns_local_host() {
        return;
    }
    const PERIOD: std::time::Duration = std::time::Duration::from_secs(3);
    if ui
        .state
        .room
        .worlds_session_poll_at
        .is_some_and(|t| now.duration_since(t) < PERIOD)
    {
        return;
    }
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let local_sub = shared.auth.lock().ok().and_then(|g| g.local_sub.clone());
    let (Some(access), Some(local_sub)) = (access, local_sub) else {
        return;
    };
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        return;
    }
    ui.state.room.worlds_session_poll_at = Some(now);
    let world_url = shared.get_world_url();
    let (tx, rx) = mpsc::channel();
    *job = Some(rx);
    std::thread::spawn(move || {
        let Ok(summary) = world::get_room(&world_url, &access, room_id.as_ref()) else {
            return;
        };
        // x00a1 / #308: host CTA = pending nominate **or** already claimed by local.
        // Takeover only when unclaimed dormant (no candidate, no active_host_sub).
        // Never auto-accept / auto-spawn: strangers in public rooms must click Host Rescue.
        let nominated = world::waiting_should_host(&summary, local_sub.as_str());
        let can_takeover = world::waiting_can_takeover(&summary);
        let _ = tx.send(WaitingSessionSnapshot {
            nominated,
            can_takeover,
            auto_start: false,
        });
    });
}

/// Apply a finished Waiting poll. Returns `(ui_dirty, should_auto_start_nominated_host)`.
fn apply_waiting_host_session_poll(
    ui: &mut SystemUi,
    shared: &SharedState,
    job: &mut Option<Receiver<WaitingSessionSnapshot>>,
) -> (bool, bool) {
    let Some(rx) = job.as_ref() else {
        return (false, false);
    };
    match rx.try_recv() {
        Ok(snap) => {
            *job = None;
            if shared.host_supervisor.owns_local_host()
                || !ui.state.room.worlds_in_room
                || !ui.state.room.worlds_waiting_host
            {
                return (false, false);
            }
            let mut dirty = false;
            if ui.state.room.worlds_nominated_host != snap.nominated {
                ui.state.room.worlds_nominated_host = snap.nominated;
                dirty = true;
            }
            if ui.state.room.worlds_can_takeover != snap.can_takeover {
                ui.state.room.worlds_can_takeover = snap.can_takeover;
                dirty = true;
            }
            let auto_start =
                snap.auto_start && snap.nominated && !shared.host_supervisor.owns_local_host();
            if auto_start {
                ui.state.room.worlds_status = "Nominated as host — starting local host…".into();
                dirty = true;
            }
            (dirty, auto_start)
        }
        Err(TryRecvError::Empty) => (false, false),
        Err(TryRecvError::Disconnected) => {
            *job = None;
            (false, false)
        }
    }
}

/// x0105: owner kick from Room → Users (deny + rotate). Marks key stale so Rejoin refreshes Token.
pub(super) fn room_kick(ui: &mut SystemUi, shared: &SharedState) {
    let target = ui.state.room_kick_sub.trim().to_string();
    if target.is_empty() {
        ui.state.room_kick_status = "Enter a target sub to kick".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.room_kick_status = "Kick failed: not signed in".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    };
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        ui.state.room_kick_status = "Kick failed: not in a room".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let world_url = shared.get_world_url();
    let (tx, rx) = mpsc::channel();
    let target_job = target.clone();
    std::thread::spawn(move || {
        let result = world::kick_member(&world_url, &access, room_id.as_ref(), &target_job);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(())) => {
            ui.state.room_kick_status = format!("Kicked {target} (key rotated; Rejoin if needed)");
            // #405: local host must stop accepting the target immediately (Presence + key sync).
            if let Err(err) = shared.host_supervisor.request_kick_evict(&target) {
                log::warn!("KICK_EVICT after kick HTTP failed (probe fallback): {err:#}");
            }
            // Drive Rejoin via shared; tick_worlds_session_ui mirrors key_stale() each frame.
            // Do not set worlds_key_stale here — that would hide the false→true transition.
            shared.set_key_stale(true);
            ui.state.room_kick_sub.clear();
        }
        Ok(Err(err)) => {
            ui.state.room_kick_status = format!("Kick failed: {err:#}");
        }
        Err(_) => {
            ui.state.room_kick_status = "Kick timed out (5s)".into();
        }
    }
    ui.mark_dash_form_dirty();
    ui.rebuild();
}

/// x0080 / x00a1: Leave always dormants with `target_sub: nil` (no auto-nominate).
///
/// Auto-nominating the first Presence peer handed host to strangers in public rooms
/// (candidate then auto-accepted). Explicit nominate remains a separate, consented flow.
/// Runs ureq off this thread but waits up to 3s so stop-host does not race the CAS.
pub(super) fn maybe_handover_before_leave(shared: &SharedState) {
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        log::warn!("handover skipped: no access token");
        return;
    };
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        return;
    }
    let world_url = shared.get_world_url();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = world::handover(&world_url, &access, room_id.as_ref(), None);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(summary)) => {
            log::info!(
                "handover ok room={} state={} active_host={:?} candidate={:?}",
                summary.room_id,
                summary.state,
                summary.active_host_sub,
                summary.handover_candidate_sub
            );
        }
        Ok(Err(err)) => log::warn!("handover before Leave failed: {err:#}"),
        Err(_) => log::warn!("handover before Leave timed out (3s)"),
    }
}

/// x0080: world 409 host claim/lease race — keep access JWT; stop local host / stay Waiting.
fn is_host_authority_conflict(err: &str) -> bool {
    err.contains("host_claim_conflict")
        || err.contains("host_lease_conflict")
        || err.contains("takeover_conflict")
}

fn apply_host_authority_conflict(ui: &mut SystemUi, shared: &SharedState, err: &str) {
    stop_supervised_host(shared);
    ui.state.room.worlds_nominated_host = false;
    // Stay in-room Waiting when already joined; otherwise clear enter shell only.
    // Do not invent Takeover CTA — pending candidate still yields server 409 until poll.
    if ui.state.room.worlds_in_room {
        ui.state.room.worlds_waiting_host = true;
        ui.state.room.worlds_can_takeover = false;
        ui.state.room.worlds_can_host_rescue = false;
        ui.state.room.session_enter_active = false;
        ui.state.room.session_enter_close_dash_on_live = false;
        ui.state.connection.home_status =
            "Host claim lost (409) — waiting; Takeover when dormant (no re-login)".into();
        ui.state.room.worlds_status = ui.state.connection.home_status.clone();
    } else {
        clear_worlds_session_shell(ui);
        ui.state.connection.home_status =
            "Host claim lost (409) — another host holds the room (no re-login)".into();
        ui.state.room.worlds_status = ui.state.connection.home_status.clone();
    }
    log::warn!("host authority conflict (session kept): {err}");
}

/// Client Exit: sticky exit latch + stop (Start HTTP 中の Exit でも後続 ensure を拒否).
pub(super) fn exit_stop_supervised_host(shared: &SharedState) {
    if shared.host_supervisor.owns_local_host() {
        maybe_handover_before_leave(shared);
    }
    shared.host_supervisor.latch_exit_and_shutdown();
}

fn schedule_binding_room_bus(
    ui: &mut SystemUi,
    pending: &mut Option<PendingRoomBind>,
    painted: &mut bool,
    bind: PendingRoomBind,
) {
    ui.state.apply_session_enter_progress(
        0.86,
        "Binding room bus…",
        "Opening Zenoh (mTLS reopen / liveliness / subscribers)",
    );
    ui.state.mirror_session_enter_title_to_status();
    ui.state.open = true;
    ui.rebuild();
    *pending = Some(bind);
    // Always wait one successful paint for this pending (Rejoin must not inherit prior true).
    *painted = false;
}

pub(super) fn complete_pending_room_bind(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    pending: PendingRoomBind,
) {
    match bind_room_after_join(shared, zenoh) {
        Ok(()) => match pending.success {
            PendingBindSuccess::StartGuestNotOwner { wanted } => {
                ui.state.room.home_create_open = false;
                // Enter modal still up until first Frame — fold enter-time status (#330).
                ui.state.set_enter_time_status(format!(
                    "Joined as guest (not owner) — waiting for host (wanted {wanted})"
                ));
                ui.state.room.worlds_waiting_host = true;
                ui.state.room.worlds_host_disconnect = false;
                ui.state.room.worlds_can_host_rescue = false;
                ui.state.room.worlds_can_takeover = false;
                ui.state.room.worlds_nominated_host = false;
                ui.state.room.worlds_seen_frame_tick = None;
                ui.state.room.worlds_last_frame_at = None;
                ui.state.room.worlds_in_room = true;
                ui.state.mark_session_enter_bus_bound();
                ui.state.push_session_enter_log(
                    "Joined existing room as guest — waiting Manifest then Frame",
                );
                ui.state.open = true;
                ui.state.tab = DashTab::Home;
                ui.state.connection.shell = OnboardingShell::Dash;
                log::info!("start session joined existing as guest (wanted {wanted})");
            }
            PendingBindSuccess::Host { name, wanted } => {
                ui.state.room.home_create_open = false;
                let mut status = if name.is_empty() {
                    format!("Hosting — waiting for first frame ({wanted})")
                } else {
                    format!("Hosting: {name} — waiting for first frame ({wanted})")
                };
                // Soft-fail Host/Start only: install_host_inventory_token failed after join.
                // Owner take-out still works via guest+session / owner_sub (x0098); host Token
                // is only needed so a non-owner compute host can re-bind as role=host.
                if !shared_has_host_inventory_token(shared) {
                    status.push_str("; host Token missing (role=host Intent upgrade)");
                    // Inventory is gated off during enter; leave raw (not #330 home/worlds).
                    ui.state.inventory_status = "host Token missing — owner take-out OK (guest session); non-owner host edit needs re-Host".into();
                    publish_inventory_mirror_from_ui(ui, shared);
                }
                ui.state.set_enter_time_status(status);
                ui.state.room.worlds_waiting_host = true;
                ui.state.room.worlds_host_disconnect = false;
                ui.state.room.worlds_can_host_rescue = true;
                ui.state.room.worlds_seen_frame_tick = None;
                ui.state.room.worlds_last_frame_at = None;
                ui.state.room.worlds_in_room = true;
                ui.state.mark_session_enter_bus_bound();
                ui.state.push_session_enter_log(
                    "Local host joined — next: Manifest seal/publish, then Frame",
                );
                ui.state.open = true;
                ui.state.tab = DashTab::Home;
                ui.state.connection.shell = OnboardingShell::Dash;
                log::info!("start/host session ok; local host up; wanted={wanted}");
            }
            PendingBindSuccess::Join {
                ok_status,
                ok_log,
                can_host_rescue,
                enter_log_detail,
            } => {
                ui.state.room.home_create_open = false;
                ui.state.set_enter_time_status(ok_status);
                ui.state.room.worlds_host_disconnect = false;
                ui.state.room.worlds_seen_frame_tick = None;
                ui.state.room.worlds_last_frame_at = None;
                ui.state.room.worlds_can_host_rescue = can_host_rescue;
                ui.state.room.worlds_in_room = true;
                ui.state.room.home_room_id = shared.get_room_id().to_string();
                ui.state.room.worlds_waiting_host = true;
                ui.state.tab = DashTab::Home;
                ui.state.connection.shell = OnboardingShell::Dash;
                ui.state.open = true;
                ui.state.mark_session_enter_bus_bound();
                ui.state.push_session_enter_log(enter_log_detail);
                log::info!("{ok_log}");
            }
        },
        Err(err) => {
            if pending.stop_host_on_fail {
                stop_supervised_host(shared);
            }
            clear_worlds_session_shell(ui);
            ui.state.connection.home_status = format!("Joined but room bus failed: {err:#}");
            log::warn!("room bus after join/start failed: {err:#}");
            // #434: session aborted — drop stale catalog rows via fresh GET.
            clear_worlds_catalog(ui, shared);
            start_worlds_catalog_refresh(ui, shared, auth_job);
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

fn resolve_session_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        crate::system_ui::DEFAULT_SESSION_NAME.to_string()
    } else {
        trimmed
            .chars()
            .take(crate::system_ui::SESSION_NAME_MAX)
            .collect()
    }
}

fn apply_start_session_result(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    pending_room_bind: &mut Option<PendingRoomBind>,
    room_bind_progress_painted: &mut bool,
    visibility: Result<world::VisibilityEnsure, String>,
    join: Result<(), String>,
) {
    let wanted = ui.state.room.home_access_level.as_str();
    let name = resolve_session_name(&ui.state.room.home_session_name);
    match (&visibility, join) {
        (Ok(world::VisibilityEnsure::Applied), Ok(())) => {
            schedule_binding_room_bus(
                ui,
                pending_room_bind,
                room_bind_progress_painted,
                PendingRoomBind {
                    stop_host_on_fail: true,
                    success: PendingBindSuccess::Host {
                        name,
                        wanted: wanted.to_string(),
                    },
                },
            );
        }
        (Ok(world::VisibilityEnsure::LeftExisting), Ok(())) => {
            // Not owner (PUT 403/404) — never keep a local host, even if a job spawned by mistake.
            stop_supervised_host(shared);
            schedule_binding_room_bus(
                ui,
                pending_room_bind,
                room_bind_progress_painted,
                PendingRoomBind {
                    stop_host_on_fail: false,
                    success: PendingBindSuccess::StartGuestNotOwner {
                        wanted: wanted.to_string(),
                    },
                },
            );
        }
        (vis, Err(err)) => {
            // x00a1: accept/claim failure must drop nominated so Waiting does not auto-retry forever.
            ui.state.room.worlds_nominated_host = false;
            if is_host_authority_conflict(&err) {
                apply_host_authority_conflict(ui, shared, &err);
            } else {
                stop_supervised_host(shared);
                clear_worlds_session_shell(ui);
                ui.state.connection.home_status = match vis {
                    Ok(world::VisibilityEnsure::Applied) => {
                        format!("Access level applied ({wanted}) but join failed: {err}")
                    }
                    Ok(world::VisibilityEnsure::LeftExisting) => {
                        format!("Visibility unchanged (not owner); join failed: {err}")
                    }
                    Err(vis_err) => {
                        format!("Start failed: visibility={vis_err}; join={err}")
                    }
                };
                ui.state.room.worlds_status = ui.state.connection.home_status.clone();
                // x014a: world asked for Terms re-consent — open the prompt (no auto-retry).
                tos_flow::note_join_error(ui, &err);
                log::warn!("start session join failed: {err}");
            }
        }
        // StartSession worker always pairs visibility Err with join Err; keep arm for exhaustiveness.
        (Err(vis_err), Ok(())) => {
            stop_supervised_host(shared);
            clear_worlds_session_shell(ui);
            ui.state.connection.home_status =
                format!("Joined — visibility step failed ({vis_err}); existing ACL");
            ui.state.room.worlds_status = ui.state.connection.home_status.clone();
            log::warn!("unexpected visibility Err + join Ok: {vis_err}");
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

struct JoinUiOpts<'a> {
    ok_status: &'a str,
    ok_log: &'a str,
    /// Worlds / Settings Advanced Join: log wording only (enter always waits for Frame).
    enter_waiting_shell: bool,
    can_host_rescue_on_ok: bool,
}

fn apply_join_result(
    ui: &mut SystemUi,
    pending_room_bind: &mut Option<PendingRoomBind>,
    room_bind_progress_painted: &mut bool,
    join: Result<(), String>,
    opts: JoinUiOpts<'_>,
) {
    match join {
        Ok(()) => {
            let enter_log_detail = if opts.enter_waiting_shell {
                "Ticket OK — waiting Manifest then Frame".to_string()
            } else {
                "Joined — waiting Manifest then Frame".to_string()
            };
            schedule_binding_room_bus(
                ui,
                pending_room_bind,
                room_bind_progress_painted,
                PendingRoomBind {
                    stop_host_on_fail: false,
                    success: PendingBindSuccess::Join {
                        ok_status: opts.ok_status.to_string(),
                        ok_log: opts.ok_log.to_string(),
                        can_host_rescue: opts.can_host_rescue_on_ok,
                        enter_log_detail,
                    },
                },
            );
        }
        Err(err) => {
            if is_host_authority_conflict(&err) {
                // Takeover race while Waiting — keep Waiting shell; access JWT stays.
                // CTA from next session poll only (pending candidate must not flash Takeover).
                ui.state.room.worlds_nominated_host = false;
                ui.state.room.worlds_can_takeover = false;
                ui.state.room.session_enter_active = false;
                ui.state.room.session_enter_close_dash_on_live = false;
                ui.state.connection.home_status =
                    "Takeover lost (409) — another host claimed; wait or retry".into();
                ui.state.room.worlds_status = ui.state.connection.home_status.clone();
                log::warn!("takeover conflict (session kept): {err}");
            } else {
                clear_worlds_session_shell(ui);
                ui.state.connection.home_status = format!("Join failed: {err}");
                ui.state.room.worlds_status = format!("Join failed: {err}");
                // x014a: world asked for Terms re-consent — open the prompt (no auto-retry).
                tos_flow::note_join_error(ui, &err);
                log::warn!("join failed (session kept): {err}");
            }
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

/// How local host spawn claims compute-host authority (x0080).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostStartKind {
    /// Owner create/PUT path (Organizing / Host Rescue as owner).
    Owner,
    /// CAS takeover while dormant / lease-expired.
    Takeover,
    /// Handover candidate — must `accept_handover` before host Token (x00a1).
    Nominated,
}

/// Worlds Host / Host Rescue / Takeover path (leave → spawn → rejoin).
fn start_worlds_host(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    room_id: String,
    kind: HostStartKind,
) {
    if auth_job.is_some() {
        ui.state.room.worlds_status = "Auth busy…".into();
        ui.rebuild();
        return;
    }
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Select a room to host".into();
        ui.rebuild();
        return;
    }
    let (access, access_expires_in) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.access_expires_in_remaining()))
        .unwrap_or((None, None));
    let Some(access) = access else {
        ui.state.room.worlds_status = "Sign in before hosting".into();
        ui.rebuild();
        return;
    };
    let level = ui.state.room.home_access_level;
    // Host / Rescue / Takeover never intend to create a room; if the row is gone and the POST
    // creates it anyway, it is `all_ages` regardless of any stale picker state (x0148).
    let rating = crate::prefs::content_rating::ContentRating::AllAges;
    // MVP vs slice: leave → spawn → rejoin (not stay-joined rescue).
    leave_room(shared, zenoh);
    shared.set_room_id(Arc::<str>::from(room_id.as_str()));
    ui.state.room.home_room_id = room_id;
    clear_worlds_session_shell(ui);
    let shared_job = Arc::clone(shared);
    begin_enter_ui(
        ui,
        &format!("Starting host ({})…", level.as_str()),
        "Ensuring room visibility…",
    );
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        send_enter_progress(
            &tx,
            &shared_job,
            epoch,
            0.15,
            "Ensuring room…",
            "PUT/create room visibility",
        );
        let world_url = shared_job.get_world_url();
        let room_id = shared_job.get_room_id();
        let visibility =
            world::ensure_room_visibility(&world_url, room_id.as_ref(), &access, level, rating)
                .map_err(|e| format!("{e:#}"));
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        let claim = match kind {
            HostStartKind::Owner => match &visibility {
                Ok(world::VisibilityEnsure::Applied) => {
                    // Explicit reclaim only when another sub holds claim/candidate.
                    // Self live/claimed: keep overlay (#308) — do not wipe via handover(nil).
                    let local_sub = shared_job
                        .auth
                        .lock()
                        .ok()
                        .and_then(|g| g.local_sub.clone());
                    // Only clear dormant claims / pending candidates. Live hosts
                    // (incl. #445 nominate-while-active) stay fail-closed — do not wipe.
                    let need_reclaim = world::get_room(&world_url, &access, room_id.as_ref())
                        .ok()
                        .zip(local_sub)
                        .is_some_and(|(summary, me)| {
                            // Live (self or other, incl. #445 nominate-pending): do not wipe.
                            if summary.state == "active" {
                                return false;
                            }
                            let other_claimed_dormant = summary
                                .active_host_sub
                                .as_deref()
                                .is_some_and(|h| h != me.as_str());
                            let other_cand = summary
                                .handover_candidate_sub
                                .as_deref()
                                .is_some_and(|c| c != me.as_str());
                            // Self claimed-dormant + other candidate still needs cancel.
                            other_claimed_dormant || other_cand
                        });
                    if need_reclaim {
                        send_enter_progress(
                            &tx,
                            &shared_job,
                            epoch,
                            0.28,
                            "Reclaiming host…",
                            "POST /rooms/:id/handover target_sub=null",
                        );
                        world::handover(&world_url, &access, room_id.as_ref(), None)
                            .map(|_| ())
                            .map_err(|e| format!("{e:#}"))
                    } else {
                        Ok(())
                    }
                }
                Ok(world::VisibilityEnsure::LeftExisting) => {
                    Err("cannot host: not room owner (visibility unchanged)".into())
                }
                Err(e) => Err(e.clone()),
            },
            HostStartKind::Takeover => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.28,
                    "Claiming host…",
                    "POST /rooms/:id/takeover",
                );
                world::takeover(&world_url, &access, room_id.as_ref())
                    .map(|_| ())
                    .map_err(|e| format!("{e:#}"))
            }
            HostStartKind::Nominated => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.28,
                    "Accepting handover…",
                    "POST /rooms/:id/handover/accept",
                );
                // #308: skip re-accept when claim TTL still holds (same helper as Waiting CTA).
                let local_sub = shared_job
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.local_sub.clone());
                let already_claimed = local_sub.as_ref().is_some_and(|sub| {
                    world::get_room(&world_url, &access, room_id.as_ref())
                        .ok()
                        .is_some_and(|s| world::waiting_claimed_by_local(&s, sub))
                });
                if already_claimed {
                    Ok(())
                } else {
                    world::accept_handover(&world_url, &access, room_id.as_ref())
                        .map(|_| ())
                        .map_err(|e| format!("{e:#}"))
                }
            }
        };
        let mut host_started = false;
        let join = match claim {
            Ok(()) => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.40,
                    "Starting local host…",
                    "Spawning host-server (cargo run can take a while)",
                );
                match shared_job.host_supervisor.ensure_running_for_room(
                    room_id.as_ref(),
                    Some(access.as_str()),
                    access_expires_in,
                ) {
                    Ok(()) => {
                        host_started = true;
                        send_enter_progress(
                            &tx,
                            &shared_job,
                            epoch,
                            0.72,
                            "Joining room…",
                            "host-server ready — fetching Room Token",
                        );
                        if !shared_job.auth_work_is_current(epoch) {
                            // Stale: Leave keeps host; do not stop a possible re-Host.
                            Err("host start aborted: signed out".into())
                        } else {
                            match join_room_with_access(&shared_job, &access, epoch) {
                                Ok(()) => {
                                    if let Err(err) =
                                        install_host_inventory_token(&shared_job, &access)
                                    {
                                        log::warn!(
                                            "host inventory Token after Host join failed: {err:#}"
                                        );
                                    }
                                    Ok(())
                                }
                                Err(e) => Err(format!("{e:#}")),
                            }
                        }
                    }
                    Err(err) => Err(format!("local host-server start failed: {err:#}")),
                }
            }
            Err(err) => Err(err),
        };
        if join.is_err() && host_started {
            stop_host_if_job_current(&shared_job, epoch);
        }
        if join.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.85,
                "Binding session…",
                "Room Token OK — opening Zenoh bus",
            );
        }
        // Non-owner Takeover/Nominated often get LeftExisting on visibility PUT; UI Host path
        // still needs Applied once claim+join succeeded (x0080).
        let visibility = match kind {
            HostStartKind::Owner => visibility,
            HostStartKind::Takeover | HostStartKind::Nominated if join.is_ok() => {
                Ok(world::VisibilityEnsure::Applied)
            }
            HostStartKind::Takeover | HostStartKind::Nominated => visibility,
        };
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::StartSession { visibility, join });
        }
        // Stale: Leave/Logout already bumped epoch and owns teardown — do not stop a newer host.
    });
}

/// Load Worlds catalog into `ui.state.room.worlds_rooms` (MainHub Participation / Dash Worlds).
pub(super) fn start_worlds_catalog_refresh(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if ui.state.room.tos_reconsent.is_some() {
        // x014a: keep the auth slot free for the Terms prompt (its fetch / agree run there) and
        // do not overwrite its status; the catalog reloads on the next refresh after the prompt.
        return;
    }
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.room.worlds_status = "Sign in to load Worlds".into();
        ui.rebuild();
        return;
    };
    if auth_job.is_some() {
        ui.state.room.worlds_status = "Auth busy…".into();
        ui.rebuild();
        return;
    }
    // x0080: Participation = Public active sessions; Organizing = mine (incl. dormant).
    ui.state.room.worlds_mine_only = ui.state.main_hub_tab == MainHubTab::Organizing;
    let mine = ui.state.room.worlds_mine_only;
    let shared_job = Arc::clone(shared);
    ui.state.room.worlds_status = if mine {
        "Loading my worlds…".into()
    } else {
        "Loading public sessions…".into()
    };
    publish_worlds_mirror_from_ui(ui, shared);
    ui.rebuild();
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let world_url = shared_job.get_world_url();
        // x0148: second layer after world's catalog filter (fail-closed on missing claim).
        let tier = crate::api::jwt_sub::age_tier_unverified(&access);
        let result = world::list_rooms(&world_url, &access, mine)
            .map(|mut rooms| {
                world::retain_rooms_for_tier(&mut rooms, tier);
                rooms
            })
            .map_err(|e| format!("{e:#}"));
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::WorldsList {
                result,
                mine_only: mine,
            });
        }
    });
}

/// Step1 / Settings Apply: retarget endpoints + drop stale Zenoh so the next join uses
/// the new cluster. When a login session exists (Settings switch · x0129), clear tokens
/// and remember-me so re-auth targets the new Auth URL (no hot-swap).
pub(super) fn apply_operator_endpoints(
    ui: &mut SystemUi,
    shared: &SharedState,
    zenoh: &mut Option<zenoh::Session>,
) {
    if ui.state.connection.operator == OperatorKind::Federation {
        return;
    }
    let had_access = shared
        .auth
        .lock()
        .ok()
        .is_some_and(|g| g.access_token.is_some());
    let custom_ep = ui.state.custom_endpoints();
    let ep = endpoints_for(
        ui.state.connection.operator,
        &ui.state.connection.custom_host,
        ui.state.connection.custom_endpoints_manual,
        &custom_ep,
    );
    shared.apply_endpoints(&ep);
    // A Terms prompt belongs to the previous auth server / account (x014a).
    ui.state.room.tos_reconsent = None;
    // Drop any pre-join / stale session so join opens the new endpoint.
    close_zenoh(zenoh);
    shared
        .room_bus_started
        .store(false, std::sync::atomic::Ordering::SeqCst);
    if had_access {
        if let Ok(mut gate) = shared.auth.lock() {
            gate.clear_session();
        }
        let key = prefs::operator::clear_session_rmw();
        prefs::operator::delete_refresh_vault_key(key, &crate::api::refresh_vault::OsRefreshVault);
    }
    // A different operator is a different account namespace: local voice policy and report drafts
    // do not carry over, signed in or not (x0151).
    shared.voice.on_sign_out();
    let operator = ui.state.connection.operator;
    let custom_host = ui.state.connection.custom_host.clone();
    let custom_manual = ui.state.connection.custom_endpoints_manual;
    // RMW under prefs lock — must not resurrect a cleared refresh_vault_key.
    prefs::operator::update_prefs(|prefs| {
        prefs.operator_chosen = true;
        prefs.operator = operator;
        prefs.custom_host = custom_host.clone();
        // Individual mode is Custom-only; Official must not leave the flag set (x0127).
        prefs.custom_endpoints_manual = operator == OperatorKind::Custom && custom_manual;
        prefs.apply_endpoints(&ep);
        // Recent history (x0128): Custom only; FRICK public stays a preset row.
        if operator == OperatorKind::Custom {
            let name = prefs::operator::display_name_for_connection(&custom_host, &ep);
            prefs.upsert_recent_profile(name, &ep);
        }
    });
    ui.state.reload_connection_profiles();
    log::info!(
        "operator endpoints applied: auth={} world={} zenoh={}",
        ep.auth_url,
        ep.world_url,
        ep.zenoh_connect
    );
}

/// x0068 / #525: while joined, reopen + rebind the room bus when mTLS PEMs rotated
/// (`mtls_reopen_pending`) **or** the held session is already closed.
///
/// Name keeps the historical mTLS entry point; closed-session recovery and Err retry
/// (pending restored after `Some(closed)` failure) share this poll. Join-time `None`
/// is not treated as dead here — deferred bind owns that slot until first open.
pub(super) fn poll_mtls_reopen(shared: &Arc<SharedState>, zenoh: &mut Option<zenoh::Session>) {
    let joined = shared
        .auth
        .lock()
        .ok()
        .map(|g| g.is_joined())
        .unwrap_or(false);
    if !joined {
        return;
    }
    let mtls_pending = shared
        .mtls_reopen_pending
        .load(std::sync::atomic::Ordering::SeqCst);
    // Only `Some(closed)` — not bare `None`. Join leaves `None` until deferred bind
    // paints "Binding…"; treating None as dead would race that path every frame.
    // Failed closed-recovery restores `mtls_reopen_pending` so retry still works after
    // `close_zenoh` left None (see `bind_room_after_join`).
    let session_closed = zenoh.as_ref().is_some_and(zenoh::Session::is_closed);
    if !mtls_pending && !session_closed {
        return;
    }
    match bind_room_after_join(shared, zenoh) {
        Ok(()) => {
            if mtls_pending {
                log::info!("mTLS refresh: Zenoh reopened + room bus rebound");
            } else {
                log::info!("zenoh closed while joined: session reopened + room bus rebound");
            }
        }
        // pending restore is owned by bind_room_after_join (leave_room clears it).
        Err(err) => log::warn!("zenoh reopen while joined failed (will retry): {err:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        create_rating_for, prepare_worlds_peer_ui, resolve_create_rating,
        worlds_list_matches_hub_tab,
    };
    use crate::prefs::content_rating::{AgeTier, ContentRating};
    use crate::system_ui::{
        DashTab, MainHubTab, OnboardingShell, SystemUi, UiAction, WorldsPeerRequest,
    };

    #[test]
    fn login_401_message_is_actionable_and_hides_url() {
        let resp = ureq::Response::new(401, "Unauthorized", "").expect("response");
        let err = anyhow::Error::new(ureq::Error::Status(401, resp)).context("auth login failed");
        let msg = super::login_failure_message(&err);
        assert!(msg.contains("wrong username/email or password"), "{msg}");
        assert!(msg.contains("no in-app reset"), "{msg}");
        assert!(!msg.contains("http"), "{msg}");
    }

    #[test]
    fn login_non_401_keeps_raw_error_chain() {
        let resp = ureq::Response::new(500, "Server Error", "").expect("response");
        let err = anyhow::Error::new(ureq::Error::Status(500, resp)).context("auth login failed");
        let msg = super::login_failure_message(&err);
        assert!(msg.contains("auth login failed"), "{msg}");
    }

    fn token_for_tier(tier: &str) -> String {
        // {"sub":"u","age_tier":"adult"} / {"sub":"u","age_tier":"minor"}
        let payload = match tier {
            "adult" => "eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJhZHVsdCJ9",
            _ => "eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJtaW5vciJ9",
        };
        format!("eyJhbGciOiJub25lIn0.{payload}.sig")
    }

    #[test]
    fn x0148_create_rating_requires_open_panel_and_clamps_to_tier() {
        // Panel closed → all_ages even for an adult selection.
        assert_eq!(
            resolve_create_rating(false, ContentRating::Nsfw, AgeTier::Adult),
            ContentRating::AllAges
        );
        // Panel open: adult keeps the pick, minor is clamped.
        assert_eq!(
            resolve_create_rating(true, ContentRating::AdultSocial, AgeTier::Adult),
            ContentRating::AdultSocial
        );
        assert_eq!(
            resolve_create_rating(true, ContentRating::Nsfw, AgeTier::Minor),
            ContentRating::AllAges
        );
    }

    #[test]
    fn x0148_create_rating_for_reads_panel_state_and_token_tier() {
        let mut ui = SystemUi::new();
        ui.state.room.home_content_rating = ContentRating::Nsfw;
        let adult = token_for_tier("adult");
        let minor = token_for_tier("minor");

        // Create panel not open (Settings Advanced Start / Worlds Host path).
        ui.state.room.home_create_open = false;
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::Dash;
        assert_eq!(create_rating_for(&ui, &adult), ContentRating::AllAges);

        // Open panel on Home / Dash → adult pick is sent; minor token clamps it.
        ui.state.room.home_create_open = true;
        assert_eq!(create_rating_for(&ui, &adult), ContentRating::Nsfw);
        assert_eq!(create_rating_for(&ui, &minor), ContentRating::AllAges);
        assert_eq!(create_rating_for(&ui, "garbage"), ContentRating::AllAges);

        // Panel flag lingering while another tab / shell is showing → not a create.
        ui.state.tab = DashTab::Settings;
        assert_eq!(create_rating_for(&ui, &adult), ContentRating::AllAges);
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        assert_eq!(create_rating_for(&ui, &adult), ContentRating::AllAges);
    }

    #[test]
    fn first_live_frame_keeps_dash_open_after_user_esc_toggle() {
        let mut ui = SystemUi::new();
        ui.state.begin_session_enter("Joining…");
        ui.state.open = true;
        assert!(ui.state.room.session_enter_close_dash_on_live);

        // Esc during enter: user owns open/closed (#446).
        ui.toggle();
        assert!(!ui.state.open);
        assert!(!ui.state.room.session_enter_close_dash_on_live);
        assert!(ui.state.room.session_enter_active);

        ui.toggle();
        assert!(ui.state.open);

        let close_dash = ui.state.room.session_enter_close_dash_on_live;
        ui.state.end_session_enter();
        if close_dash {
            ui.state.open = false;
        }
        assert!(ui.state.open, "Live must not clobber Esc-opened dash");
        assert!(!ui.state.room.session_enter_active);
    }

    #[test]
    fn first_live_frame_auto_closes_enter_owned_dash() {
        let mut ui = SystemUi::new();
        ui.state.begin_session_enter("Joining…");
        ui.state.open = true;

        let close_dash = ui.state.room.session_enter_close_dash_on_live;
        ui.state.end_session_enter();
        if close_dash {
            ui.state.open = false;
        }
        assert!(!ui.state.open);
        assert!(!ui.state.room.session_enter_active);
    }

    #[test]
    fn session_enter_waits_for_local_user_root_or_presence_grace() {
        let t0 = std::time::Instant::now();
        // Before any Frame arrives, never close even if user_root were somehow set.
        assert!(!super::should_finish_session_enter(
            None,
            alchemy_protocol::USER_ROOT_ENTITY_FIRST,
            t0
        ));
        // Frame arrived, Presence not yet assigned: keep enter overlay up within grace.
        assert!(!super::should_finish_session_enter(
            Some(t0),
            crate::scene::LOCAL_USER_ROOT_UNSET,
            t0 + std::time::Duration::from_millis(50)
        ));
        // Presence assigned `local_user_root`: finish immediately so WASD moves camera + body.
        assert!(super::should_finish_session_enter(
            Some(t0),
            alchemy_protocol::USER_ROOT_ENTITY_FIRST,
            t0 + std::time::Duration::from_millis(50)
        ));
        // Spectator / full-room fallback: finish once Presence grace elapses.
        assert!(super::should_finish_session_enter(
            Some(t0),
            crate::scene::LOCAL_USER_ROOT_UNSET,
            t0 + super::SESSION_ENTER_PRESENCE_GRACE
        ));
    }

    #[test]
    fn worlds_list_tab_match_rejects_cross_tab_payload() {
        assert!(worlds_list_matches_hub_tab(false, false));
        assert!(worlds_list_matches_hub_tab(true, true));
        assert!(!worlds_list_matches_hub_tab(true, false));
        assert!(!worlds_list_matches_hub_tab(false, true));
    }

    #[test]
    fn worlds_peer_refresh_sets_hub_tab_and_action() {
        let mut ui = SystemUi::new();
        let action =
            prepare_worlds_peer_ui(&mut ui, &WorldsPeerRequest::Refresh { mine_only: true });
        assert_eq!(action, Some(UiAction::WorldsRefresh));
        assert!(ui.state.room.worlds_mine_only);
        assert_eq!(ui.state.main_hub_tab, MainHubTab::Organizing);
    }

    #[test]
    fn worlds_peer_join_guest_copies_selection() {
        let mut ui = SystemUi::new();
        ui.state.room.worlds_rooms = vec![(
            "room-1".into(),
            "public".into(),
            "joinable".into(),
            String::new(),
        )];
        let action = prepare_worlds_peer_ui(
            &mut ui,
            &WorldsPeerRequest::JoinGuest {
                room_id: "room-1".into(),
            },
        );
        assert_eq!(action, Some(UiAction::WorldsJoinGuest));
        assert_eq!(ui.state.room.worlds_selected.as_deref(), Some("room-1"));
    }

    #[test]
    fn worlds_peer_kick_copies_target_sub() {
        let mut ui = SystemUi::new();
        let action = prepare_worlds_peer_ui(
            &mut ui,
            &WorldsPeerRequest::Kick {
                target_sub: " bad-sub ".into(),
            },
        );
        assert_eq!(action, Some(UiAction::RoomKick));
        assert_eq!(ui.state.room_kick_sub, "bad-sub");
    }

    #[test]
    fn register_client_gate_requires_email() {
        use crate::system_ui::HomeField;
        let miss = super::register_client_gate("alice", "", "Password1", "2000-01-01");
        assert_eq!(miss, Some((HomeField::Email, "Email is required".into())));
        assert!(super::register_client_gate("alice", "a@b.c", "Password1", "2000-01-01").is_none());
    }

    #[test]
    fn resolve_session_name_falls_back_to_default_when_blank() {
        assert_eq!(
            super::resolve_session_name(""),
            crate::system_ui::DEFAULT_SESSION_NAME
        );
        assert_eq!(
            super::resolve_session_name("   \t  "),
            crate::system_ui::DEFAULT_SESSION_NAME
        );
        assert_eq!(super::resolve_session_name("  My World  "), "My World");
        let long = "あ".repeat(crate::system_ui::SESSION_NAME_MAX + 5);
        assert_eq!(
            super::resolve_session_name(&long).chars().count(),
            crate::system_ui::SESSION_NAME_MAX
        );
    }
}
