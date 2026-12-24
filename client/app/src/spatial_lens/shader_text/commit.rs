//! Host `EditCommit` decoding helpers for Shader two-phase Apply (s-1051).
//!
//! Guarantees:
//! - Extracts `entity_remap` / `component_remap` tables from Phase A `EditSpawnPrefab` commits.
//! - Maps wire `edit_reject::*` codes to concise diagnostic labels without panicking.
//!
//! Non-guarantees:
//! - Transport signing or Zenoh publication (handled by `inspector_edit`).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{edit_reject, EditCommit, EditOp, EditSpawnPrefab};
use alchemy_shared_sim::ShaderDiffPlan;

/// Two-phase Apply RTT state machine for Shader DSL text surface (s-1051).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ShaderApplyPhase {
    /// No apply in flight.
    #[default]
    Idle,
    /// Phase A (`EditSpawnPrefab`) is in flight; awaiting host `EditCommit` with remap tables.
    AwaitingPhaseA {
        op_id: u64,
        plan: Box<ShaderDiffPlan>,
    },
    /// Phase B (`apply_batch`) is in flight; awaiting host `EditCommit`.
    AwaitingPhaseB { op_id: u64 },
    /// Apply failed (Phase A aborted with no changes, or Phase B failed after Phase A).
    Failed {
        message: String,
        phase_b_partial: bool,
    },
}

/// Transport dispatch payload produced by [`super::state::ShaderTextSurfaceState::prepare_apply`]
/// or [`super::state::ShaderTextSurfaceState::on_edit_commit`] (s-1051).
#[derive(Clone, Debug, PartialEq)]
pub enum ShaderApplyDispatch {
    /// Phase A: publish `EditSpawnPrefab`; caller must call `mark_phase_a_in_flight(op_id, plan)`.
    PhaseASpawnPrefab {
        spawn_prefab: EditSpawnPrefab,
        plan: Box<ShaderDiffPlan>,
    },
    /// Phase B (or existing-only single-batch): publish `apply_batch`; caller must call
    /// `mark_phase_b_in_flight(op_id)`.
    PhaseBBatch { ops: Vec<EditOp> },
}

pub(super) type SpawnRemaps = (Vec<(u32, u32)>, Vec<(u64, u64)>);

/// Extract `(entity_remap, component_remap)` from a host Phase A `EditSpawnPrefab` commit.
pub(super) fn extract_spawn_remaps(commit: &EditCommit) -> Option<SpawnRemaps> {
    for edit_op in &commit.ops {
        if let Some(Op::SpawnPrefab(ref sp)) = edit_op.op {
            let er = sp
                .entity_remap
                .iter()
                .map(|m| (m.old_entity_id, m.new_entity_id))
                .collect();
            let cr = sp
                .component_remap
                .iter()
                .map(|m| (m.old_component_id, m.new_component_id))
                .collect();
            return Some((er, cr));
        }
    }
    None
}

/// Human-readable label for a wire `edit_reject::*` rejection code.
pub(super) fn reject_reason_label(reason: u32) -> &'static str {
    match reason {
        edit_reject::AUTH => "AUTH",
        edit_reject::SOFT_LEASE => "SOFT_LEASE",
        edit_reject::STALE_PRECONDITION => "STALE_PRECONDITION",
        edit_reject::NOT_FOUND => "NOT_FOUND",
        edit_reject::PAYLOAD => "PAYLOAD",
        edit_reject::OP_UNSUPPORTED => "OP_UNSUPPORTED",
        edit_reject::OPS_COUNT => "OPS_COUNT",
        edit_reject::RATE => "RATE",
        edit_reject::APPLY => "APPLY",
        _ => "REJECTED",
    }
}
