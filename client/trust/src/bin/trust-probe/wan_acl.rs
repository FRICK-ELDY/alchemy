//! WAN guest ACL non-delivery probes (4a–4c: sim/manifest, frame/cell, sim_state) and observer lifecycle.

use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::TrustWatermarks;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, SigningKey};
use alchemy_protocol::{frame_cell_key, input_key, sim_state_key, InputEvent, Message};
use anyhow::{anyhow, bail, Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::auth::{fetch_room_token, login, RoomBundle, TempPemPair};
use crate::wan_edit_audio::run_lod_edit_audio_suite;

pub(crate) struct WanProbeEnv<'a> {
    pub(crate) world_url: &'a str,
    pub(crate) auth_url: &'a str,
    pub(crate) zenoh_connect: &'a str,
    pub(crate) user: &'a str,
    pub(crate) password: &'a str,
    pub(crate) room_a: &'a str,
    pub(crate) room_b: &'a str,
    pub(crate) timeout_secs: u64,
}

pub(crate) fn is_acl_deny_err(err: &dyn std::fmt::Display) -> bool {
    let msg = format!("{err:#}").to_lowercase();
    [
        "unauthor",
        "denied",
        "forbidden",
        "not allowed",
        "acl",
        "reject",
        "insufficient",
        "permission",
    ]
    .iter()
    .any(|needle| msg.contains(needle))
}

pub(crate) fn run_guest_acl_and_edit_suite(
    env: &WanProbeEnv<'_>,
    session: &zenoh::Session,
    key_a: &SigningKey,
    bundle_a: &RoomBundle,
    manifest_k: &str,
    snapshot: &TrustWatermarks,
) -> Result<()> {
    // 4) Guest sim put ingress must not reach peer guests (x0067 / P1-4).
    // Zenoh put.wait() often returns Ok even when ACL drops ingress — assert non-delivery.
    // Observe window is a slice of E2E_TIMEOUT_SECS (not a fixed 3s).
    const GUEST_SIM_PUT_PROBE: &[u8] = b"guest-sim-put-probe";
    let observe_secs = env.timeout_secs.clamp(3, 15);
    let key_obs = generate_signing_key();
    let eph_obs = zenoh_connect::EphemeralMtlsIdentity::generate().context("CSR guest observer")?;
    let access_obs = login(env.auth_url, env.user, env.password)?;
    let bundle_obs = fetch_room_token(
        env.world_url,
        env.room_a,
        &access_obs,
        "guest",
        &public_key_bytes(&key_obs),
        Some(&eph_obs.csr_pem),
    )?;
    let mtls_obs = bundle_obs
        .mtls
        .as_ref()
        .ok_or_else(|| anyhow!("observer guest token missing mtls"))?;
    let obs_pems = TempPemPair::write(&mtls_obs.client_cert_pem, eph_obs.private_key_pem())?;
    {
        let obs_session = zenoh_connect::open_client_mtls(
            env.zenoh_connect,
            obs_pems.cert.to_str().context("obs cert path utf8")?,
            obs_pems.key.to_str().context("obs key path utf8")?,
        )
        .context("open guest observer mTLS")?;
        let obs_sub = obs_session
            .declare_subscriber(manifest_k.to_string())
            .wait()
            .map_err(|e| anyhow!("observer subscribe manifest: {e}"))?;
        // Nudge host republish via presence join (ACL allows guest input put).
        let obs_input_k = input_key(env.room_a, &bundle_obs.wire_cap);
        let mut obs_event = InputEvent {
            room_token: bundle_obs.token.clone(),
            client_time_ms: Instant::now().elapsed().as_millis() as u64,
            move_x: 0.0,
            move_y: 0.0,
            move_z: 0.0,
            buttons: 0,
            grab_entity_id: 0,
            aim_x: 0.0,
            aim_y: 1.6,
            aim_z: 0.0,
            leave: false,
            session_pub: public_key_bytes(&key_obs),
            intent_seq: 1,
            intent_sig: vec![],
            ..Default::default()
        };
        alchemy_protocol::wire_crypto::sign_input(&key_obs, &mut obs_event);
        let obs_env = wire_aead::seal(
            &bundle_obs.room_key,
            env.room_a,
            0,
            AeadKind::Input,
            &obs_event.encode_to_vec(),
        )
        .map_err(|e| anyhow!("seal observer input: {e}"))?;
        obs_session
            .put(&obs_input_k, obs_env)
            .timestamp(obs_session.new_timestamp())
            .wait()
            .map_err(|e| anyhow!("observer put input (liveness nudge): {e}"))?;
        // Positive liveness: observer must see at least one host Manifest before probe put.
        let alive_deadline = Instant::now() + Duration::from_secs(env.timeout_secs);
        let mut saw_host_sample = false;
        while Instant::now() < alive_deadline {
            if let Ok(Some(sample)) = obs_sub.try_recv() {
                let bytes: ZBytes = sample.payload().clone();
                if bytes.to_bytes().as_ref() != GUEST_SIM_PUT_PROBE {
                    saw_host_sample = true;
                    break;
                }
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
        if !saw_host_sample {
            bail!(
                "guest observer saw no host Manifest within {}s; \
                 cannot trust sim-put non-delivery check",
                env.timeout_secs
            );
        }
        log::info!("guest observer live (received host Manifest)");
        match session.put(manifest_k, GUEST_SIM_PUT_PROBE).wait() {
            Ok(()) => log::info!(
                "guest sim put returned Ok (Zenoh may still drop ACL ingress; checking peer)"
            ),
            Err(err) => {
                if is_acl_deny_err(&err) {
                    log::info!("guest sim put returned ACL-like Err: {err}");
                } else {
                    bail!(
                        "guest sim put failed unexpectedly (not ACL-like; got: {err:#}); \
                         session/router may be dead — refusing non-delivery green"
                    );
                }
            }
        }
        let observe_deadline = Instant::now() + Duration::from_secs(observe_secs);
        while Instant::now() < observe_deadline {
            if let Ok(Some(sample)) = obs_sub.try_recv() {
                let bytes: ZBytes = sample.payload().clone();
                if bytes.to_bytes().as_ref() == GUEST_SIM_PUT_PROBE {
                    bail!(
                        "guest put on sim/manifest was delivered to peer guest \
                         (WAN ACL ingress drop failed)"
                    );
                }
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
        log::info!(
            "guest sim put not delivered to peer guest (ACL ingress drop ok; observe={observe_secs}s)"
        );

        // 4b) Guest cell-frame put must not reach peer (x0108 / ACL frame/cell/* ingress).
        const GUEST_CELL_PUT_PROBE: &[u8] = b"guest-cell-put-probe";
        let cell_k = frame_cell_key(env.room_a, &bundle_a.wire_cap, 0, 0, 0);
        let obs_cell_sub = obs_session
            .declare_subscriber(cell_k.clone())
            .wait()
            .map_err(|e| anyhow!("observer subscribe cell: {e}"))?;
        // Positive liveness: wait for any host cell sample (dual-publish) or timeout-nudge.
        let cell_alive_deadline = Instant::now() + Duration::from_secs(env.timeout_secs.min(20));
        let mut saw_host_cell = false;
        while Instant::now() < cell_alive_deadline {
            if let Ok(Some(sample)) = obs_cell_sub.try_recv() {
                let bytes: ZBytes = sample.payload().clone();
                if bytes.to_bytes().as_ref() != GUEST_CELL_PUT_PROBE {
                    saw_host_cell = true;
                    break;
                }
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
        if !saw_host_cell {
            log::warn!(
                "observer saw no host cell Frame before guest cell put probe; \
                 continuing non-delivery check (host may be idle)"
            );
        } else {
            log::info!("guest observer live on cell key (received host cell sample)");
        }
        match session.put(&cell_k, GUEST_CELL_PUT_PROBE).wait() {
            Ok(()) => log::info!(
                "guest cell put returned Ok (Zenoh may still drop ACL ingress; checking peer)"
            ),
            Err(err) => {
                if is_acl_deny_err(&err) {
                    log::info!("guest cell put returned ACL-like Err: {err}");
                } else {
                    bail!(
                        "guest cell put failed unexpectedly (not ACL-like; got: {err:#}); \
                         session/router may be dead — refusing non-delivery green"
                    );
                }
            }
        }
        let cell_observe_deadline = Instant::now() + Duration::from_secs(observe_secs);
        while Instant::now() < cell_observe_deadline {
            if let Ok(Some(sample)) = obs_cell_sub.try_recv() {
                let bytes: ZBytes = sample.payload().clone();
                if bytes.to_bytes().as_ref() == GUEST_CELL_PUT_PROBE {
                    bail!(
                        "guest put on frame/cell was delivered to peer guest \
                         (WAN ACL ingress drop failed; x0108)"
                    );
                }
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
        log::info!("guest cell put not delivered to peer guest (ACL ingress drop ok; x0108)");
        drop(obs_cell_sub);

        // 4c) Guest must not receive sim_state (x0108).
        // Contract: `guest-sub-sim` omits declare ingress and `guest-egress-sim` omits put
        // egress on `…/sim_state`. Zenoh 1.10 may return Ok on denied declare_subscriber
        // (same class as put.wait Ok) — then assert host-put non-delivery to the guest.
        const GUEST_SIM_STATE_PROBE: &[u8] = b"guest-sim-state-probe";
        let sim_k = sim_state_key(env.room_a, &bundle_a.wire_cap);
        match session.declare_subscriber(sim_k.clone()).wait() {
            Err(err) => {
                if is_acl_deny_err(&err) {
                    log::info!("guest sim_state subscribe denied (ACL ok; x0108): {err}");
                } else {
                    bail!(
                        "guest sim_state subscribe failed unexpectedly (not ACL-like; got: {err:#})"
                    );
                }
            }
            Ok(guest_sim_sub) => {
                log::info!(
                    "guest sim_state declare returned Ok (Zenoh may still deny ACL; \
                     checking host-put non-delivery on {sim_k})"
                );
                // Host CN via room_b token (host-server already holds room_a). ACL is
                // key-family (`room/*/*/sim_state`), not ledger room ownership.
                let key_sim_host = generate_signing_key();
                let eph_sim_host = zenoh_connect::EphemeralMtlsIdentity::generate()
                    .context("CSR sim_state host probe")?;
                let access_sim_host = login(env.auth_url, env.user, env.password)?;
                let bundle_sim_host = fetch_room_token(
                    env.world_url,
                    env.room_b,
                    &access_sim_host,
                    "host",
                    &public_key_bytes(&key_sim_host),
                    Some(&eph_sim_host.csr_pem),
                )?;
                let mtls_sim_host = bundle_sim_host
                    .mtls
                    .as_ref()
                    .ok_or_else(|| anyhow!("sim_state host probe token missing mtls"))?;
                let sim_host_pems = TempPemPair::write(
                    &mtls_sim_host.client_cert_pem,
                    eph_sim_host.private_key_pem(),
                )?;
                let host_sim_session = zenoh_connect::open_client_mtls(
                    env.zenoh_connect,
                    sim_host_pems
                        .cert
                        .to_str()
                        .context("sim host cert path utf8")?,
                    sim_host_pems
                        .key
                        .to_str()
                        .context("sim host key path utf8")?,
                )
                .context("open sim_state host probe mTLS")?;
                let host_sim_sub = host_sim_session
                    .declare_subscriber(sim_k.clone())
                    .wait()
                    .map_err(|e| anyhow!("host probe subscribe sim_state: {e}"))?;
                let host_sim_pub = host_sim_session
                    .declare_publisher(sim_k.clone())
                    .wait()
                    .map_err(|e| anyhow!("host probe declare_publisher sim_state: {e}"))?;
                thread::sleep(Duration::from_millis(200));
                host_sim_pub
                    .put(GUEST_SIM_STATE_PROBE)
                    .wait()
                    .map_err(|e| anyhow!("host probe put sim_state: {e}"))?;
                let live_deadline = Instant::now() + Duration::from_secs(observe_secs);
                let mut host_saw = false;
                while Instant::now() < live_deadline {
                    if let Ok(Some(sample)) = host_sim_sub.try_recv() {
                        let bytes: ZBytes = sample.payload().clone();
                        if bytes.to_bytes().as_ref() == GUEST_SIM_STATE_PROBE {
                            host_saw = true;
                            break;
                        }
                    } else {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
                if !host_saw {
                    bail!(
                        "host probe did not see its own sim_state put within {observe_secs}s; \
                         cannot trust guest non-delivery check"
                    );
                }
                let observe_deadline = Instant::now() + Duration::from_secs(observe_secs);
                while Instant::now() < observe_deadline {
                    if let Ok(Some(sample)) = guest_sim_sub.try_recv() {
                        let bytes: ZBytes = sample.payload().clone();
                        if bytes.to_bytes().as_ref() == GUEST_SIM_STATE_PROBE {
                            bail!(
                                "guest received sim_state put (WAN ACL guest deny failed; x0108)"
                            );
                        }
                    } else {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
                log::info!(
                    "guest sim_state subscribe: declare Ok but host put not delivered (ACL ok; x0108)"
                );
                drop(guest_sim_sub);
                drop(host_sim_sub);
                drop(host_sim_pub);
                drop(host_sim_session);
                drop(sim_host_pems);
            }
        }

        run_lod_edit_audio_suite(
            env,
            session,
            &obs_session,
            key_a,
            bundle_a,
            snapshot,
            observe_secs,
        )?;

        // Close observer before TempPemPair drop (Windows may block unlink while open).
        drop(obs_sub);
        drop(obs_session);
    }
    drop(obs_pems);
    Ok(())
}
