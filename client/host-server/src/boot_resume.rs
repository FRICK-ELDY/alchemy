//! Cold-start / planned-handover / crash-promote boot fetch and [`PhysicsWorld`] construction.
//!
//! Guarantees: fetches `…/sim_state` or `…/snapshot` before our own queryables are declared,
//! verifies AEAD + limits + signature + `op_chain_hash` quarantine fail-closed, and constructs
//! the initial [`PhysicsWorld`] and optional restored [`alchemy_shared_sim::DualAstRuntimeState`].
//! Non-guarantees: queryable serving or credential refresh.

use alchemy_protocol::decode_limits::{
    check_frame, check_payload_bytes, check_sim_state, WireClass,
};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sim_state_entities_finite, verify_frame, verify_sim_state};
use alchemy_protocol::{
    protocol_pin_matches, sim_state_key, snapshot_key, Message, RenderFrame, SimEntity, SimState,
    PROTOCOL_PIN,
};
use anyhow::{Context, Result};
use host_server::{room_aead, room_token};
use room_token::RoomScene;
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::live_edit;
use crate::sim::{LocoMode, PhysicsWorld, SimBackendKind};
use crate::sim_state::{self, decide_boot, BootSource, HostBootMode};

/// Fetch planned-handover SimState from the previous host (x00b0).
fn fetch_sim_state(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: &room_aead::SharedRoomAead,
    expected_host_pub: &[u8],
) -> Result<SimState> {
    let key = sim_state_key(room_id, wire_cap);
    let receiver = session
        .get(&key)
        .wait()
        .map_err(|e| anyhow::anyhow!("sim_state get failed: {e}"))?;
    let mut last_err = anyhow::anyhow!("sim_state: no usable reply");
    while let Ok(reply) = receiver.recv() {
        match reply.result() {
            Ok(sample) => {
                let bytes: ZBytes = sample.payload().clone();
                let envelope = bytes.to_bytes();
                let plain = match room_aead::open_shared(
                    room_aead,
                    room_id,
                    AeadKind::SimState,
                    envelope.as_ref(),
                ) {
                    Ok(pt) => pt,
                    Err(err) => {
                        last_err = anyhow::anyhow!("sim_state AEAD: {err}");
                        continue;
                    }
                };
                if let Err(err) = check_payload_bytes(WireClass::SimState, plain.len()) {
                    last_err = anyhow::anyhow!("sim_state limits: {err}");
                    continue;
                }
                let state = match SimState::decode(plain.as_ref()) {
                    Ok(s) => s,
                    Err(err) => {
                        last_err = anyhow::anyhow!("sim_state decode: {err}");
                        continue;
                    }
                };
                if let Err(err) = check_sim_state(&state) {
                    last_err = anyhow::anyhow!("sim_state check: {err}");
                    continue;
                }
                if !protocol_pin_matches(&state.protocol_pin) {
                    last_err = anyhow::anyhow!(
                        "sim_state protocol_pin mismatch: got {}",
                        state.protocol_pin
                    );
                    continue;
                }
                if state.room_id != room_id {
                    last_err = anyhow::anyhow!(
                        "sim_state room_id mismatch: got {} expected {room_id}",
                        state.room_id
                    );
                    continue;
                }
                if !sim_state_entities_finite(&state) {
                    last_err = anyhow::anyhow!("sim_state non-finite entities");
                    continue;
                }
                if let Err(err) = verify_sim_state(expected_host_pub, &state) {
                    last_err = anyhow::anyhow!("sim_state signature: {err}");
                    continue;
                }
                return Ok(state);
            }
            Err(err) => {
                last_err = anyhow::anyhow!("sim_state reply err: {err}");
            }
        }
    }
    Err(last_err)
}

/// Crash seed: map a signed `…/snapshot` into SimState with **pose only / velocity 0**.
/// `flags` stays 0 so import keeps Manifest/cold readiness (does not wipe ALLOCATED/DYNAMIC).
fn fetch_snapshot_as_sim_state(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: &room_aead::SharedRoomAead,
    expected_host_pub: &[u8],
    scene_rev: u64,
) -> Result<SimState> {
    let key = snapshot_key(room_id, wire_cap);
    let receiver = session
        .get(&key)
        .wait()
        .map_err(|e| anyhow::anyhow!("snapshot get failed: {e}"))?;
    let mut last_err = anyhow::anyhow!("snapshot: no usable reply");
    while let Ok(reply) = receiver.recv() {
        match reply.result() {
            Ok(sample) => {
                let bytes: ZBytes = sample.payload().clone();
                let envelope = bytes.to_bytes();
                let plain = match room_aead::open_shared(
                    room_aead,
                    room_id,
                    AeadKind::Snapshot,
                    envelope.as_ref(),
                ) {
                    Ok(pt) => pt,
                    Err(err) => {
                        last_err = anyhow::anyhow!("snapshot AEAD: {err}");
                        continue;
                    }
                };
                if let Err(err) = check_payload_bytes(WireClass::Frame, plain.len()) {
                    last_err = anyhow::anyhow!("snapshot limits: {err}");
                    continue;
                }
                let frame = match RenderFrame::decode(plain.as_ref()) {
                    Ok(f) => f,
                    Err(err) => {
                        last_err = anyhow::anyhow!("snapshot decode: {err}");
                        continue;
                    }
                };
                if let Err(err) = check_frame(&frame) {
                    last_err = anyhow::anyhow!("snapshot check: {err}");
                    continue;
                }
                if frame.upserts.is_empty() {
                    last_err = anyhow::anyhow!("snapshot empty upserts");
                    continue;
                }
                if let Err(err) = verify_frame(expected_host_pub, &frame) {
                    last_err = anyhow::anyhow!("snapshot signature: {err}");
                    continue;
                }
                let entities = frame
                    .upserts
                    .iter()
                    .map(|e| SimEntity {
                        id: e.id,
                        x: e.x,
                        y: e.y,
                        z: e.z,
                        qx: e.qx as f32,
                        qy: e.qy as f32,
                        qz: e.qz as f32,
                        qw: e.qw as f32,
                        dx: 0.0,
                        dy: 0.0,
                        dz: 0.0,
                        drot_x: 0.0,
                        drot_y: 0.0,
                        drot_z: 0.0,
                        holder: e.holder,
                        flags: 0,
                        sx: e.sx as f32,
                        sy: e.sy as f32,
                        sz: e.sz as f32,
                    })
                    .collect();
                return Ok(SimState {
                    protocol_pin: PROTOCOL_PIN.into(),
                    room_id: room_id.into(),
                    host_generation: 0,
                    scene_rev: if frame.scene_rev != 0 {
                        frame.scene_rev
                    } else {
                        scene_rev
                    },
                    sim_tick: frame.sim_tick,
                    net_tick: frame.tick,
                    entities,
                    host_sig: Vec::new(),
                    scene_snapshot: frame.scene_snapshot,
                    dual_ast_states: Vec::new(),
                });
            }
            Err(err) => {
                last_err = anyhow::anyhow!("snapshot reply err: {err}");
            }
        }
    }
    Err(last_err)
}

fn parse_prev_host_pub_hex() -> Result<Vec<u8>> {
    let raw = std::env::var("ALCHEMY_PREV_HOST_PUB")
        .context("ALCHEMY_PREV_HOST_PUB required for planned_handover (32-byte hex)")?;
    let hex = raw.trim();
    if hex.len() != 64 {
        anyhow::bail!(
            "ALCHEMY_PREV_HOST_PUB must be 64 hex chars, got {}",
            hex.len()
        );
    }
    let mut out = vec![0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|e| anyhow::anyhow!("ALCHEMY_PREV_HOST_PUB hex: {e}"))?;
    }
    Ok(out)
}

fn parse_expected_op_chain_hash_env() -> Result<Option<[u8; 32]>> {
    sim_state::expected_op_chain_hash_from_env().map_err(anyhow::Error::msg)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn boot_physics_world(
    boot_mode: HostBootMode,
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: &room_aead::SharedRoomAead,
    room_scene: &RoomScene,
    loco_mode: LocoMode,
    move_speed: f32,
    live_edit: &live_edit::SharedLiveEdit,
) -> Result<(
    PhysicsWorld,
    u64,
    Option<alchemy_shared_sim::DualAstRuntimeState>,
)> {
    let sim_backend = SimBackendKind::from_env().map_err(anyhow::Error::msg)?;
    let boot_source = match boot_mode {
        HostBootMode::ColdStart => BootSource::Cold,
        HostBootMode::PlannedHandover => {
            // Fetch while our own sim_state queryable is NOT declared (old host only).
            let prev_pub = parse_prev_host_pub_hex()?;
            let state = fetch_sim_state(session, room_id, wire_cap, room_aead, &prev_pub)
                .context("planned_handover: fetch …/sim_state")?;
            if state.scene_rev != 0 && state.scene_rev != room_scene.revision {
                log::warn!(
                    "planned_handover scene_rev={} != local Manifest revision={}; continuing (topology from local scene)",
                    state.scene_rev,
                    room_scene.revision
                );
            }
            BootSource::Planned(state)
        }
        HostBootMode::CrashPromote => {
            // last-good IPC is non-guarantee; try old-host snapshot while it still answers.
            let prev_pub = parse_prev_host_pub_hex().ok();
            let snapshot = match prev_pub.as_deref() {
                Some(pub_bytes) => fetch_snapshot_as_sim_state(
                    session,
                    room_id,
                    wire_cap,
                    room_aead,
                    pub_bytes,
                    room_scene.revision,
                )
                .map_err(|err| {
                    log::warn!("crash_promote: snapshot seed unavailable: {err:#}");
                    err
                })
                .ok(),
                None => {
                    log::warn!(
                        "crash_promote: ALCHEMY_PREV_HOST_PUB unset; cannot verify snapshot seed"
                    );
                    None
                }
            };
            BootSource::Crash {
                last_good: vec![],
                snapshot,
            }
        }
    };
    let expected_op_chain_hash = parse_expected_op_chain_hash_env()?;
    if let Some(hash) = expected_op_chain_hash {
        log::info!(
            "boot expected op_chain_hash from ALCHEMY_EXPECTED_OP_CHAIN_HASH ({:02x}…)",
            hash[0]
        );
    }
    let decision = decide_boot(boot_source);
    match decision {
        sim_state::BootDecision::FailClosed { reason } => {
            anyhow::bail!("host boot fail-closed (x00b0 §4.8): {reason}");
        }
        sim_state::BootDecision::Start {
            state: None,
            cold_manifest: true,
            ..
        } => {
            let mut physics = PhysicsWorld::from_entries_with_backend(
                &room_scene.entries,
                loco_mode,
                move_speed,
                sim_backend,
            )
            .map_err(anyhow::Error::msg)?;
            // Project canonical seeded components (e.g. procedural boxes / RigidBody in DemoScene · s-808)
            // immediately at cold boot so tick 0 already has CuboidBoxes and RigidSolver bodies.
            {
                let led = live_edit
                    .lock()
                    .map_err(|_| anyhow::anyhow!("LiveEditLedger poisoned"))?;
                physics.sync_procedural_box_projection(led.store());
            }
            Ok((physics, 0u64, None))
        }
        sim_state::BootDecision::Start {
            state: Some(state),
            cold_manifest: false,
            import: Some(import),
        } => {
            // S24/P1-4: SceneStore quarantine before physics so fail-closed does not
            // build XPBD from a rejected handover tip.
            let (state_for_physics, restored_dual_ast) = if import
                == sim_state::SimStateImportKind::Planned
            {
                let canonical_ids: std::collections::HashSet<u32> =
                    room_scene.entries.iter().map(|e| e.entity_id).collect();
                let mut led = live_edit
                    .lock()
                    .map_err(|_| anyhow::anyhow!("LiveEditLedger poisoned"))?;
                let mut tmp_ast = alchemy_shared_sim::DualAstKernel::new();
                let restored_sim = sim_state::apply_planned_handover_from_wire(
                    *state,
                    expected_op_chain_hash,
                    &mut led,
                    &mut tmp_ast,
                    &canonical_ids,
                )
                .map_err(|e| {
                    log::error!("planned_handover SceneStore restore fail-closed: {e}");
                    anyhow::anyhow!("planned_handover bundle fail-closed: {e}")
                })?;
                if restored_sim.scene_rev != 0 {
                    led.raise_tip_to(restored_sim.scene_rev);
                }
                (Box::new(restored_sim), Some(tmp_ast.export_runtime_state()))
            } else {
                // S25/P1-4: CrashPromote — select best surviving SceneStore candidate.
                let candidates = sim_state::crash_scene_candidates_from_sim_state(&state);
                if !candidates.is_empty() {
                    let canonical_ids: std::collections::HashSet<u32> =
                        room_scene.entries.iter().map(|e| e.entity_id).collect();
                    let mut led = live_edit
                        .lock()
                        .map_err(|_| anyhow::anyhow!("LiveEditLedger poisoned"))?;
                    let promoted = sim_state::apply_best_crash_scene_promotion(
                        candidates,
                        expected_op_chain_hash,
                        &mut led,
                        &canonical_ids,
                        &state.entities,
                    )
                    .map_err(|e| {
                        log::error!("crash_promote scene_store fail-closed: {e}");
                        anyhow::anyhow!("crash_promote scene_store fail-closed: {e}")
                    })?;
                    if let Some(tip) = promoted {
                        match expected_op_chain_hash {
                            Some(_) => log::info!(
                                "crash_promote: promoted SceneStore tip={tip} (world op_chain_hash matched)"
                            ),
                            None => log::info!(
                                "crash_promote: promoted SceneStore tip={tip} (empty chain; no world hash)"
                            ),
                        }
                    }
                }
                (state, None)
            };
            let resume = state_for_physics.sim_tick;
            let physics = {
                let led = live_edit
                    .lock()
                    .map_err(|_| anyhow::anyhow!("LiveEditLedger poisoned"))?;
                PhysicsWorld::from_sim_state_with_backend_and_fallback_store(
                    &room_scene.entries,
                    loco_mode,
                    move_speed,
                    sim_backend,
                    &state_for_physics,
                    import,
                    Some(led.store()),
                )
                .map_err(anyhow::Error::msg)?
            };
            Ok((physics, resume, restored_dual_ast))
        }
        sim_state::BootDecision::Start { .. } => {
            anyhow::bail!("invalid boot decision combination");
        }
    }
}
