//! WAN `…/edit_log` incremental catchup + ACL verification (s-942).
//!
//! Guarantees: verifies over real mTLS WAN zenohd + real `host-server` that:
//! 1. After an EditCommit gap, a guest converges via `…/edit_log` (`EditCatchupRequest` →
//!    `EditCatchupResponse`) without calling `…/snapshot`, with contiguous `scene_rev`,
//!    `verify_edit_commit`, and `op_chain_hash` folding verified end-to-end.
//! 2. Cold `from_scene_rev = 0` queries fail closed with `snapshot_required = true`.
//! 3. Guest `put` ingress on `…/edit_log` is denied by WAN ACL (not delivered to peer).
//!
//! Non-guarantees: ring eviction (`> 256` commits) or `MAX_FRAME_BYTES` overflow fallback
//! (covered by host-server unit tests).

use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::TrustWatermarks;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{
    public_key_bytes, sign_edit_proposal, sign_input, verify_edit_commit, SigningKey,
};
use alchemy_protocol::{
    blake3_hash_32, edit_key, edit_log_key, input_key, primitive_kind, EditCatchupRequest,
    EditCatchupResponse, EditCommit, EditCreateNode, EditOp, EditProposal, InputEvent, Message,
};
use anyhow::{anyhow, bail, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::auth::RoomBundle;
use crate::wan_acl::{is_acl_deny_err, WanProbeEnv};

const OP_CHAIN_DOMAIN: &[u8] = b"alchemy.op_chain.v1\0";
const FOLD_BUF_LEN: usize = OP_CHAIN_DOMAIN.len() + 32 + 8 + 8 + 32;
const EDIT_LOG_CATCHUP_OP_ID_1: u64 = 0xE2E0_0942_0001;
const EDIT_LOG_CATCHUP_OP_ID_2: u64 = 0xE2E0_0942_0002;
const EDIT_LOG_CATCHUP_OP_ID_3: u64 = 0xE2E0_0942_0003;
const GUEST_EDIT_LOG_PUT_PROBE: &[u8] = b"guest-edit-log-put-probe";

/// Mirrors `alchemy_shared_sim::fold_edit_ops_chain` using protocol BLAKE3 so `trust-probe`
/// verifies the exact `op_chain_hash` fold without adding a crate dependency.
fn fold_edit_ops_chain(
    prev: &[u8; 32],
    host_epoch: u64,
    scene_rev: u64,
    ops: &[EditOp],
) -> [u8; 32] {
    let mut digest_buf = Vec::with_capacity(OP_CHAIN_DOMAIN.len() + 8 + ops.len() * 32);
    digest_buf.extend_from_slice(OP_CHAIN_DOMAIN);
    digest_buf.push(0xE0);
    digest_buf.extend_from_slice(&(ops.len() as u32).to_le_bytes());
    let mut item_buf = Vec::with_capacity(64);
    for op in ops {
        item_buf.clear();
        let _ = op.encode(&mut item_buf);
        digest_buf.extend_from_slice(&(item_buf.len() as u32).to_le_bytes());
        digest_buf.extend_from_slice(&item_buf);
    }
    let op_digest = blake3_hash_32(&digest_buf);

    let mut fold_buf = [0u8; FOLD_BUF_LEN];
    let domain_len = OP_CHAIN_DOMAIN.len();
    let mut i = 0;
    fold_buf[i..i + domain_len].copy_from_slice(OP_CHAIN_DOMAIN);
    i += domain_len;
    fold_buf[i..i + 32].copy_from_slice(prev);
    i += 32;
    fold_buf[i..i + 8].copy_from_slice(&host_epoch.to_le_bytes());
    i += 8;
    fold_buf[i..i + 8].copy_from_slice(&scene_rev.to_le_bytes());
    i += 8;
    fold_buf[i..i + 32].copy_from_slice(&op_digest);
    blake3_hash_32(&fold_buf)
}

struct ProposalWire<'a> {
    session: &'a zenoh::Session,
    edit_k: &'a str,
    input_k: &'a str,
    room_id: &'a str,
    room_key: &'a [u8; 32],
    room_token: &'a str,
    key: &'a SigningKey,
}

fn send_create_node_proposal(
    wire: &ProposalWire<'_>,
    control_seq: u64,
    base_scene_rev: u64,
    op_id: u64,
    name: &str,
) -> Result<()> {
    let create = EditCreateNode {
        y: 1.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        name: name.to_string(),
        primitive_kind: primitive_kind::EMPTY,
        ..Default::default()
    };
    let mut proposal = EditProposal {
        session_pub: public_key_bytes(wire.key),
        control_seq,
        base_scene_rev,
        op_id,
        ops: vec![EditOp {
            op: Some(Op::CreateNode(create)),
        }],
        sig: vec![],
        room_id: wire.room_id.to_string(),
    };
    sign_edit_proposal(wire.key, &mut proposal);
    let env = wire_aead::seal(
        wire.room_key,
        wire.room_id,
        0,
        AeadKind::EditProposal,
        &proposal.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal EditProposal ({op_id:#x}): {e}"))?;
    wire.session
        .put(wire.edit_k, env)
        .wait()
        .map_err(|e| anyhow!("put EditProposal ({op_id:#x}): {e}"))?;
    Ok(())
}

fn send_bind_keepalive(wire: &ProposalWire<'_>, intent_seq: u64) -> Result<()> {
    let mut keepalive = InputEvent {
        room_token: wire.room_token.to_string(),
        client_time_ms: Instant::now().elapsed().as_millis() as u64,
        aim_y: 1.6,
        session_pub: public_key_bytes(wire.key),
        intent_seq,
        intent_sig: vec![],
        ..Default::default()
    };
    sign_input(wire.key, &mut keepalive);
    let env = wire_aead::seal(
        wire.room_key,
        wire.room_id,
        0,
        AeadKind::Input,
        &keepalive.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal edit_log bind keepalive input: {e}"))?;
    wire.session
        .put(wire.input_k, env)
        .timestamp(wire.session.new_timestamp())
        .wait()
        .map_err(|e| anyhow!("put edit_log bind keepalive input: {e}"))?;
    Ok(())
}

fn wait_host_edit_commit(
    sub: &zenoh::pubsub::Subscriber<zenoh::handlers::FifoChannelHandler<zenoh::sample::Sample>>,
    room_id: &str,
    room_key: &[u8; 32],
    host_pub: &[u8],
    want_op_id: u64,
    timeout: Duration,
) -> Result<Option<EditCommit>> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match sub.try_recv() {
            Ok(Some(sample)) => {
                let raw = sample.payload().to_bytes();
                let Ok(pt) =
                    wire_aead::open(room_key, room_id, 0, AeadKind::EditCommit, raw.as_ref())
                else {
                    continue;
                };
                let Ok(commit) = EditCommit::decode(pt.as_ref()) else {
                    continue;
                };
                if commit.op_id != want_op_id {
                    continue;
                }
                verify_edit_commit(host_pub, &commit).map_err(|e| {
                    anyhow!("host EditCommit ({want_op_id:#x}) sig verify failed: {e}")
                })?;
                return Ok(Some(commit));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => bail!("edit subscriber channel error ({want_op_id:#x}): {e}"),
        }
    }
    Ok(None)
}

fn query_edit_log(
    session: &zenoh::Session,
    edit_log_k: &str,
    room_id: &str,
    room_key: &[u8; 32],
    from_scene_rev: u64,
    timeout_secs: u64,
) -> Result<EditCatchupResponse> {
    let req = EditCatchupRequest { from_scene_rev };
    let sealed_req = wire_aead::seal(
        room_key,
        room_id,
        0,
        AeadKind::EditLog,
        &req.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal EditCatchupRequest: {e}"))?;
    let replies = session
        .get(edit_log_k)
        .payload(sealed_req)
        .timeout(Duration::from_secs(timeout_secs))
        .wait()
        .map_err(|e| anyhow!("get {edit_log_k} failed: {e}"))?;
    while let Ok(reply) = replies.recv() {
        let sample = match reply.result() {
            Ok(s) => s,
            Err(err) => {
                log::warn!("edit_log reply_err: {err:?}");
                continue;
            }
        };
        let bytes: ZBytes = sample.payload().clone();
        let plain = wire_aead::open(
            room_key,
            room_id,
            0,
            AeadKind::EditLog,
            bytes.to_bytes().as_ref(),
        )
        .map_err(|e| anyhow!("open EditCatchupResponse: {e}"))?;
        let resp = EditCatchupResponse::decode(plain.as_ref())
            .map_err(|e| anyhow!("decode EditCatchupResponse: {e}"))?;
        return Ok(resp);
    }
    bail!(
        "no EditCatchupResponse from {edit_log_k} for from_scene_rev={from_scene_rev} \
         within {timeout_secs}s (WAN edit_log ACL or queryable failed; s-942)"
    )
}

pub(crate) fn run_edit_log_catchup_probe(
    env: &WanProbeEnv<'_>,
    session: &zenoh::Session,
    obs_session: &zenoh::Session,
    key_a: &SigningKey,
    bundle_a: &RoomBundle,
    snapshot: &TrustWatermarks,
    observe_secs: u64,
) -> Result<()> {
    let host_pub = snapshot
        .host_pub
        .as_deref()
        .ok_or_else(|| anyhow!("Accept left host_pub unset; cannot verify edit_log catchup"))?;
    let edit_k = edit_key(env.room_a, &bundle_a.wire_cap);
    let edit_log_k = edit_log_key(env.room_a, &bundle_a.wire_cap);
    let input_k = input_key(env.room_a, &bundle_a.wire_cap);

    // Re-bind `key_a` on host-server: `wan_acl.rs` binds `key_obs` under the same `sub`
    // (evicting `key_a` via `SessionTable::remove_by_sub`), and prior 4a–4h probes can also
    // exceed the 3s Intent TTL. `alice` is room_a `owner_sub`, so guest bind has Privileged auth.
    let commit_sub = obs_session
        .declare_subscriber(edit_k.clone())
        .wait()
        .map_err(|e| anyhow!("observer subscribe edit_key for catchup: {e}"))?;

    let wire = ProposalWire {
        session,
        edit_k: &edit_k,
        input_k: &input_k,
        room_id: env.room_a,
        room_key: &bundle_a.room_key,
        room_token: &bundle_a.token,
        key: key_a,
    };

    // 1) Commit #1 establishes the client watermark `(base_rev, base_hash)`.
    // Retry up to 3 times if re-bind or subscriber interest propagation lags on busy CI.
    let mut next_control_seq: u64 = 10;
    let mut c1_opt: Option<EditCommit> = None;
    let attempt_timeout = Duration::from_secs((observe_secs / 3).max(2));
    for attempt in 0..3u64 {
        send_bind_keepalive(&wire, 2 + attempt)?;
        thread::sleep(Duration::from_millis(300));
        send_create_node_proposal(
            &wire,
            next_control_seq,
            0,
            EDIT_LOG_CATCHUP_OP_ID_1,
            "s942-base",
        )?;
        next_control_seq += 1;
        if let Some(commit) = wait_host_edit_commit(
            &commit_sub,
            env.room_a,
            &bundle_a.room_key,
            host_pub,
            EDIT_LOG_CATCHUP_OP_ID_1,
            attempt_timeout,
        )? {
            if commit.accepted {
                c1_opt = Some(commit);
                break;
            }
            log::warn!(
                "edit_log base attempt {} rejected (reason={}); retrying",
                attempt + 1,
                commit.reject_reason
            );
        } else {
            log::warn!("edit_log base attempt {} timed out; retrying", attempt + 1);
        }
    }
    let c1 =
        c1_opt.ok_or_else(|| anyhow!("failed to establish accepted base EditCommit (s-942)"))?;
    let base_hash: [u8; 32] = c1
        .op_chain_hash
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("commit #1 op_chain_hash len != 32"))?;
    let base_rev = c1.scene_rev;

    // 2) Commit #2 and #3 advance the host tip; simulate dropping #2 on the client so we observe
    // a gap (`c3.scene_rev >= base_rev + 2`) and recover via `…/edit_log` without `…/snapshot`.
    send_create_node_proposal(
        &wire,
        next_control_seq,
        base_rev,
        EDIT_LOG_CATCHUP_OP_ID_2,
        "s942-dropped",
    )?;
    next_control_seq += 1;
    send_create_node_proposal(
        &wire,
        next_control_seq,
        base_rev.saturating_add(1),
        EDIT_LOG_CATCHUP_OP_ID_3,
        "s942-tip",
    )?;
    let c3 = wait_host_edit_commit(
        &commit_sub,
        env.room_a,
        &bundle_a.room_key,
        host_pub,
        EDIT_LOG_CATCHUP_OP_ID_3,
        Duration::from_secs(observe_secs),
    )?
    .ok_or_else(|| {
        anyhow!("timed out waiting for tip EditCommit within {observe_secs}s (s-942)")
    })?;
    if !c3.accepted {
        bail!(
            "host rejected tip EditProposal (reason={})",
            c3.reject_reason
        );
    }
    if c3.scene_rev < base_rev.saturating_add(2) {
        bail!(
            "expected EditCommit gap (c3={} < base+2={})",
            c3.scene_rev,
            base_rev + 2
        );
    }
    drop(commit_sub);

    // 3) Query `…/edit_log` directly as guest (no `…/snapshot` fallback) and verify full chain.
    let resp = query_edit_log(
        obs_session,
        &edit_log_k,
        env.room_a,
        &bundle_a.room_key,
        base_rev,
        observe_secs,
    )?;
    if resp.snapshot_required {
        bail!(
            "edit_log catchup unexpectedly requested snapshot (from={base_rev}, latest={})",
            resp.latest_scene_rev
        );
    }
    if resp.commits.len() < 2 {
        bail!(
            "edit_log catchup returned too few commits: {}",
            resp.commits.len()
        );
    }
    let mut cur_rev = base_rev;
    let mut cur_hash = base_hash;
    let mut recovered_dropped = false;
    for commit in &resp.commits {
        if !commit.accepted {
            bail!(
                "edit_log catchup included unaccepted commit rev={}",
                commit.scene_rev
            );
        }
        verify_edit_commit(host_pub, commit).map_err(|e| {
            anyhow!(
                "edit_log commit rev={} sig verify failed: {e}",
                commit.scene_rev
            )
        })?;
        let want_rev = cur_rev
            .checked_add(1)
            .ok_or_else(|| anyhow!("scene_rev overflow"))?;
        if commit.scene_rev != want_rev {
            bail!(
                "edit_log non-contiguous scene_rev: got {}, expected {want_rev}",
                commit.scene_rev
            );
        }
        let next_hash =
            fold_edit_ops_chain(&cur_hash, commit.host_epoch, commit.scene_rev, &commit.ops);
        if commit.op_chain_hash.as_slice() != next_hash.as_slice() {
            bail!(
                "edit_log op_chain_hash mismatch at scene_rev={}",
                commit.scene_rev
            );
        }
        if commit.op_id == EDIT_LOG_CATCHUP_OP_ID_2 {
            recovered_dropped = true;
        }
        cur_rev = commit.scene_rev;
        cur_hash = next_hash;
    }
    if !recovered_dropped {
        bail!("edit_log catchup missed dropped commit ({EDIT_LOG_CATCHUP_OP_ID_2:#x})");
    }
    if cur_rev < c3.scene_rev {
        bail!(
            "edit_log catchup stopped short: rev={cur_rev} < tip={}",
            c3.scene_rev
        );
    }
    if resp.latest_scene_rev != cur_rev
        || resp.latest_op_chain_hash.as_slice() != cur_hash.as_slice()
    {
        bail!(
            "edit_log latest tip mismatch: resp_rev={} cur_rev={cur_rev}",
            resp.latest_scene_rev
        );
    }
    log::info!(
        "WAN edit_log catchup converged without snapshot (base={base_rev} -> tip={cur_rev}, commits={}; s-942)",
        resp.commits.len()
    );

    // 4) Cold client fail-closed: `from_scene_rev = 0` must set `snapshot_required = true`.
    let cold_resp = query_edit_log(
        obs_session,
        &edit_log_k,
        env.room_a,
        &bundle_a.room_key,
        0,
        observe_secs,
    )?;
    if !cold_resp.snapshot_required || !cold_resp.commits.is_empty() {
        bail!(
            "edit_log cold query did not fail closed: snapshot_required={} commits={}",
            cold_resp.snapshot_required,
            cold_resp.commits.len()
        );
    }
    log::info!("WAN edit_log cold query (from_scene_rev=0) returned snapshot_required=true (ok)");

    // 5) ACL negative: guest `put` ingress on `…/edit_log` must stay denied (not in guest-put-input).
    // Minimal ACL omits `…/edit_log` from `host-egress-declare` (queryable/get only), so no
    // host-put positive liveness is sent here; both `session` and `obs_session` liveness were
    // verified in Steps 1–4 above, and subscriber channel errors fail closed via `bail!`.
    let obs_log_sub = obs_session
        .declare_subscriber(edit_log_k.clone())
        .wait()
        .map_err(|e| anyhow!("observer subscribe edit_log_key: {e}"))?;
    thread::sleep(Duration::from_millis(200));
    match session.put(&edit_log_k, GUEST_EDIT_LOG_PUT_PROBE).wait() {
        Ok(()) => log::info!("guest edit_log put returned Ok (checking peer non-delivery)"),
        Err(err) if is_acl_deny_err(&err) => log::info!("guest edit_log put ACL Err: {err}"),
        Err(err) => bail!("guest edit_log put failed unexpectedly (not ACL-like): {err:#}"),
    }
    let neg_deadline = Instant::now() + Duration::from_secs(observe_secs.min(3));
    while Instant::now() < neg_deadline {
        match obs_log_sub.try_recv() {
            Ok(Some(sample))
                if sample.payload().to_bytes().as_ref() == GUEST_EDIT_LOG_PUT_PROBE =>
            {
                bail!("guest put on …/edit_log delivered to peer (WAN ACL ingress drop failed; s-942)");
            }
            Ok(Some(_)) => {}
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => bail!("edit_log observer subscriber channel error: {e}"),
        }
    }
    log::info!("guest edit_log put not delivered to peer guest (ACL ingress drop ok; s-942)");
    drop(obs_log_sub);
    Ok(())
}
