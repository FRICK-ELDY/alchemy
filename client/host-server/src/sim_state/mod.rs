//! Planned handover / crash boot decisions for `…/sim_state` (x00b0 / mvcc_xpbd §4.8).
//!
//! # Guarantees
//! - Planned path: signed+AEAD SimState → quarantine → PhysicsWorld import (callers).
//! - Crash path: last-good preferred; 1 frame → velocity 0; unknown + no snapshot →
//!   [`BootDecision::FailClosed`] (no Manifest cold start).
//! - Non-finite / overspeed / bad holder rejected by quarantine helpers.
//! - P1-4: Planned / CrashPromote SceneStore restore pass world-injected
//!   `ALCHEMY_EXPECTED_OP_CHAIN_HASH` into quarantine; CrashPromote selects via
//!   [`crash::select_best_crash_scene_candidate`]; Planned refuses boot when
//!   `scene_snapshot` is absent (`from_sim_state_wire` → `None`).
//!
//! # Non-guarantees
//! - App→host last-good IPC; automatic old-host `host_pub` discovery; cross-arch bit match;
//! - `drot` restore; supervisor wiring of [`HostBootMode`]; `…/edit`;
//! - world HTTP persistence of `op_chain_hash` (injection is env today).

mod boot;
mod crash;
mod handover;
mod quarantine;

#[cfg(test)]
mod tests;

pub use boot::{
    decide_boot, expected_op_chain_hash_from_env, BootDecision, BootSource, HostBootMode,
    SimStateImportKind,
};
#[cfg(test)]
pub use boot::{parse_expected_op_chain_hash_hex, LastGoodFrame};
pub use crash::{apply_best_crash_scene_promotion, crash_scene_candidates_from_sim_state};
#[cfg(test)]
pub use crash::{
    apply_crash_scene_promotion, quarantine_crash_scene_candidate,
    select_best_crash_scene_candidate, CrashSceneCandidate,
};
#[cfg(test)]
pub use handover::{
    apply_planned_handover_bundle, export_planned_handover_bundle,
    quarantine_planned_handover_bundle, resolve_planned_expected_op_chain_hash,
    PlannedHandoverBundle,
};
pub use handover::{apply_planned_handover_from_wire, export_planned_handover_bundle_with_state};
pub use quarantine::quarantine_sim_state;
#[cfg(test)]
pub use quarantine::{HandoverBundleError, QuarantineError};
