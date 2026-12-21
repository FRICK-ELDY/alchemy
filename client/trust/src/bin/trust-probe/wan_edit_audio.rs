//! WAN lod / edit / audio relay probes (4d–4h: x0113 / x014d).

use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::TrustWatermarks;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{
    generate_signing_key, public_key_bytes, sign_edit_commit, sign_edit_proposal,
    verify_edit_commit, SigningKey,
};
use alchemy_protocol::{
    audio_key, audio_wildcard_key, edit_key, frame_lod_key, EditCommit, EditProposal, Message,
};
use anyhow::{anyhow, bail, Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::auth::{fetch_room_token, login, RoomBundle, TempPemPair};
use crate::wan_acl::{is_acl_deny_err, WanProbeEnv};
use crate::wan_edit_log::run_edit_log_catchup_probe;

/// x014d: `payload` put by `publisher` on `pub_key` must arrive at `subscriber` declared on
/// `sub_key` (ACL audio family). Declares both ends first, then re-puts until observed because
/// Zenoh puts are not retained and interest propagation can lag after compose.
fn probe_audio_delivery(
    label: &str,
    publisher: &zenoh::Session,
    subscriber: &zenoh::Session,
    pub_key: &str,
    sub_key: &str,
    payload: &[u8],
    secs: u64,
) -> Result<()> {
    let sub = subscriber
        .declare_subscriber(sub_key.to_string())
        .wait()
        .map_err(|e| anyhow!("audio {label}: declare_subscriber {sub_key}: {e}"))?;
    let publ = publisher
        .declare_publisher(pub_key.to_string())
        .wait()
        .map_err(|e| anyhow!("audio {label}: declare_publisher {pub_key}: {e}"))?;
    thread::sleep(Duration::from_millis(500));
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        publ.put(payload)
            .wait()
            .map_err(|e| anyhow!("audio {label}: put {pub_key}: {e}"))?;
        let burst = Instant::now() + Duration::from_millis(400);
        while Instant::now() < burst {
            match sub.try_recv() {
                Ok(Some(sample)) => {
                    let bytes: ZBytes = sample.payload().clone();
                    if sample.key_expr().as_str() == pub_key && bytes.to_bytes().as_ref() == payload
                    {
                        log::info!("audio {label}: delivered on {pub_key} (ACL ok; x014d)");
                        return Ok(());
                    }
                }
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                // Closed channel = subscriber/session broke, not an ACL verdict.
                Err(e) => bail!("audio {label}: subscriber channel error on {sub_key}: {e}"),
            }
        }
    }
    bail!("audio {label}: no delivery on {pub_key} within {secs}s (audio ACL failed; x014d)")
}

pub(crate) fn run_lod_edit_audio_suite(
    env: &WanProbeEnv<'_>,
    session: &zenoh::Session,
    obs_session: &zenoh::Session,
    key_a: &SigningKey,
    bundle_a: &RoomBundle,
    snapshot: &TrustWatermarks,
    observe_secs: u64,
) -> Result<()> {
    // 4d–4g) lod / edit runtime (x0113). Host CN via room_b token (same pattern as 4c).
    const HOST_LOD_DELIVERY_PROBE: &[u8] = b"host-lod-delivery-probe";
    const GUEST_LOD_PUT_PROBE: &[u8] = b"guest-lod-put-probe";
    // Distinctive op_id so coverage grep + host open can correlate the put.
    const GUEST_EDIT_PROPOSAL_OP_ID: u64 = 0xE2E0_0113;
    const FAKE_EDIT_COMMIT_OP_ID: u64 = 0xFA11_C011;
    let lod_k = frame_lod_key(env.room_a, &bundle_a.wire_cap, 0, 0, 0);
    let edit_k = edit_key(env.room_a, &bundle_a.wire_cap);

    let key_lod_host = generate_signing_key();
    let eph_lod_host =
        zenoh_connect::EphemeralMtlsIdentity::generate().context("CSR lod/edit host probe")?;
    let access_lod_host = login(env.auth_url, env.user, env.password)?;
    let bundle_lod_host = fetch_room_token(
        env.world_url,
        env.room_b,
        &access_lod_host,
        "host",
        &public_key_bytes(&key_lod_host),
        Some(&eph_lod_host.csr_pem),
    )?;
    let mtls_lod_host = bundle_lod_host
        .mtls
        .as_ref()
        .ok_or_else(|| anyhow!("lod/edit host probe token missing mtls"))?;
    let lod_host_pems = TempPemPair::write(
        &mtls_lod_host.client_cert_pem,
        eph_lod_host.private_key_pem(),
    )?;
    let host_lod_session = zenoh_connect::open_client_mtls(
        env.zenoh_connect,
        lod_host_pems
            .cert
            .to_str()
            .context("lod host cert path utf8")?,
        lod_host_pems
            .key
            .to_str()
            .context("lod host key path utf8")?,
    )
    .context("open lod/edit host probe mTLS")?;

    // 4d) Host lod put must reach guest (ACL guest-egress-sim frame/lod/*).
    let guest_lod_sub = session
        .declare_subscriber(lod_k.clone())
        .wait()
        .map_err(|e| anyhow!("guest subscribe frame_lod_key: {e}"))?;
    let host_lod_pub = host_lod_session
        .declare_publisher(lod_k.clone())
        .wait()
        .map_err(|e| anyhow!("host probe declare_publisher lod: {e}"))?;
    thread::sleep(Duration::from_millis(200));
    host_lod_pub
        .put(HOST_LOD_DELIVERY_PROBE)
        .wait()
        .map_err(|e| anyhow!("host probe put lod: {e}"))?;
    let lod_pos_deadline = Instant::now() + Duration::from_secs(observe_secs);
    let mut saw_host_lod = false;
    while Instant::now() < lod_pos_deadline {
        if let Ok(Some(sample)) = guest_lod_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            if bytes.to_bytes().as_ref() == HOST_LOD_DELIVERY_PROBE {
                saw_host_lod = true;
                break;
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !saw_host_lod {
        bail!(
            "guest did not receive host frame/lod put within {observe_secs}s \
             (ACL lod positive delivery failed; x0113)"
        );
    }
    log::info!("guest received host lod put (ACL positive ok; x0113)");
    drop(guest_lod_sub);

    // 4e) Guest lod put must not reach peer (no guest put ingress on frame/lod/*).
    // Positive liveness on the *observer* first (same class as sim-put 4a) — otherwise
    // a dead obs_lod_sub would false-green the non-delivery window.
    let obs_lod_sub = obs_session
        .declare_subscriber(lod_k.clone())
        .wait()
        .map_err(|e| anyhow!("observer subscribe lod: {e}"))?;
    thread::sleep(Duration::from_millis(200));
    host_lod_pub
        .put(HOST_LOD_DELIVERY_PROBE)
        .wait()
        .map_err(|e| anyhow!("host probe put lod (observer liveness): {e}"))?;
    let obs_lod_alive_deadline = Instant::now() + Duration::from_secs(observe_secs);
    let mut obs_saw_host_lod = false;
    while Instant::now() < obs_lod_alive_deadline {
        if let Ok(Some(sample)) = obs_lod_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            if bytes.to_bytes().as_ref() == HOST_LOD_DELIVERY_PROBE {
                obs_saw_host_lod = true;
                break;
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !obs_saw_host_lod {
        bail!(
            "lod observer saw no host lod put within {observe_secs}s; \
             cannot trust guest lod non-delivery check (x0113)"
        );
    }
    log::info!("lod observer live (received host lod sample)");
    drop(host_lod_pub);
    match session.put(&lod_k, GUEST_LOD_PUT_PROBE).wait() {
        Ok(()) => log::info!(
            "guest lod put returned Ok (Zenoh may still drop ACL ingress; checking peer)"
        ),
        Err(err) => {
            if is_acl_deny_err(&err) {
                log::info!("guest lod put returned ACL-like Err: {err}");
            } else {
                bail!(
                    "guest lod put failed unexpectedly (not ACL-like; got: {err:#}); \
                     session/router may be dead — refusing non-delivery green"
                );
            }
        }
    }
    let lod_neg_deadline = Instant::now() + Duration::from_secs(observe_secs);
    while Instant::now() < lod_neg_deadline {
        if let Ok(Some(sample)) = obs_lod_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            if bytes.to_bytes().as_ref() == GUEST_LOD_PUT_PROBE {
                bail!(
                    "guest put on frame/lod was delivered to peer guest \
                     (WAN ACL ingress drop failed; x0113)"
                );
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    log::info!("guest lod put not delivered to peer guest (ACL ingress drop ok; x0113)");
    drop(obs_lod_sub);

    // 4f) Guest EditProposal must reach host subscriber (guest-put-input + host-egress-input).
    let host_edit_sub = host_lod_session
        .declare_subscriber(edit_k.clone())
        .wait()
        .map_err(|e| anyhow!("host probe subscribe edit_key: {e}"))?;
    let mut proposal = EditProposal {
        session_pub: public_key_bytes(key_a),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: GUEST_EDIT_PROPOSAL_OP_ID,
        ops: vec![],
        sig: vec![],
        room_id: env.room_a.to_string(),
    };
    sign_edit_proposal(key_a, &mut proposal);
    let proposal_env = wire_aead::seal(
        &bundle_a.room_key,
        env.room_a,
        0,
        AeadKind::EditProposal,
        &proposal.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal guest EditProposal: {e}"))?;
    thread::sleep(Duration::from_millis(200));
    session
        .put(&edit_k, proposal_env)
        .wait()
        .map_err(|e| anyhow!("guest put EditProposal: {e}"))?;
    let edit_deadline = Instant::now() + Duration::from_secs(observe_secs);
    let mut host_saw_proposal = false;
    while Instant::now() < edit_deadline {
        if let Ok(Some(sample)) = host_edit_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            if let Ok(pt) = wire_aead::open(
                &bundle_a.room_key,
                env.room_a,
                0,
                AeadKind::EditProposal,
                bytes.to_bytes().as_ref(),
            ) {
                if let Ok(got) = EditProposal::decode(pt.as_ref()) {
                    if got.op_id == GUEST_EDIT_PROPOSAL_OP_ID {
                        host_saw_proposal = true;
                        break;
                    }
                }
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !host_saw_proposal {
        bail!(
            "host probe did not receive guest EditProposal (op_id={GUEST_EDIT_PROPOSAL_OP_ID:#x}) \
             within {observe_secs}s (edit ACL reachability failed; x0113)"
        );
    }
    log::info!("host received guest EditProposal (ACL reach ok; x0113)");
    drop(host_edit_sub);

    // 4h) Audio key family (x014d): guest↔guest and host↔guest `…/audio/{sub}` relay.
    // zenohd is a plain pass-through; ciphertext/signature checks are app-level (x0151).
    // NOTE: `host_lod_session` holds a host-CN cert minted via a room_b token; ACL is
    // CN-level (no room binding), so this asserts "host CN ↔ guest CN relay on the audio
    // key family", not same-room host membership (documented non-guarantee).
    let audio_wild = audio_wildcard_key(env.room_a, &bundle_a.wire_cap);
    let audio_guest_k = audio_key(env.room_a, &bundle_a.wire_cap, "e2e-audio-guest");
    let audio_host_k = audio_key(env.room_a, &bundle_a.wire_cap, "e2e-audio-host");
    probe_audio_delivery(
        "guest→guest",
        session,
        obs_session,
        &audio_guest_k,
        &audio_wild,
        b"guest-audio-probe",
        observe_secs,
    )?;
    probe_audio_delivery(
        "guest→host",
        session,
        &host_lod_session,
        &audio_guest_k,
        &audio_wild,
        b"guest-audio-probe",
        observe_secs,
    )?;
    probe_audio_delivery(
        "host→guest",
        &host_lod_session,
        session,
        &audio_host_k,
        &audio_wild,
        b"host-audio-probe",
        observe_secs,
    )?;
    drop(host_lod_session);
    drop(lod_host_pems);

    // 4g) Guest-injected fake EditCommit on …/edit — peer receives ciphertext, then
    // mirrors GUI `bus/edit.rs`: open EditCommit → decode → host_pub → verify_edit_commit.
    // Wrong host_sig ⇒ discard; tip advances only on verify-ok *and* accepted (GUI parity).
    // Filter `FAKE_EDIT_COMMIT_OP_ID` so host reject Commits from empty-ops 4f cannot flake.
    let host_pub = snapshot
        .host_pub
        .as_ref()
        .ok_or_else(|| anyhow!("Accept left host_pub unset; cannot fake EditCommit check"))?;
    let mut last_edit_scene_rev: Option<u64> = None;
    let client_edit_sub = obs_session
        .declare_subscriber(edit_k.clone())
        .wait()
        .map_err(|e| anyhow!("client-observer subscribe edit_key: {e}"))?;
    let mut fake_commit = EditCommit {
        scene_rev: 9_999,
        op_id: FAKE_EDIT_COMMIT_OP_ID,
        author_session_pub: public_key_bytes(key_a),
        accepted: true,
        reject_reason: 0,
        ops: vec![],
        host_sig: vec![],
        lease_holder_actor_id: 0,
        op_chain_hash: vec![],
        host_epoch: 0,
    };
    sign_edit_commit(key_a, &mut fake_commit);
    let fake_env = wire_aead::seal(
        &bundle_a.room_key,
        env.room_a,
        0,
        AeadKind::EditCommit,
        &fake_commit.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal fake EditCommit: {e}"))?;
    thread::sleep(Duration::from_millis(200));
    session
        .put(&edit_k, fake_env)
        .wait()
        .map_err(|e| anyhow!("guest put fake EditCommit: {e}"))?;
    let fake_deadline = Instant::now() + Duration::from_secs(observe_secs);
    let mut saw_fake_env = false;
    let mut discarded = false;
    while Instant::now() < fake_deadline {
        if let Ok(Some(sample)) = client_edit_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            let raw = bytes.to_bytes();
            // Skip EditProposal / unrelated samples; only EditCommit kind opens.
            let Ok(pt) = wire_aead::open(
                &bundle_a.room_key,
                env.room_a,
                0,
                AeadKind::EditCommit,
                raw.as_ref(),
            ) else {
                continue;
            };
            let Ok(opened) = EditCommit::decode(pt.as_ref()) else {
                log::warn!("drop EditCommit: decode failed");
                continue;
            };
            if opened.op_id != FAKE_EDIT_COMMIT_OP_ID {
                // Likely host reject from 4f empty-ops Proposal — ignore.
                continue;
            }
            saw_fake_env = true;
            // bus/edit.rs: host_pub required (fail-closed) then verify_edit_commit;
            // tip updates only on accepted — fake must never reach that path.
            if verify_edit_commit(host_pub, &opened).is_ok() {
                if opened.accepted {
                    last_edit_scene_rev = Some(opened.scene_rev);
                }
                // Fall through to tip / discarded asserts below (must fail).
                break;
            }
            discarded = true;
            break;
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !saw_fake_env {
        bail!(
            "peer did not receive guest fake EditCommit (op_id={FAKE_EDIT_COMMIT_OP_ID:#x}) \
             within {observe_secs}s (cannot assert client discard; x0113)"
        );
    }
    if last_edit_scene_rev.is_some() {
        bail!("edit tip watermark advanced on discarded fake EditCommit (x0113)");
    }
    if !discarded {
        bail!("fake EditCommit was not discarded by verify_edit_commit (x0113)");
    }
    log::info!(
        "fake EditCommit delivered on wire then discarded via verify_edit_commit \
         (tip unchanged; x0113)"
    );
    drop(client_edit_sub);

    // 4i) Incremental `…/edit_log` catchup after simulated EditCommit gap (s-942).
    run_edit_log_catchup_probe(
        env,
        session,
        obs_session,
        key_a,
        bundle_a,
        snapshot,
        observe_secs,
    )?;
    Ok(())
}
