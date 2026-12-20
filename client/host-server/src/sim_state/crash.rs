//! CrashPromote scene candidate quarantine, selection, and ledger promotion (S25/P1-4).

use alchemy_protocol::{SimEntity, SimState};

use super::quarantine::{quarantine_room_snapshot_finiteness, HandoverBundleError};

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
