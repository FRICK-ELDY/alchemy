//! Planned handover / crash boot decisions for `…/sim_state` (x00b0 / mvcc_xpbd §4.8).
//!
//! # Guarantees
//! - Planned path: signed+AEAD SimState → quarantine → PhysicsWorld import (callers).
//! - Crash path: last-good preferred; 1 frame → velocity 0; unknown + no snapshot →
//!   [`BootDecision::FailClosed`] (no Manifest cold start).
//! - Non-finite / overspeed / bad holder rejected by quarantine helpers.
//! - P1-4: Planned / CrashPromote SceneStore restore pass world-injected
//!   `ALCHEMY_EXPECTED_OP_CHAIN_HASH` into quarantine; CrashPromote selects via
//!   [`select_best_crash_scene_candidate`]; Planned refuses boot when
//!   `scene_snapshot` is absent (`from_sim_state_wire` → `None`).
//!
//! # Non-guarantees
//! - App→host last-good IPC; automatic old-host `host_pub` discovery; cross-arch bit match;
//! - `drot` restore; supervisor wiring of [`HostBootMode`]; `…/edit`;
//! - world HTTP persistence of `op_chain_hash` (injection is env today).

use std::collections::HashMap;

use alchemy_protocol::wire_crypto::sim_entity_is_finite;
use alchemy_protocol::{entity_holder_slot, SimEntity, SimState, RELEASE_LINEAR_SPEED_MAX};

/// Physics tick period used when approximating velocity from frame deltas (60Hz).
pub const SIM_STATE_DT: f32 = 1.0 / 60.0;

/// Soft world bound for import quarantine (demo cell_origin≈0; not Spatial Interest).
pub const SIM_STATE_POS_ABS_MAX: f64 = 1.0e5;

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

/// Why [`quarantine_sim_state`] rejected a payload.
#[derive(Debug, Clone, PartialEq)]
pub enum QuarantineError {
    NonFinite {
        entity_id: u32,
    },
    Overspeed {
        entity_id: u32,
        speed: f32,
    },
    PosOutOfRange {
        entity_id: u32,
    },
    ScaleOutOfRange {
        entity_id: u32,
    },
    BadHolder {
        entity_id: u32,
        holder: u32,
    },
    EmptyEntities,
    /// Planned import: wire readiness flags must be non-zero (not crash `flags==0` sentinel).
    MissingReadinessFlags {
        entity_id: u32,
    },
}

impl std::fmt::Display for QuarantineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFinite { entity_id } => write!(f, "non-finite entity {entity_id}"),
            Self::Overspeed { entity_id, speed } => {
                write!(f, "entity {entity_id} speed {speed} exceeds clamp")
            }
            Self::PosOutOfRange { entity_id } => {
                write!(f, "entity {entity_id} position out of quarantine range")
            }
            Self::ScaleOutOfRange { entity_id } => {
                write!(f, "entity {entity_id} scale out of quarantine range")
            }
            Self::BadHolder { entity_id, holder } => {
                write!(f, "entity {entity_id} holder {holder} invalid")
            }
            Self::EmptyEntities => write!(f, "sim_state has no entities"),
            Self::MissingReadinessFlags { entity_id } => write!(
                f,
                "planned sim_state entity {entity_id} has flags=0 (readiness required)"
            ),
        }
    }
}

impl std::error::Error for QuarantineError {}

/// Reject non-finite / overspeed / OOB / bad holder before page write (fail-closed).
///
/// [`SimStateImportKind::Planned`] also requires every entity `flags != 0` so a blanked
/// readiness payload cannot silently keep cold masks and break trajectory DoD.
pub fn quarantine_sim_state(
    state: &SimState,
    import: SimStateImportKind,
) -> Result<(), QuarantineError> {
    if state.entities.is_empty() {
        return Err(QuarantineError::EmptyEntities);
    }
    let max_delta = RELEASE_LINEAR_SPEED_MAX * SIM_STATE_DT;
    let max_delta2 = max_delta * max_delta;
    let require_flags = import == SimStateImportKind::Planned;
    for e in &state.entities {
        if !sim_entity_is_finite(e) {
            return Err(QuarantineError::NonFinite { entity_id: e.id });
        }
        if e.x.abs() > SIM_STATE_POS_ABS_MAX
            || e.y.abs() > SIM_STATE_POS_ABS_MAX
            || e.z.abs() > SIM_STATE_POS_ABS_MAX
        {
            return Err(QuarantineError::PosOutOfRange { entity_id: e.id });
        }
        // S12: 0.0 means "unset" (keep Manifest / 1.0); non-zero matches live-edit scale bounds (0, 1000].
        const SIM_STATE_SCALE_MAX: f32 = 1000.0;
        for s in [e.sx, e.sy, e.sz] {
            if s != 0.0 && !(s > 0.0 && s <= SIM_STATE_SCALE_MAX) {
                return Err(QuarantineError::ScaleOutOfRange { entity_id: e.id });
            }
        }
        // 0 = none; non-zero must decode to a valid slot (`entity_holder_slot`).
        if e.holder != 0 && entity_holder_slot(e.holder).is_none() {
            return Err(QuarantineError::BadHolder {
                entity_id: e.id,
                holder: e.holder,
            });
        }
        if require_flags && e.flags == 0 {
            return Err(QuarantineError::MissingReadinessFlags { entity_id: e.id });
        }
        let speed2 = e.dx * e.dx + e.dy * e.dy + e.dz * e.dz;
        if speed2 > max_delta2 {
            return Err(QuarantineError::Overspeed {
                entity_id: e.id,
                speed: speed2.sqrt() / SIM_STATE_DT,
            });
        }
    }
    Ok(())
}

/// Complete planned-handover state bundle combining physics (`SimState`), sparse scene
/// (`RoomSnapshot` + `op_chain_hash`), and Dual-AST runtime state (S20/S24).
#[derive(Debug, Clone)]
pub struct PlannedHandoverBundle {
    pub sim_state: SimState,
    pub room_snapshot: alchemy_shared_sim::RoomSnapshot,
    pub duplicate_origins: Vec<alchemy_protocol::SimDuplicateOrigin>,
    pub dual_ast_state: alchemy_shared_sim::DualAstRuntimeState,
}

impl PlannedHandoverBundle {
    /// Encode `room_snapshot`, `duplicate_origins`, and `dual_ast_state` onto the wire `SimState`
    /// so `…/sim_state` carries the complete handover bundle (S24).
    pub fn into_sim_state_wire(mut self) -> SimState {
        let mut proto = self.room_snapshot.to_proto();
        proto.duplicate_origins = self.duplicate_origins;
        self.sim_state.scene_snapshot = Some(proto);
        self.sim_state.dual_ast_states = dual_ast_state_to_proto(&self.dual_ast_state);
        self.sim_state
    }

    /// Reconstruct a [`PlannedHandoverBundle`] from a wire `SimState` when `scene_snapshot`
    /// is present (S24). Returns `None` for legacy hosts that did not attach `scene_snapshot`.
    pub fn from_sim_state_wire(mut sim_state: SimState) -> Option<Self> {
        let proto = sim_state.scene_snapshot.take()?;
        let duplicate_origins = proto.duplicate_origins.clone();
        let room_snapshot = alchemy_shared_sim::RoomSnapshot::from_proto(&proto);
        let dual_ast_state = dual_ast_state_from_proto(&sim_state.dual_ast_states);
        sim_state.dual_ast_states.clear();
        Some(Self {
            sim_state,
            room_snapshot,
            duplicate_origins,
            dual_ast_state,
        })
    }
}

/// Encode [`alchemy_shared_sim::DualAstRuntimeState`] into wire `DualAstNodeState` entries (S24).
pub fn dual_ast_state_to_proto(
    state: &alchemy_shared_sim::DualAstRuntimeState,
) -> Vec<alchemy_protocol::DualAstNodeState> {
    state
        .states
        .iter()
        .map(|(&component_id, st)| alchemy_protocol::DualAstNodeState {
            component_id,
            output: st.output,
            prev_pulse: st.prev_pulse,
            timer_accum_sec: st.timer_accum_sec,
            initialized: st.initialized,
            has_last_applied_output: st.last_applied_output.is_some(),
            last_applied_output: st.last_applied_output.unwrap_or(0.0),
        })
        .collect()
}

/// Decode wire `DualAstNodeState` entries into [`alchemy_shared_sim::DualAstRuntimeState`] (S24).
pub fn dual_ast_state_from_proto(
    nodes: &[alchemy_protocol::DualAstNodeState],
) -> alchemy_shared_sim::DualAstRuntimeState {
    let mut states = std::collections::BTreeMap::new();
    for n in nodes {
        states.insert(
            n.component_id,
            alchemy_shared_sim::NodeRuntimeState {
                output: n.output,
                prev_pulse: n.prev_pulse,
                prev_button_pulse: None,
                timer_accum_sec: n.timer_accum_sec,
                initialized: n.initialized,
                last_applied_output: n.has_last_applied_output.then_some(n.last_applied_output),
            },
        );
    }
    alchemy_shared_sim::DualAstRuntimeState { states }
}

/// Fail-closed quarantine errors for [`PlannedHandoverBundle`] import (S20).
#[derive(Debug, Clone, PartialEq)]
pub enum HandoverBundleError {
    SimState(QuarantineError),
    OpChainHashMismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
    NonFiniteRoomProp {
        owner_id: u64,
        prop_key: u32,
    },
    NonFiniteExecPose {
        entity_id: u32,
    },
    InvalidDualAstState {
        component_id: u64,
    },
    MissingOpChainHash,
    /// Tip advanced (or non-zero hash) but `ALCHEMY_EXPECTED_OP_CHAIN_HASH` was not injected (P1-4).
    /// Used by both Planned (`resolve_planned_expected_op_chain_hash`) and CrashPromote
    /// (`resolve_crash_expected_op_chain_hash`).
    MissingExpectedOpChainHash,
    /// Planned wire `SimState` lacked `scene_snapshot` (P1-4 fail-closed).
    MissingPlannedSceneSnapshot,
    /// CrashPromote had scene candidates but none passed quarantine (P1-4).
    NoValidCrashSceneCandidate,
}

impl std::fmt::Display for HandoverBundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SimState(e) => write!(f, "handover sim_state quarantine failed: {e}"),
            Self::OpChainHashMismatch { .. } => {
                write!(f, "handover room_snapshot op_chain_hash mismatch")
            }
            Self::NonFiniteRoomProp { owner_id, prop_key } => {
                write!(
                    f,
                    "handover room_snapshot non-finite prop owner={owner_id} key={prop_key}"
                )
            }
            Self::NonFiniteExecPose { entity_id } => {
                write!(
                    f,
                    "handover room_snapshot non-finite exec_pose entity={entity_id}"
                )
            }
            Self::InvalidDualAstState { component_id } => {
                write!(
                    f,
                    "handover dual_ast invalid runtime state component={component_id}"
                )
            }
            Self::MissingOpChainHash => {
                write!(f, "scene_rev > 0 but op_chain_hash is zero (fail-closed)")
            }
            Self::MissingExpectedOpChainHash => {
                write!(
                    f,
                    "ALCHEMY_EXPECTED_OP_CHAIN_HASH required when scene_rev/op_chain_hash advanced"
                )
            }
            Self::MissingPlannedSceneSnapshot => {
                write!(
                    f,
                    "planned_handover SimState missing scene_snapshot (fail-closed)"
                )
            }
            Self::NoValidCrashSceneCandidate => {
                write!(
                    f,
                    "crash_promote: no crash scene candidate passed op_chain_hash quarantine"
                )
            }
        }
    }
}

impl std::error::Error for HandoverBundleError {}

fn prop_value_is_finite(val: &alchemy_shared_sim::PropValue) -> bool {
    match val {
        alchemy_shared_sim::PropValue::F32(v) => v.is_finite(),
        alchemy_shared_sim::PropValue::F32x3(v) => v.iter().all(|x| x.is_finite()),
        alchemy_shared_sim::PropValue::F32x4(v) => v.iter().all(|x| x.is_finite()),
        _ => true,
    }
}

/// Export a complete handover bundle from the outgoing host using a cached Dual-AST state (S24).
pub fn export_planned_handover_bundle_with_state(
    mut sim_state: SimState,
    ledger: &crate::live_edit::LiveEditLedger,
    dual_ast_state: alchemy_shared_sim::DualAstRuntimeState,
) -> PlannedHandoverBundle {
    sim_state.scene_rev = ledger.tip;
    PlannedHandoverBundle {
        sim_state,
        room_snapshot: ledger.room_snapshot(),
        duplicate_origins: ledger.export_duplicate_origins(),
        dual_ast_state,
    }
}

/// Export a complete handover bundle from the outgoing host (S20).
#[cfg(test)]
pub fn export_planned_handover_bundle(
    sim_state: SimState,
    ledger: &crate::live_edit::LiveEditLedger,
    dual_ast: &alchemy_shared_sim::DualAstKernel,
) -> PlannedHandoverBundle {
    export_planned_handover_bundle_with_state(sim_state, ledger, dual_ast.export_runtime_state())
}

fn quarantine_room_snapshot_finiteness(
    room_snapshot: &alchemy_shared_sim::RoomSnapshot,
) -> Result<(), HandoverBundleError> {
    for node in &room_snapshot.nodes {
        for (prop_key, val) in &node.props {
            if !prop_value_is_finite(val) {
                return Err(HandoverBundleError::NonFiniteRoomProp {
                    owner_id: u64::from(node.entity_id),
                    prop_key: *prop_key,
                });
            }
        }
    }
    for comp in &room_snapshot.components {
        for (prop_key, val) in &comp.props {
            if !prop_value_is_finite(val) {
                return Err(HandoverBundleError::NonFiniteRoomProp {
                    owner_id: comp.component_id,
                    prop_key: *prop_key,
                });
            }
        }
    }
    for pose in &room_snapshot.exec_poses {
        if !pose.pos.iter().all(|v| v.is_finite())
            || !pose.rot.iter().all(|v| v.is_finite())
            || !pose.scale.iter().all(|v| v.is_finite())
        {
            return Err(HandoverBundleError::NonFiniteExecPose {
                entity_id: pose.entity_id,
            });
        }
    }
    Ok(())
}

/// Tip 0 + zero hash may proceed without injection; otherwise world expectation is required (P1-4).
fn resolve_expected_op_chain_hash_for_tip(
    scene_rev: u64,
    op_chain_hash: [u8; 32],
    from_world: Option<[u8; 32]>,
) -> Result<[u8; 32], HandoverBundleError> {
    match from_world {
        Some(hash) => Ok(hash),
        None if scene_rev == 0 && op_chain_hash == [0u8; 32] => Ok([0u8; 32]),
        None => Err(HandoverBundleError::MissingExpectedOpChainHash),
    }
}

/// Resolve world-injected expected `op_chain_hash` for Planned quarantine (P1-4).
pub fn resolve_planned_expected_op_chain_hash(
    bundle: &PlannedHandoverBundle,
    from_world: Option<[u8; 32]>,
) -> Result<[u8; 32], HandoverBundleError> {
    resolve_expected_op_chain_hash_for_tip(
        bundle.sim_state.scene_rev,
        bundle.room_snapshot.op_chain_hash,
        from_world,
    )
}

/// Resolve world-injected expected `op_chain_hash` before CrashPromote selection (P1-4).
///
/// Any candidate with `scene_rev > 0` or a non-zero hash requires injection.
pub fn resolve_crash_expected_op_chain_hash(
    candidates: &[CrashSceneCandidate],
    from_world: Option<[u8; 32]>,
) -> Result<[u8; 32], HandoverBundleError> {
    let advanced = candidates
        .iter()
        .any(|c| c.scene_rev > 0 || c.room_snapshot.op_chain_hash != [0u8; 32]);
    if advanced {
        from_world.ok_or(HandoverBundleError::MissingExpectedOpChainHash)
    } else {
        Ok(from_world.unwrap_or([0u8; 32]))
    }
}

/// Fail-closed quarantine for a received [`PlannedHandoverBundle`] (S20).
pub fn quarantine_planned_handover_bundle(
    bundle: &PlannedHandoverBundle,
    expected_op_chain_hash: Option<[u8; 32]>,
) -> Result<(), HandoverBundleError> {
    quarantine_sim_state(&bundle.sim_state, SimStateImportKind::Planned)
        .map_err(HandoverBundleError::SimState)?;

    // Tip advanced with an all-zero chain hash is never valid (even if world expected zeros).
    if bundle.sim_state.scene_rev > 0 && bundle.room_snapshot.op_chain_hash == [0u8; 32] {
        return Err(HandoverBundleError::MissingOpChainHash);
    }
    match expected_op_chain_hash {
        Some(expected) => {
            if bundle.room_snapshot.op_chain_hash != expected {
                return Err(HandoverBundleError::OpChainHashMismatch {
                    expected,
                    actual: bundle.room_snapshot.op_chain_hash,
                });
            }
        }
        None if bundle.sim_state.scene_rev > 0
            || bundle.room_snapshot.op_chain_hash != [0u8; 32] =>
        {
            return Err(HandoverBundleError::MissingExpectedOpChainHash);
        }
        None => {}
    }

    quarantine_room_snapshot_finiteness(&bundle.room_snapshot)?;

    for (&cid, st) in &bundle.dual_ast_state.states {
        if !st.output.is_finite()
            || !st.timer_accum_sec.is_finite()
            || st.timer_accum_sec < 0.0
            || st.last_applied_output.is_some_and(|v| !v.is_finite())
        {
            return Err(HandoverBundleError::InvalidDualAstState { component_id: cid });
        }
    }

    Ok(())
}

/// Quarantine and import a [`PlannedHandoverBundle`] into the incoming host (S20).
pub fn apply_planned_handover_bundle(
    bundle: PlannedHandoverBundle,
    expected_op_chain_hash: Option<[u8; 32]>,
    ledger: &mut crate::live_edit::LiveEditLedger,
    dual_ast: &mut alchemy_shared_sim::DualAstKernel,
    canonical_ids: &std::collections::HashSet<u32>,
) -> Result<SimState, HandoverBundleError> {
    quarantine_planned_handover_bundle(&bundle, expected_op_chain_hash)?;
    ledger.restore_from_sim_state(
        &bundle.room_snapshot,
        &bundle.duplicate_origins,
        canonical_ids,
        &bundle.sim_state.entities,
    );
    dual_ast.import_runtime_state(bundle.dual_ast_state);
    Ok(bundle.sim_state)
}

/// Decode Planned wire state, require world expected hash, and restore ledger + Dual-AST (P1-4).
///
/// `from_sim_state_wire` → `None` is fail-closed ([`HandoverBundleError::MissingPlannedSceneSnapshot`]).
pub fn apply_planned_handover_from_wire(
    state: SimState,
    from_world_expected: Option<[u8; 32]>,
    ledger: &mut crate::live_edit::LiveEditLedger,
    dual_ast: &mut alchemy_shared_sim::DualAstKernel,
    canonical_ids: &std::collections::HashSet<u32>,
) -> Result<SimState, HandoverBundleError> {
    let bundle = PlannedHandoverBundle::from_sim_state_wire(state)
        .ok_or(HandoverBundleError::MissingPlannedSceneSnapshot)?;
    let expected = resolve_planned_expected_op_chain_hash(&bundle, from_world_expected)?;
    apply_planned_handover_bundle(bundle, Some(expected), ledger, dual_ast, canonical_ids)
}

/// Candidate sparse `RoomSnapshot` + `scene_rev` held by a surviving client during
/// `CrashPromote` (S25).
#[derive(Debug, Clone)]
pub struct CrashSceneCandidate {
    pub scene_rev: u64,
    pub room_snapshot: alchemy_shared_sim::RoomSnapshot,
    pub duplicate_origins: Vec<alchemy_protocol::SimDuplicateOrigin>,
}

impl CrashSceneCandidate {
    /// Construct from a wire `SceneSnapshot` and `scene_rev` (S25).
    pub fn from_proto(scene_rev: u64, proto: &alchemy_protocol::SceneSnapshot) -> Self {
        Self {
            scene_rev,
            room_snapshot: alchemy_shared_sim::RoomSnapshot::from_proto(proto),
            duplicate_origins: proto.duplicate_origins.clone(),
        }
    }
}

/// Fail-closed quarantine for a [`CrashSceneCandidate`] before promoting it into the new
/// host's [`crate::live_edit::LiveEditLedger`] (S25).
pub fn quarantine_crash_scene_candidate(
    candidate: &CrashSceneCandidate,
    expected_op_chain_hash: Option<[u8; 32]>,
) -> Result<(), HandoverBundleError> {
    // Tip advanced with an all-zero chain hash is never valid (even if world expected zeros).
    if candidate.scene_rev > 0 && candidate.room_snapshot.op_chain_hash == [0u8; 32] {
        return Err(HandoverBundleError::MissingOpChainHash);
    }
    match expected_op_chain_hash {
        Some(expected) => {
            if candidate.room_snapshot.op_chain_hash != expected {
                return Err(HandoverBundleError::OpChainHashMismatch {
                    expected,
                    actual: candidate.room_snapshot.op_chain_hash,
                });
            }
        }
        None if candidate.scene_rev > 0 || candidate.room_snapshot.op_chain_hash != [0u8; 32] => {
            return Err(HandoverBundleError::MissingExpectedOpChainHash);
        }
        None => {}
    }

    quarantine_room_snapshot_finiteness(&candidate.room_snapshot)
}

/// Deterministically select the highest `scene_rev` candidate that passes fail-closed
/// quarantine (tie-breaker: lexicographically largest `op_chain_hash` · S25 / P1-4).
pub fn select_best_crash_scene_candidate(
    candidates: Vec<CrashSceneCandidate>,
    expected_op_chain_hash: Option<[u8; 32]>,
) -> Option<CrashSceneCandidate> {
    candidates
        .into_iter()
        .filter(|c| quarantine_crash_scene_candidate(c, expected_op_chain_hash).is_ok())
        .max_by(|a, b| {
            a.scene_rev.cmp(&b.scene_rev).then_with(|| {
                a.room_snapshot
                    .op_chain_hash
                    .cmp(&b.room_snapshot.op_chain_hash)
            })
        })
}

/// Collect scene candidates from a crash boot `SimState` and select the best (P1-4).
///
/// Today the sole seed is the surviving old-host `scene_snapshot`; additional peer
/// candidates can be appended by callers before selection.
pub fn crash_scene_candidates_from_sim_state(state: &SimState) -> Vec<CrashSceneCandidate> {
    match state.scene_snapshot.as_ref() {
        Some(proto) => vec![CrashSceneCandidate::from_proto(state.scene_rev, proto)],
        None => Vec::new(),
    }
}

/// Select + promote the best crash scene candidate into the ledger (S25 / P1-4).
///
/// - No candidates → `Ok(None)` (pose-only crash seed without SceneStore).
/// - Tip advanced without world expectation → [`HandoverBundleError::MissingExpectedOpChainHash`].
/// - Candidates present but all fail quarantine → [`HandoverBundleError::NoValidCrashSceneCandidate`].
pub fn apply_best_crash_scene_promotion(
    candidates: Vec<CrashSceneCandidate>,
    from_world_expected: Option<[u8; 32]>,
    ledger: &mut crate::live_edit::LiveEditLedger,
    canonical_ids: &std::collections::HashSet<u32>,
    entities: &[SimEntity],
) -> Result<Option<u64>, HandoverBundleError> {
    if candidates.is_empty() {
        return Ok(None);
    }
    let expected = resolve_crash_expected_op_chain_hash(&candidates, from_world_expected)?;
    let chosen = select_best_crash_scene_candidate(candidates, Some(expected))
        .ok_or(HandoverBundleError::NoValidCrashSceneCandidate)?;
    let tip =
        apply_crash_scene_promotion(&chosen, Some(expected), ledger, canonical_ids, entities)?;
    Ok(Some(tip))
}

/// Quarantine and promote a [`CrashSceneCandidate`] into the incoming crash-promoted host's
/// [`crate::live_edit::LiveEditLedger`] (S25).
pub fn apply_crash_scene_promotion(
    candidate: &CrashSceneCandidate,
    expected_op_chain_hash: Option<[u8; 32]>,
    ledger: &mut crate::live_edit::LiveEditLedger,
    canonical_ids: &std::collections::HashSet<u32>,
    entities: &[SimEntity],
) -> Result<u64, HandoverBundleError> {
    quarantine_crash_scene_candidate(candidate, expected_op_chain_hash)?;
    ledger.restore_from_sim_state(
        &candidate.room_snapshot,
        &candidate.duplicate_origins,
        canonical_ids,
        entities,
    );
    if candidate.scene_rev != 0 {
        ledger.raise_tip_to(candidate.scene_rev);
    }
    Ok(ledger.tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(id: u32, x: f64, dx: f32) -> SimEntity {
        SimEntity {
            id,
            x,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            dx,
            dy: 0.0,
            dz: 0.0,
            drot_x: 0.0,
            drot_y: 0.0,
            drot_z: 0.0,
            holder: 0,
            flags: 0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
        }
    }

    #[test]
    fn boot_mode_env_parse() {
        assert_eq!(
            HostBootMode::from_env_value(Some("planned_handover")).unwrap(),
            HostBootMode::PlannedHandover
        );
        assert_eq!(
            HostBootMode::from_env_value(Some("crash_promote")).unwrap(),
            HostBootMode::CrashPromote
        );
        assert_eq!(
            HostBootMode::from_env_value(None).unwrap(),
            HostBootMode::ColdStart
        );
        assert!(HostBootMode::from_env_value(Some("planned-handover")).is_err());
        assert!(HostBootMode::from_env_value(Some("nope")).is_err());
    }

    #[test]
    fn expected_op_chain_hash_hex_parse_p1_4() {
        assert_eq!(parse_expected_op_chain_hash_hex(None).unwrap(), None);
        assert_eq!(parse_expected_op_chain_hash_hex(Some("")).unwrap(), None);
        assert_eq!(parse_expected_op_chain_hash_hex(Some("  ")).unwrap(), None);
        let hex = "aa".repeat(32);
        let parsed = parse_expected_op_chain_hash_hex(Some(&hex))
            .unwrap()
            .unwrap();
        assert_eq!(parsed, [0xAAu8; 32]);
        assert!(parse_expected_op_chain_hash_hex(Some("abcd")).is_err());
        assert!(parse_expected_op_chain_hash_hex(Some(&("zz".repeat(32)))).is_err());
    }

    #[test]
    fn resolve_planned_expected_requires_world_hash_when_tip_advanced_p1_4() {
        let mut led = crate::live_edit::LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
        let _ = led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        });
        let mut sim_e = entity(10, 1.0, 0.0);
        sim_e.flags = 1;
        let bundle = export_planned_handover_bundle(
            SimState {
                protocol_pin: "pin".into(),
                room_id: "local".into(),
                entities: vec![sim_e],
                ..Default::default()
            },
            &led,
            &alchemy_shared_sim::DualAstKernel::new(),
        );
        assert!(matches!(
            resolve_planned_expected_op_chain_hash(&bundle, None),
            Err(HandoverBundleError::MissingExpectedOpChainHash)
        ));
        assert_eq!(
            resolve_planned_expected_op_chain_hash(&bundle, Some(led.op_chain_hash)).unwrap(),
            led.op_chain_hash
        );
    }

    #[test]
    fn apply_planned_handover_from_wire_fail_closed_without_scene_snapshot_p1_4() {
        let mut sim_e = entity(10, 1.0, 0.0);
        sim_e.flags = 1;
        let state = SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![sim_e],
            scene_snapshot: None,
            ..Default::default()
        };
        let mut led = crate::live_edit::LiveEditLedger::default();
        let mut ast = alchemy_shared_sim::DualAstKernel::new();
        let canonical = std::collections::HashSet::from([10u32]);
        assert_eq!(
            apply_planned_handover_from_wire(
                state,
                Some([1u8; 32]),
                &mut led,
                &mut ast,
                &canonical
            ),
            Err(HandoverBundleError::MissingPlannedSceneSnapshot)
        );
    }

    #[test]
    fn apply_planned_handover_from_wire_requires_world_hash_and_rejects_mismatch_p1_4() {
        let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
        assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
        let _ = outgoing_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        });
        let mut sim_e = entity(10, 1.0, 0.0);
        sim_e.flags = 1;
        let wire = export_planned_handover_bundle(
            SimState {
                protocol_pin: "pin".into(),
                room_id: "local".into(),
                entities: vec![sim_e],
                ..Default::default()
            },
            &outgoing_led,
            &alchemy_shared_sim::DualAstKernel::new(),
        )
        .into_sim_state_wire();
        let canonical = std::collections::HashSet::from([10u32]);

        assert_eq!(
            apply_planned_handover_from_wire(
                wire.clone(),
                None,
                &mut crate::live_edit::LiveEditLedger::default(),
                &mut alchemy_shared_sim::DualAstKernel::new(),
                &canonical,
            ),
            Err(HandoverBundleError::MissingExpectedOpChainHash)
        );
        assert_eq!(
            apply_planned_handover_from_wire(
                wire.clone(),
                Some([0xFFu8; 32]),
                &mut crate::live_edit::LiveEditLedger::default(),
                &mut alchemy_shared_sim::DualAstKernel::new(),
                &canonical,
            ),
            Err(HandoverBundleError::OpChainHashMismatch {
                expected: [0xFFu8; 32],
                actual: outgoing_led.op_chain_hash,
            })
        );

        let mut led = crate::live_edit::LiveEditLedger::default();
        let mut ast = alchemy_shared_sim::DualAstKernel::new();
        let _ = apply_planned_handover_from_wire(
            wire,
            Some(outgoing_led.op_chain_hash),
            &mut led,
            &mut ast,
            &canonical,
        )
        .expect("matching world hash must restore");
        assert!(led.contains_entity(10));
        assert_eq!(led.op_chain_hash, outgoing_led.op_chain_hash);
    }

    #[test]
    fn crash_fail_closed_unknown_without_snapshot() {
        let d = decide_boot(BootSource::Crash {
            last_good: vec![],
            snapshot: None,
        });
        match d {
            BootDecision::FailClosed { reason } => {
                assert!(reason.contains("last-good"));
            }
            BootDecision::Start { cold_manifest, .. } => {
                panic!("must not cold-start; cold_manifest={cold_manifest}");
            }
        }
    }

    #[test]
    fn crash_handover_single_frame_velocity_zero() {
        let frame = LastGoodFrame {
            sim_tick: 3,
            net_tick: 1,
            entities: vec![entity(7, 1.0, 9.0)],
        };
        let d = decide_boot(BootSource::Crash {
            last_good: vec![frame],
            snapshot: None,
        });
        let BootDecision::Start {
            state: Some(state),
            cold_manifest: false,
            import: Some(SimStateImportKind::CrashPoseOnly),
        } = d
        else {
            panic!("expected start from single last-good");
        };
        assert_eq!(state.entities[0].dx, 0.0);
        assert_eq!(state.entities[0].dy, 0.0);
        assert_eq!(state.entities[0].dz, 0.0);
        assert_eq!(state.entities[0].flags, 0);
    }

    #[test]
    fn crash_two_frames_approximates_delta() {
        let a = LastGoodFrame {
            sim_tick: 1,
            net_tick: 1,
            entities: vec![entity(1, 0.0, 0.0)],
        };
        let b = LastGoodFrame {
            sim_tick: 2,
            net_tick: 2,
            entities: vec![entity(1, 1.0, 0.0)],
        };
        let d = decide_boot(BootSource::Crash {
            last_good: vec![a, b],
            snapshot: None,
        });
        let BootDecision::Start {
            state: Some(state), ..
        } = d
        else {
            panic!("expected approx start");
        };
        // 1m over ~1/30s → ~30 m/s; scaled to 60Hz tick ≈ 0.5 m displacement.
        assert!(state.entities[0].dx > 0.0);
    }

    #[test]
    fn quarantine_rejects_nan_and_overspeed() {
        let mut state = SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![entity(1, 0.0, 0.0)],
            ..Default::default()
        };
        assert!(quarantine_sim_state(&state, SimStateImportKind::CrashPoseOnly).is_ok());
        state.entities[0].dx = f32::NAN;
        assert!(matches!(
            quarantine_sim_state(&state, SimStateImportKind::CrashPoseOnly),
            Err(QuarantineError::NonFinite { .. })
        ));
        state.entities[0].dx = RELEASE_LINEAR_SPEED_MAX; // per-tick ≈ 20m → overspeed
        state.entities[0].dy = 0.0;
        state.entities[0].dz = 0.0;
        assert!(matches!(
            quarantine_sim_state(&state, SimStateImportKind::CrashPoseOnly),
            Err(QuarantineError::Overspeed { .. })
        ));
    }

    #[test]
    fn planned_quarantine_rejects_all_zero_flags() {
        let mut state = SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![entity(1, 0.0, 0.0)],
            ..Default::default()
        };
        state.entities[0].flags = 0;
        assert!(matches!(
            quarantine_sim_state(&state, SimStateImportKind::Planned),
            Err(QuarantineError::MissingReadinessFlags { .. })
        ));
        state.entities[0].flags = 1; // ALLOCATED-ish non-zero
        assert!(quarantine_sim_state(&state, SimStateImportKind::Planned).is_ok());
    }

    #[test]
    fn planned_handover_bundle_preserves_scene_store_dual_ast_and_op_chain_hash_s20() {
        let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
        assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
        assert!(outgoing_led
            .apply_attach_component(10, 501, alchemy_shared_sim::ComponentKind::Logic)
            .is_success());
        let commit = alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        };
        let _ = outgoing_led.bump_tip_sign_and_log(commit);
        let expected_hash = outgoing_led.op_chain_hash;

        let mut outgoing_ast = alchemy_shared_sim::DualAstKernel::new();
        let mut ast_state = alchemy_shared_sim::DualAstRuntimeState::default();
        ast_state.states.insert(
            501,
            alchemy_shared_sim::NodeRuntimeState {
                output: 1.0,
                prev_pulse: 3,
                prev_button_pulse: None,
                timer_accum_sec: 0.42,
                initialized: true,
                last_applied_output: Some(1.0),
            },
        );
        outgoing_ast.import_runtime_state(ast_state.clone());

        let mut sim_e = entity(10, 1.5, 0.0);
        sim_e.flags = 1;
        let sim_state = SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![sim_e],
            ..Default::default()
        };

        let bundle = export_planned_handover_bundle(sim_state, &outgoing_led, &outgoing_ast);

        // Fail-closed: mismatched op_chain_hash must be rejected.
        let bad_hash = [0xFF; 32];
        assert!(matches!(
            quarantine_planned_handover_bundle(&bundle, Some(bad_hash)),
            Err(HandoverBundleError::OpChainHashMismatch { .. })
        ));

        // Fail-closed: non-finite Dual-AST timer must be rejected.
        let mut corrupt_bundle = bundle.clone();
        corrupt_bundle
            .dual_ast_state
            .states
            .get_mut(&501)
            .unwrap()
            .timer_accum_sec = f32::NAN;
        assert!(matches!(
            quarantine_planned_handover_bundle(&corrupt_bundle, Some(expected_hash)),
            Err(HandoverBundleError::InvalidDualAstState { component_id: 501 })
        ));

        // Happy path: incoming host restores SceneStore, components, Dual-AST state, and op_chain_hash.
        let mut incoming_led = crate::live_edit::LiveEditLedger::default();
        let mut incoming_ast = alchemy_shared_sim::DualAstKernel::new();
        let canonical = std::collections::HashSet::from([10u32]);
        let restored_sim = apply_planned_handover_bundle(
            bundle,
            Some(expected_hash),
            &mut incoming_led,
            &mut incoming_ast,
            &canonical,
        )
        .expect("apply planned handover bundle");

        assert_eq!(restored_sim.entities.len(), 1);
        assert!(incoming_led.contains_entity(10));
        assert!(incoming_led.store().component(501).is_some());
        assert_eq!(incoming_led.op_chain_hash, expected_hash);
        assert_eq!(incoming_ast.export_runtime_state(), ast_state);
    }

    #[test]
    fn planned_quarantine_rejects_tip_advanced_zero_hash_even_with_world_expectation_p1_4() {
        let mut led = crate::live_edit::LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
        let _ = led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        });
        let mut sim_e = entity(10, 1.0, 0.0);
        sim_e.flags = 1;
        let mut bundle = export_planned_handover_bundle(
            SimState {
                protocol_pin: "pin".into(),
                room_id: "local".into(),
                entities: vec![sim_e],
                ..Default::default()
            },
            &led,
            &alchemy_shared_sim::DualAstKernel::new(),
        );
        bundle.room_snapshot.op_chain_hash = [0u8; 32];
        assert!(bundle.sim_state.scene_rev > 0);
        assert_eq!(
            quarantine_planned_handover_bundle(&bundle, Some([0u8; 32])),
            Err(HandoverBundleError::MissingOpChainHash)
        );
        assert_eq!(
            quarantine_planned_handover_bundle(&bundle, None),
            Err(HandoverBundleError::MissingOpChainHash)
        );
    }

    #[test]
    fn s24_planned_handover_bundle_wire_roundtrip_preserves_dual_ast_and_scene() {
        let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
        assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
        assert!(outgoing_led
            .apply_attach_component(10, 501, alchemy_shared_sim::ComponentKind::Logic)
            .is_success());
        let mut outgoing_ast = alchemy_shared_sim::DualAstKernel::new();
        outgoing_ast.import_runtime_state(alchemy_shared_sim::DualAstRuntimeState {
            states: std::collections::BTreeMap::from([(
                501,
                alchemy_shared_sim::NodeRuntimeState {
                    output: 0.75,
                    prev_pulse: 2,
                    prev_button_pulse: None,
                    timer_accum_sec: 1.5,
                    initialized: true,
                    last_applied_output: Some(0.5),
                },
            )]),
        });
        let expected_ast = outgoing_ast.export_runtime_state();
        let mut sim_e = entity(10, 1.0, 0.0);
        sim_e.flags = 1;
        let sim_state = SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![sim_e],
            ..Default::default()
        };
        let wire_sim = export_planned_handover_bundle(sim_state, &outgoing_led, &outgoing_ast)
            .into_sim_state_wire();
        assert_eq!(wire_sim.dual_ast_states.len(), 1);
        assert!(wire_sim.scene_snapshot.is_some());

        let decoded = PlannedHandoverBundle::from_sim_state_wire(wire_sim)
            .expect("wire SimState with scene_snapshot must decode into PlannedHandoverBundle");
        let mut incoming_led = crate::live_edit::LiveEditLedger::default();
        let mut incoming_ast = alchemy_shared_sim::DualAstKernel::new();
        let canonical = std::collections::HashSet::from([10u32]);
        let _ = apply_planned_handover_bundle(
            decoded,
            Some(outgoing_led.op_chain_hash),
            &mut incoming_led,
            &mut incoming_ast,
            &canonical,
        )
        .expect("wire roundtrip handover must pass quarantine");
        assert_eq!(incoming_ast.export_runtime_state(), expected_ast);
        assert!(incoming_led.store().component(501).is_some());
    }

    #[test]
    fn s25_crash_promote_selects_highest_valid_scene_rev_and_restores_ledger() {
        // Peer A has an older valid snapshot (rev 3).
        let mut peer_a_led = crate::live_edit::LiveEditLedger::default();
        assert!(peer_a_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Table".into()));
        let _ = peer_a_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        });
        let cand_a = CrashSceneCandidate {
            scene_rev: 3,
            room_snapshot: peer_a_led.room_snapshot(),
            duplicate_origins: peer_a_led.export_duplicate_origins(),
        };

        // Peer B has a newer valid snapshot (rev 7) with a Light component attached.
        let mut peer_b_led = crate::live_edit::LiveEditLedger::default();
        assert!(peer_b_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Table".into()));
        assert!(peer_b_led
            .apply_attach_component(10, 701, alchemy_shared_sim::ComponentKind::Light)
            .is_success());
        let _ = peer_b_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        });
        let expected_hash_b = peer_b_led.op_chain_hash;
        let cand_b = CrashSceneCandidate {
            scene_rev: 7,
            room_snapshot: peer_b_led.room_snapshot(),
            duplicate_origins: peer_b_led.export_duplicate_origins(),
        };

        // Peer C claims rev 99 but has a zero op_chain_hash -> must be rejected fail-closed.
        let mut bad_snap = peer_b_led.room_snapshot();
        bad_snap.op_chain_hash = [0u8; 32];
        let cand_c_corrupt = CrashSceneCandidate {
            scene_rev: 99,
            room_snapshot: bad_snap,
            duplicate_origins: vec![],
        };
        assert_eq!(
            quarantine_crash_scene_candidate(&cand_c_corrupt, Some(expected_hash_b)),
            Err(HandoverBundleError::MissingOpChainHash)
        );
        assert_eq!(
            quarantine_crash_scene_candidate(&cand_a, None),
            Err(HandoverBundleError::MissingExpectedOpChainHash)
        );

        // World expectation matches peer B; peer A mismatches and peer C is zero-hash.
        let chosen = select_best_crash_scene_candidate(
            vec![cand_a, cand_c_corrupt, cand_b],
            Some(expected_hash_b),
        )
        .expect("must select highest valid scene_rev candidate");
        assert_eq!(chosen.scene_rev, 7);

        let mut promoted_led = crate::live_edit::LiveEditLedger::default();
        let canonical = std::collections::HashSet::from([10u32]);
        let entities = vec![entity(10, 1.0, 0.0)];
        let new_tip = apply_crash_scene_promotion(
            &chosen,
            Some(expected_hash_b),
            &mut promoted_led,
            &canonical,
            &entities,
        )
        .expect("crash promotion must succeed");

        assert_eq!(new_tip, 7);
        assert_eq!(promoted_led.op_chain_hash, expected_hash_b);
        assert!(promoted_led.store().component(701).is_some());
    }

    #[test]
    fn apply_best_crash_scene_promotion_wires_select_and_rejects_all_bad_p1_4() {
        let mut good_led = crate::live_edit::LiveEditLedger::default();
        assert!(good_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Table".into()));
        let _ = good_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
            accepted: true,
            ..Default::default()
        });
        let expected = good_led.op_chain_hash;
        let good = CrashSceneCandidate {
            scene_rev: 4,
            room_snapshot: good_led.room_snapshot(),
            duplicate_origins: good_led.export_duplicate_origins(),
        };
        let mut bad_snap = good.room_snapshot.clone();
        bad_snap.op_chain_hash = [0u8; 32];
        let bad = CrashSceneCandidate {
            scene_rev: 99,
            room_snapshot: bad_snap,
            duplicate_origins: vec![],
        };

        let mut led = crate::live_edit::LiveEditLedger::default();
        let canonical = std::collections::HashSet::from([10u32]);
        let entities = vec![entity(10, 1.0, 0.0)];

        // Tip advanced without world expectation → fail-closed.
        assert_eq!(
            apply_best_crash_scene_promotion(
                vec![good.clone()],
                None,
                &mut crate::live_edit::LiveEditLedger::default(),
                &canonical,
                &entities,
            ),
            Err(HandoverBundleError::MissingExpectedOpChainHash)
        );

        // Mismatch expected hash → no valid candidate after quarantine.
        assert_eq!(
            apply_best_crash_scene_promotion(
                vec![good.clone()],
                Some([0xFFu8; 32]),
                &mut crate::live_edit::LiveEditLedger::default(),
                &canonical,
                &entities,
            ),
            Err(HandoverBundleError::NoValidCrashSceneCandidate)
        );

        let tip = apply_best_crash_scene_promotion(
            vec![bad.clone(), good],
            Some(expected),
            &mut led,
            &canonical,
            &entities,
        )
        .expect("valid candidate must promote")
        .expect("Some tip");
        assert_eq!(tip, 4);
        assert_eq!(led.op_chain_hash, expected);

        // Zero-hash advanced tip still rejected even with a world expectation.
        assert_eq!(
            apply_best_crash_scene_promotion(
                vec![bad],
                Some(expected),
                &mut crate::live_edit::LiveEditLedger::default(),
                &canonical,
                &entities,
            ),
            Err(HandoverBundleError::NoValidCrashSceneCandidate)
        );
        assert_eq!(
            apply_best_crash_scene_promotion(
                vec![],
                None,
                &mut crate::live_edit::LiveEditLedger::default(),
                &canonical,
                &entities,
            )
            .unwrap(),
            None
        );
    }
}
