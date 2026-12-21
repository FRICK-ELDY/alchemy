//! WAN mTLS trust-probe driver (x0087 / x0108 / x0113 / x014d):
//! no-cert reject, host Manifest Accept + Frame, old-epoch local check, and wildcard room isolation.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::{
    process_manifest_bytes, DiscardReason, HostAttestationVerifier, ManifestSealVerifier,
    TrustOutcome, TrustWatermarks, WorldJwks,
};
use alchemy_protocol::frame_delta::verify_and_decode_frame_delta;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::{
    frame_key, input_key, manifest_key, validate_room_id, InputEvent, Message, SceneManifest,
    PROTOCOL_PIN,
};
use anyhow::{anyhow, bail, Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::auth::{
    create_room, fake_seal_manifest, fetch_room_token, login, open_zenoh, put_aead_manifest_pub,
    TempPemPair,
};
use crate::wan_acl::{run_guest_acl_and_edit_suite, WanProbeEnv};
use crate::{
    env_or, DEFAULT_AUTH_PASSWORD, DEFAULT_AUTH_URL, DEFAULT_AUTH_USER, DEFAULT_WORLD_URL,
};

pub(crate) fn run_wan() -> Result<()> {
    let world_url = env_or("WORLD_URL", DEFAULT_WORLD_URL);
    let auth_url = env_or("AUTH_URL", DEFAULT_AUTH_URL);
    let zenoh_connect = env_or("ZENOH_CONNECT", "tls/127.0.0.1:7547");
    let user = env_or("AUTH_USER", DEFAULT_AUTH_USER);
    let password = env_or("AUTH_PASSWORD", DEFAULT_AUTH_PASSWORD);
    let room_a = validate_room_id(&env_or("ROOM_ID", "wana"))
        .map_err(|e| anyhow!("ROOM_ID: {e}"))?
        .to_string();
    let room_b = validate_room_id(&env_or("ROOM_ID_B", "wanb"))
        .map_err(|e| anyhow!("ROOM_ID_B: {e}"))?
        .to_string();
    let timeout_secs: u64 = env_or("E2E_TIMEOUT_SECS", "90")
        .parse()
        .context("E2E_TIMEOUT_SECS")?;

    log::info!("trust-probe WAN (x0087); zenoh={zenoh_connect} room_a={room_a} room_b={room_b}");

    // 1) No client cert → open must fail.
    std::env::remove_var("ZENOH_TLS_CONNECT_CERT");
    std::env::remove_var("ZENOH_TLS_CONNECT_KEY");
    match open_zenoh(&zenoh_connect) {
        Ok(_) => bail!("WAN open without client cert must fail"),
        Err(err) => log::info!("no-cert reject ok: {err}"),
    }

    let access = login(&auth_url, &user, &password)?;
    create_room(&world_url, &access, &room_a)?;
    create_room(&world_url, &access, &room_b)?;

    let key_a = generate_signing_key();
    let eph = zenoh_connect::EphemeralMtlsIdentity::generate().context("CSR A")?;
    let bundle_a = fetch_room_token(
        &world_url,
        &room_a,
        &access,
        "guest",
        &public_key_bytes(&key_a),
        Some(&eph.csr_pem),
    )?;
    let mtls_a = bundle_a
        .mtls
        .as_ref()
        .ok_or_else(|| anyhow!("room A token missing mtls (is world MTLS_CA configured?)"))?;
    // Root CA comes from smoke `ZENOH_TLS_ROOT_CA` (same material as world signer).
    zenoh_connect::install_world_mtls_pems(
        &mtls_a.client_cert_pem,
        eph.private_key_pem(),
        &bundle_a.wire_cap,
        "guest",
        None,
    )
    .context("install guest A mTLS")?;

    let session = open_zenoh(&zenoh_connect).context("open with guest mTLS")?;
    let manifest_k = manifest_key(&room_a, &bundle_a.wire_cap);
    let frame_k = frame_key(&room_a, &bundle_a.wire_cap);
    let input_k = input_key(&room_a, &bundle_a.wire_cap);

    let jwks = Arc::new(WorldJwks::new(&world_url));
    jwks.refresh().context("JWKS refresh")?;
    let seal = ManifestSealVerifier::new(Arc::clone(&jwks), &room_a);
    let attest = HostAttestationVerifier::new(Arc::clone(&jwks), &room_a);
    let mut watermarks = TrustWatermarks::default();

    let manifest_sub = session
        .declare_subscriber(manifest_k.clone())
        .wait()
        .map_err(|e| anyhow!("subscribe manifest: {e}"))?;
    let frame_sub = session
        .declare_subscriber(frame_k.clone())
        .wait()
        .map_err(|e| anyhow!("subscribe frame: {e}"))?;

    // Nudge real host-server (smoke starts it) so Manifest/Frame flow.
    let mut event = InputEvent {
        room_token: bundle_a.token.clone(),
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
        session_pub: public_key_bytes(&key_a),
        intent_seq: 1,
        intent_sig: vec![],
        ..Default::default()
    };
    alchemy_protocol::wire_crypto::sign_input(&key_a, &mut event);
    let env = wire_aead::seal(
        &bundle_a.room_key,
        &room_a,
        0,
        AeadKind::Input,
        &event.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal input: {e}"))?;
    session
        .put(&input_k, env)
        .timestamp(session.new_timestamp())
        .wait()
        .map_err(|e| anyhow!("put input: {e}"))?;

    // 2) Accept Manifest from real host-server (CSR → credential worker → seal).
    let accept_deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut accepted = false;
    while Instant::now() < accept_deadline {
        if let Ok(Some(sample)) = manifest_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            match process_manifest_bytes(
                &room_a,
                &bundle_a.room_key,
                bytes.to_bytes().as_ref(),
                &room_a,
                &mut watermarks,
                &seal,
                &attest,
            ) {
                TrustOutcome::Accept { .. } => {
                    accepted = true;
                    log::info!(
                        "WAN: Accept real host Manifest (gen_rev={:?})",
                        watermarks.manifest_gen_rev
                    );
                    break;
                }
                TrustOutcome::Discard { reason, detail } => {
                    log::debug!("pre-accept discard {reason:?}: {detail}");
                }
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !accepted {
        bail!("timeout waiting for Accept from real host-server Manifest");
    }
    if watermarks.host_pub.is_none() || watermarks.last_world_seal.is_none() {
        bail!("Accept left watermarks incomplete");
    }
    let snapshot = watermarks.clone();

    // 3) FrameDelta from real host (AEAD open + domain + Ed25519 + Verifier).
    let host_pub = snapshot
        .host_pub
        .as_deref()
        .ok_or_else(|| anyhow!("snapshot missing host_pub"))?;
    let frame_deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut saw_frame = false;
    while Instant::now() < frame_deadline {
        if let Ok(Some(sample)) = frame_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            if let Ok(pt) = wire_aead::open(
                &bundle_a.room_key,
                &room_a,
                0,
                AeadKind::Frame,
                bytes.to_bytes().as_ref(),
            ) {
                if verify_and_decode_frame_delta(host_pub, pt.as_ref()).is_ok() {
                    let mut bad_sig = pt.clone();
                    bad_sig[0] ^= 0x01;
                    if verify_and_decode_frame_delta(host_pub, &bad_sig).is_ok() {
                        bail!("WAN FrameDelta verifier accepted flipped signature bit");
                    }
                    let mut bad_dom = pt.clone();
                    bad_dom[64] ^= 0xFF;
                    if verify_and_decode_frame_delta(host_pub, &bad_dom).is_ok() {
                        bail!("WAN FrameDelta verifier accepted tampered domain header");
                    }
                    saw_frame = true;
                    log::info!("WAN: verified FrameDelta from real host-server");
                    break;
                }
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !saw_frame {
        bail!("timeout waiting for Frame from real host-server");
    }
    // Real host keeps putting Frame/Manifest after Accept. Leaving these declared but
    // unread saturates the session RX path and can starve a later wildcard subscriber
    // (seen after x0093 finite-pose Frame publish resumed). drop undeclares them.
    drop(frame_sub);
    drop(manifest_sub);

    // 4) Guest ACL, lod, edit, and audio relay checks (x0067 / x0108 / x0113 / x014d).
    let probe_env = WanProbeEnv {
        world_url: &world_url,
        auth_url: &auth_url,
        zenoh_connect: &zenoh_connect,
        user: &user,
        password: &password,
        room_a: &room_a,
        room_b: &room_b,
        timeout_secs,
    };
    run_guest_acl_and_edit_suite(
        &probe_env,
        &session,
        &key_a,
        &bundle_a,
        &manifest_k,
        &snapshot,
    )?;

    // 5) Old room_key_epoch — **local** trust-gate check (no Zenoh put).
    // Wire-path old-epoch inject via host B is out of scope (slice やらない).
    let stale_plain = fake_seal_manifest(&room_a).encode_to_vec();
    let stale_env = wire_aead::seal(
        &bundle_a.room_key,
        &room_a,
        99,
        AeadKind::Manifest,
        &stale_plain,
    )
    .map_err(|e| anyhow!("seal old-epoch manifest: {e}"))?;
    let mut trial = snapshot.clone();
    match process_manifest_bytes(
        &room_a,
        &bundle_a.room_key,
        &stale_env,
        &room_a,
        &mut trial,
        &seal,
        &attest,
    ) {
        TrustOutcome::Discard {
            reason: DiscardReason::Aead,
            ..
        } => {
            if trial != snapshot {
                bail!("watermarks mutated on old-epoch AEAD Discard");
            }
            log::info!(
                "WAN: old-epoch AEAD Discard + watermark stable ok (local process_manifest_bytes)"
            );
        }
        other => bail!("old-epoch: expected Aead Discard, got {other:?}"),
    }

    // 6) Wildcard other-room ciphertext unreadable with room A key (x0070).
    // Zenoh puts are not retained: declare publisher + subscriber interest before put,
    // then re-put until observed (CI router can lag after compose).
    let key_b = generate_signing_key();
    let eph_host = zenoh_connect::EphemeralMtlsIdentity::generate().context("CSR host B")?;
    let access_host = login(&auth_url, &user, &password)?;
    let bundle_b = fetch_room_token(
        &world_url,
        &room_b,
        &access_host,
        "host",
        &public_key_bytes(&key_b),
        Some(&eph_host.csr_pem),
    )?;
    let mtls_b = bundle_b
        .mtls
        .as_ref()
        .ok_or_else(|| anyhow!("room B host token missing mtls"))?;
    let host_pems = TempPemPair::write(&mtls_b.client_cert_pem, eph_host.private_key_pem())?;
    let other_key = manifest_key(&room_b, &bundle_b.wire_cap);
    let other_manifest = SceneManifest {
        room_id: room_b.clone(),
        revision: 1,
        entries: vec![],
        locomotion: None,
        protocol_pin: PROTOCOL_PIN.into(),
        host_pub: vec![1u8; 32],
        host_attestation: String::new(),
        world_seal: "other-room-seal".into(),
        host_generation: 1,
    };
    let (saw_unreadable, puts, samples, room_b_samples) = {
        // Keep host B session open across re-puts; close before TempPemPair drop (Windows).
        let host_session = zenoh_connect::open_client_mtls(
            &zenoh_connect,
            host_pems.cert.to_str().context("host cert path utf8")?,
            host_pems.key.to_str().context("host key path utf8")?,
        )
        .context("open host B mTLS")?;
        // Match real host-server: interest attaches to a declared publisher (ACL egress).
        let host_pub = host_session
            .declare_publisher(other_key.clone())
            .wait()
            .map_err(|e| anyhow!("host B declare_publisher: {e}"))?;
        let wild = "alchemy/dev/room/*/*/manifest";
        let wild_sub = session
            .declare_subscriber(wild)
            .wait()
            .map_err(|e| anyhow!("wildcard subscribe: {e}"))?;
        log::info!("subscribed {wild}; host B publisher on {other_key}");
        thread::sleep(Duration::from_millis(500));

        // Same budget family as guest-sim observe / Accept (E2E_TIMEOUT_SECS).
        let wild_secs = timeout_secs.clamp(3, 15);
        let deadline = Instant::now() + Duration::from_secs(wild_secs);
        let mut saw = false;
        let mut puts: u32 = 0;
        let mut samples: u32 = 0;
        let mut room_b_samples: u32 = 0;
        while Instant::now() < deadline {
            put_aead_manifest_pub(&host_pub, &room_b, &bundle_b.room_key, &other_manifest)?;
            puts = puts.wrapping_add(1);
            if puts == 1 || puts.is_multiple_of(5) {
                log::info!("host B put AEAD Manifest on {other_key} (n={puts})");
            }
            let burst_deadline = Instant::now() + Duration::from_millis(400);
            while Instant::now() < burst_deadline {
                match wild_sub.try_recv() {
                    Ok(Some(sample)) => {
                        samples = samples.wrapping_add(1);
                        let key = sample.key_expr().as_str().to_string();
                        let bytes: ZBytes = sample.payload().clone();
                        // Exact key (not substring): room ids like wan/wana would false-match.
                        let is_room_b = key == other_key;
                        if is_room_b {
                            room_b_samples = room_b_samples.wrapping_add(1);
                        }
                        match wire_aead::open(
                            &bundle_a.room_key,
                            &room_a,
                            0,
                            AeadKind::Manifest,
                            bytes.to_bytes().as_ref(),
                        ) {
                            Err(_) if is_room_b => {
                                log::info!(
                                    "wildcard sample on {key} unreadable with room A key (ok; puts={puts} samples={samples})"
                                );
                                saw = true;
                                break;
                            }
                            Err(_) => {
                                log::debug!("AEAD fail on {key} (keep waiting for room B)");
                            }
                            Ok(_) => {
                                log::debug!("opened sample on {key} with room A key (own room?)");
                            }
                        }
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(50)),
                    Err(_) => thread::sleep(Duration::from_millis(50)),
                }
            }
            if saw {
                break;
            }
        }
        (saw, puts, samples, room_b_samples)
    };
    if !saw_unreadable {
        bail!(
            "WAN wildcard: did not observe other-room ciphertext that fails open with room A key \
             (puts={puts} wild_samples={samples} room_b_samples={room_b_samples})"
        );
    }

    drop(host_pems);
    log::info!(
        "trust-probe WAN ok (x0087 host round-trip + negatives; x0108 cell/sim_state; \
         x0113 lod delivery + guest lod non-delivery + EditProposal reach + fake EditCommit discard; \
         x014d audio guest↔guest / host↔guest relay)"
    );
    Ok(())
}
