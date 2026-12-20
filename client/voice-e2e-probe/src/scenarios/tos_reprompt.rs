//! Phase 2b scenario 8: ToS version bump on `auth` then `world` — stale accept 409, Room Token
//! 403 `tos_reconsent_required`, clip-less voice report still works, explicit accept re-issues JWT.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use alchemy_protocol::wire_crypto::generate_signing_key;
use anyhow::{bail, ensure, Context, Result};

use crate::http::{
    compose_cmd, create_room, fetch_room_token, fetch_tos, login, peek_claim, post_tos,
    register_user, submit_empty_report, token_status, unique_suffix, wait_http_ok, Config,
    ReportOutcome,
};

pub(crate) fn run_tos_reprompt_scenario(cfg: &Config) -> Result<()> {
    let _ = compose_cmd(&["ps"])?;

    // Restore on failure paths; the success path restores explicitly below (once).
    struct Restore<'a> {
        cfg: &'a Config,
        done: &'a AtomicBool,
    }
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            if self.done.swap(true, Ordering::AcqRel) {
                return;
            }
            if let Err(err) = restore_builtin_tos(self.cfg) {
                log::error!("scenario 8: failed to restore built-in ToS: {err:#}");
            }
        }
    }
    let restored = AtomicBool::new(false);
    let _restore = Restore {
        cfg,
        done: &restored,
    };

    // Dedicated user so seed alice/bob ToS rows stay on A for re-runs against a kept stack.
    // Username: `[a-zA-Z0-9_]{3,20}` — strip separators from the run suffix.
    let suffix: String = unique_suffix()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let user = format!("t{suffix}");
    ensure!(
        (3..=20).contains(&user.len()),
        "scenario 8: generated username length out of range"
    );
    register_user(&cfg.auth_url, &user, &cfg.password)?;
    let access = login(&cfg.auth_url, &user, &cfg.password)?;
    let shown_a = fetch_tos(&cfg.auth_url, &access)?;
    ensure!(
        !shown_a.tos_version.is_empty() && shown_a.tos_url.contains(&shown_a.tos_version),
        "scenario 8: published ToS pair is inconsistent"
    );

    let room = format!("tos{}", &suffix[..6.min(suffix.len())]);
    create_room(&cfg.world_url, &access, &room)?;
    let signer = generate_signing_key();
    let (code, _) = token_status(
        &cfg.world_url,
        &room,
        &access,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 201 || code == 200,
        "scenario 8: pre-bump token issue failed ({code})"
    );
    // Shared issuance for a later clip-less report: mint a guest Token for bob in the same room
    // *before* the ToS bump (reconsent blocks new Tokens).
    let bob_access = login(&cfg.auth_url, "bob", &cfg.password)?;
    let bob_signer = generate_signing_key();
    let bob_token = fetch_room_token(
        &cfg.world_url,
        &room,
        &bob_access,
        &bob_signer.verifying_key().to_bytes(),
        None,
    )?;
    let reporter_token = fetch_room_token(
        &cfg.world_url,
        &room,
        &access,
        &signer.verifying_key().to_bytes(),
        None,
    )?;
    ensure!(
        bob_token.room_key_epoch == reporter_token.room_key_epoch,
        "scenario 8: reporter/bob issued under different epochs"
    );
    let target_sub = bob_token.sub;

    let version_b = format!("{}-b", shown_a.tos_version);
    let url_b = format!("https://alchemy.frick-eldy.com/terms/{version_b}");
    log::info!("scenario 8: publishing ToS {version_b} (auth then world) …");

    // Auth first (publish order), then world — recreate keeps the postgres volume.
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "auth"])?;
        cmd.env("TOS_VERSION", &version_b);
        cmd.env("TOS_URL", &url_b);
        // Clear world override for auth recreate.
        cmd.env_remove("WORLD_REQUIRED_TOS_VERSION");
        let status = cmd.status().context("recreate auth")?;
        ensure!(status.success(), "recreate auth failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.auth_url.trim_end_matches('/')),
        "auth",
        Duration::from_secs(180),
    )?;
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "world"])?;
        cmd.env("WORLD_REQUIRED_TOS_VERSION", &version_b);
        // Keep auth's published pair visible to the new world process env is independent.
        cmd.env("TOS_VERSION", &version_b);
        cmd.env("TOS_URL", &url_b);
        let status = cmd.status().context("recreate world")?;
        ensure!(status.success(), "recreate world failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.world_url.trim_end_matches('/')),
        "world",
        Duration::from_secs(180),
    )?;

    // Stale accept of A → 409 with B (history unchanged).
    let (code, stale, _) = post_tos(&cfg.auth_url, &access, &shown_a.tos_version)?;
    ensure!(code == 409, "scenario 8: stale accept want 409, got {code}");
    let stale = stale.context("scenario 8: 409 without tos body")?;
    ensure!(
        stale.tos_version == version_b && stale.tos_url == url_b,
        "scenario 8: 409 body is not B ({:?})",
        stale.tos_version
    );

    // Old JWT cannot mint Room Tokens.
    let (code, err) = token_status(
        &cfg.world_url,
        &room,
        &access,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 403,
        "scenario 8: old JWT token issue want 403, got {code}"
    );
    ensure!(
        err.as_deref() == Some("tos_reconsent_required"),
        "scenario 8: want tos_reconsent_required, got {err:?}"
    );

    // Showing B alone must not mint tokens (no auto-accept). Re-login must still carry A.
    let shown_b = fetch_tos(&cfg.auth_url, &access)?;
    ensure!(
        shown_b.tos_version == version_b,
        "scenario 8: GET /tos did not show B"
    );
    let access_after_show = login(&cfg.auth_url, &user, &cfg.password)?;
    let claim_after_show = peek_claim(&access_after_show, "tos_version")?;
    ensure!(
        claim_after_show == shown_a.tos_version,
        "scenario 8: re-login after showing B carries {claim_after_show}, want {}",
        shown_a.tos_version
    );
    let (code, _) = token_status(
        &cfg.world_url,
        &room,
        &access_after_show,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 403,
        "scenario 8: token issue succeeded before accepting B ({code})"
    );

    // Clip-less report still works under reconsent wait (completion condition 8).
    let rid = format!("tos-report-{suffix}");
    match submit_empty_report(&cfg.world_url, &access, &room, &target_sub, &rid)? {
        ReportOutcome::Created(r) if !r.has_clip => {}
        ReportOutcome::Created(_) => bail!("scenario 8: empty report stored a clip"),
        ReportOutcome::Refused(code, err) => {
            bail!("scenario 8: empty report refused during reconsent ({code} {err})")
        }
    }

    // Explicit accept of B → new JWT → tokens work again.
    let (code, _, new_access) = post_tos(&cfg.auth_url, &access, &version_b)?;
    ensure!(
        code == 200 || code == 201,
        "scenario 8: accept B want 2xx, got {code}"
    );
    let new_access = new_access.context("scenario 8: accept B without access_token")?;
    let (code, _) = token_status(
        &cfg.world_url,
        &room,
        &new_access,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 200 || code == 201,
        "scenario 8: token issue after accept B failed ({code})"
    );

    // Explicit restore must succeed for a green run; mark done so Drop does not recreate again.
    restore_builtin_tos(cfg)?;
    restored.store(true, Ordering::Release);
    let alice_access = login(&cfg.auth_url, "alice", &cfg.password)?;
    let info = fetch_tos(&cfg.auth_url, &alice_access)?;
    ensure!(
        info.tos_version == "2026-07-03",
        "scenario 8: built-in ToS not restored (got {})",
        info.tos_version
    );
    log::info!("scenario 8 ok: stale→409 B, tokens 403, empty report ok, accept B remints");
    Ok(())
}

fn restore_builtin_tos(cfg: &Config) -> Result<()> {
    log::info!("scenario 8: restoring built-in ToS on auth/world …");
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "auth"])?;
        cmd.env("TOS_VERSION", "");
        cmd.env("TOS_URL", "");
        let status = cmd.status().context("restore auth tos")?;
        ensure!(status.success(), "restore auth failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.auth_url.trim_end_matches('/')),
        "auth",
        Duration::from_secs(180),
    )?;
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "world"])?;
        cmd.env("WORLD_REQUIRED_TOS_VERSION", "");
        cmd.env("TOS_VERSION", "");
        cmd.env("TOS_URL", "");
        let status = cmd.status().context("restore world tos")?;
        ensure!(status.success(), "restore world failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.world_url.trim_end_matches('/')),
        "world",
        Duration::from_secs(180),
    )?;
    Ok(())
}
