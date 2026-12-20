//! Boot mode parsing and pure boot decision state machine (§4.8).

use std::collections::HashMap;

use alchemy_protocol::{SimEntity, SimState};

/// Physics tick period used when approximating velocity from frame deltas (60Hz).
pub const SIM_STATE_DT: f32 = 1.0 / 60.0;

/// How the host process should obtain its initial physics state (x00b0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostBootMode {
    /// Manifest entries → PhysicsWorld (existing default).
    ColdStart,
    /// Fetch `…/sim_state` from the previous host and resume.
    PlannedHandover,
    /// Crash promote: last-good / snapshot / fail-closed (§4.8).
    CrashPromote,
}

impl HostBootMode {
    /// Parse `ALCHEMY_HOST_BOOT_MODE` (`cold` | `planned_handover` | `crash_promote`).
    /// Empty / unset → [`HostBootMode::ColdStart`]. Unknown values are `Err` (fail-closed).
    pub fn from_env_value(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).unwrap_or("") {
            "" | "cold" | "cold_start" => Ok(Self::ColdStart),
            "planned_handover" | "planned" => Ok(Self::PlannedHandover),
            "crash_promote" | "crash" => Ok(Self::CrashPromote),
            other => Err(format!(
                "unknown ALCHEMY_HOST_BOOT_MODE={other:?}; expected cold|planned_handover|crash_promote"
            )),
        }
    }

    pub fn from_env() -> Result<Self, String> {
        Self::from_env_value(std::env::var("ALCHEMY_HOST_BOOT_MODE").ok().as_deref())
    }
}

/// Parse world/supervisor-injected expected `op_chain_hash` (P1-4).
///
/// `ALCHEMY_EXPECTED_OP_CHAIN_HASH`: unset/empty → `Ok(None)`; 64 hex chars → `Ok(Some)`;
/// any other length/charset → `Err` (fail-closed).
pub fn parse_expected_op_chain_hash_hex(raw: Option<&str>) -> Result<Option<[u8; 32]>, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.len() != 64 {
        return Err(format!(
            "ALCHEMY_EXPECTED_OP_CHAIN_HASH must be 64 hex chars, got {}",
            raw.len()
        ));
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("ALCHEMY_EXPECTED_OP_CHAIN_HASH hex at byte {i}: {e}"))?;
    }
    Ok(Some(out))
}

/// Read [`parse_expected_op_chain_hash_hex`] from `ALCHEMY_EXPECTED_OP_CHAIN_HASH`.
pub fn expected_op_chain_hash_from_env() -> Result<Option<[u8; 32]>, String> {
    parse_expected_op_chain_hash_hex(
        std::env::var("ALCHEMY_EXPECTED_OP_CHAIN_HASH")
            .ok()
            .as_deref(),
    )
}

/// One accepted (x0024) frame pose used as crash last-good material.
#[derive(Debug, Clone)]
pub struct LastGoodFrame {
    pub sim_tick: u64,
    pub net_tick: u64,
    pub entities: Vec<SimEntity>,
}

/// Inputs for crash / planned boot decision (pure; no I/O).
#[derive(Debug, Clone)]
pub enum BootSource {
    Cold,
    Planned(SimState),
    Crash {
        last_good: Vec<LastGoodFrame>,
        /// Snapshot already fetched (None = unavailable / old host dead).
        snapshot: Option<SimState>,
    },
}

/// How [`crate::sim::PhysicsWorld::from_sim_state_with_backend`] treats wire `flags`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimStateImportKind {
    /// Planned handover: every entity must have non-zero readiness `flags` (DoD).
    Planned,
    /// Crash seed: `flags==0` keeps Manifest/cold readiness (pose-only / velocity 0).
    CrashPoseOnly,
}

#[derive(Debug, Clone)]
pub enum BootDecision {
    /// Start physics from this state (cold uses empty entities → Manifest path).
    Start {
        state: Option<Box<SimState>>,
        /// When true, callers must use Manifest cold start (never for crash unknown).
        cold_manifest: bool,
        /// `Some` only when `state` is `Some` (cold Manifest path leaves this `None`).
        import: Option<SimStateImportKind>,
    },
    FailClosed {
        reason: &'static str,
    },
}

/// Decide how to boot physics (§4.8). Never returns cold Manifest for crash-unknown.
pub fn decide_boot(source: BootSource) -> BootDecision {
    match source {
        BootSource::Cold => BootDecision::Start {
            state: None,
            cold_manifest: true,
            import: None,
        },
        BootSource::Planned(state) => BootDecision::Start {
            state: Some(Box::new(state)),
            cold_manifest: false,
            import: Some(SimStateImportKind::Planned),
        },
        BootSource::Crash {
            last_good,
            snapshot,
        } => {
            if last_good.is_empty() {
                match snapshot {
                    Some(state) => BootDecision::Start {
                        state: Some(Box::new(state_as_crash_pose_seed(state))),
                        cold_manifest: false,
                        import: Some(SimStateImportKind::CrashPoseOnly),
                    },
                    None => BootDecision::FailClosed {
                        reason: "crash promote: no last-good and snapshot unavailable",
                    },
                }
            } else if last_good.len() == 1 {
                let mut state = sim_state_from_last_good(&last_good[0]);
                zero_entity_deltas(&mut state);
                // Pose/velocity from last-good; readiness stays cold (CrashPoseOnly).
                zero_entity_flags(&mut state);
                BootDecision::Start {
                    state: Some(Box::new(state)),
                    cold_manifest: false,
                    import: Some(SimStateImportKind::CrashPoseOnly),
                }
            } else {
                let a = &last_good[last_good.len() - 2];
                let b = &last_good[last_good.len() - 1];
                let mut state = approx_velocity_from_two_frames(a, b);
                zero_entity_flags(&mut state);
                BootDecision::Start {
                    state: Some(Box::new(state)),
                    cold_manifest: false,
                    import: Some(SimStateImportKind::CrashPoseOnly),
                }
            }
        }
    }
}

fn sim_state_from_last_good(frame: &LastGoodFrame) -> SimState {
    SimState {
        protocol_pin: String::new(),
        room_id: String::new(),
        host_generation: 0,
        scene_rev: 0,
        sim_tick: frame.sim_tick,
        net_tick: frame.net_tick,
        entities: frame.entities.clone(),
        host_sig: Vec::new(),
        scene_snapshot: None,
        dual_ast_states: Vec::new(),
    }
}

/// CrashPoseOnly seed: zero velocities and force flags=0 (pose only; cold readiness kept at apply).
fn state_as_crash_pose_seed(mut state: SimState) -> SimState {
    zero_entity_deltas(&mut state);
    zero_entity_flags(&mut state);
    state
}

fn zero_entity_deltas(state: &mut SimState) {
    for e in &mut state.entities {
        e.dx = 0.0;
        e.dy = 0.0;
        e.dz = 0.0;
        e.drot_x = 0.0;
        e.drot_y = 0.0;
        e.drot_z = 0.0;
    }
}

/// CrashPoseOnly contract: never carry readiness on the wire into apply.
fn zero_entity_flags(state: &mut SimState) {
    for e in &mut state.entities {
        e.flags = 0;
    }
}

/// Approximate per-tick displacement from two last-good poses (dt = publish interval proxy).
fn approx_velocity_from_two_frames(a: &LastGoodFrame, b: &LastGoodFrame) -> SimState {
    let mut state = sim_state_from_last_good(b);
    let tick_span = b.net_tick.saturating_sub(a.net_tick).max(1) as f32;
    // Assume net publishes at ~30Hz when approximating from wire frames.
    let interval = tick_span / 30.0;
    let scale = if interval > 0.0 {
        SIM_STATE_DT / interval
    } else {
        0.0
    };
    let prev_by_id: HashMap<u32, &SimEntity> = a.entities.iter().map(|e| (e.id, e)).collect();
    for e in &mut state.entities {
        if let Some(prev) = prev_by_id.get(&e.id) {
            e.dx = (e.x - prev.x) as f32 * scale;
            e.dy = (e.y - prev.y) as f32 * scale;
            e.dz = (e.z - prev.z) as f32 * scale;
        } else {
            e.dx = 0.0;
            e.dy = 0.0;
            e.dz = 0.0;
        }
        e.drot_x = 0.0;
        e.drot_y = 0.0;
        e.drot_z = 0.0;
    }
    state
}
