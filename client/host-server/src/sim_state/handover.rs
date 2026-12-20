//! Planned handover bundle wire codec, quarantine, and incoming host import (S20/S24/P1-4).

use alchemy_protocol::SimState;

use super::boot::SimStateImportKind;
use super::quarantine::{
    quarantine_room_snapshot_finiteness, quarantine_sim_state,
    resolve_expected_op_chain_hash_for_tip, HandoverBundleError,
};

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
