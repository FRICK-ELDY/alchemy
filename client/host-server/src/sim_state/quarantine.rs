//! Fail-closed quarantine checks for wire `SimState` and sparse `RoomSnapshot` payloads.

use alchemy_protocol::wire_crypto::sim_entity_is_finite;
use alchemy_protocol::{entity_holder_slot, SimState, RELEASE_LINEAR_SPEED_MAX};

use super::boot::{SimStateImportKind, SIM_STATE_DT};

/// Soft world bound for import quarantine (demo cell_origin≈0; not Spatial Interest).
pub const SIM_STATE_POS_ABS_MAX: f64 = 1.0e5;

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

/// Fail-closed quarantine errors for [`super::handover::PlannedHandoverBundle`] import (S20).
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

pub(super) fn quarantine_room_snapshot_finiteness(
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
pub(super) fn resolve_expected_op_chain_hash_for_tip(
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
