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

/// Encode [`alchemy_shared_sim::DualAstRuntimeState`] into wire `DualAstNodeState` entries (S24 / s-910).
pub fn dual_ast_state_to_proto(
    state: &alchemy_shared_sim::DualAstRuntimeState,
) -> Vec<alchemy_protocol::DualAstNodeState> {
    let mut out = Vec::with_capacity(state.states.len() + state.formula_states.len());
    for (&component_id, st) in &state.states {
        out.push(alchemy_protocol::DualAstNodeState {
            component_id,
            output: st.output,
            prev_pulse: st.prev_pulse,
            timer_accum_sec: st.timer_accum_sec,
            initialized: st.initialized,
            has_last_applied_output: st.last_applied_output.is_some(),
            last_applied_output: st.last_applied_output.unwrap_or(0.0),
            has_prev_button_pulse: st.prev_button_pulse.is_some(),
            prev_button_pulse: st.prev_button_pulse.unwrap_or(0),
            ..Default::default()
        });
    }
    for (&component_id, st) in &state.formula_states {
        let delay_len =
            usize::from(st.pending_delay_len).min(alchemy_shared_sim::MAX_PENDING_DELAYS_PER_NODE);
        let mut msg = alchemy_protocol::DualAstNodeState {
            component_id,
            prev_pulse: st.prev_pulse,
            timer_accum_sec: st.timer_accum_sec,
            initialized: st.initialized,
            is_formula_node: true,
            has_prev_button_pulse: st.prev_button_pulse.is_some(),
            prev_button_pulse: st.prev_button_pulse.unwrap_or(0),
            prev_grabbed: st.prev_grabbed,
            prev_contact: st.prev_contact,
            prev_gaze: st.prev_gaze,
            pending_delay_sec: st.pending_delays[..delay_len].to_vec(),
            ..Default::default()
        };
        if let Some(val) = st.value {
            msg.has_formula_value = true;
            encode_formula_value_primary(val, &mut msg);
        }
        if let Some(val) = st.last_applied_value {
            msg.has_last_applied_formula_value = true;
            encode_formula_value_last_applied(val, &mut msg);
        }
        out.push(msg);
    }
    out
}

fn encode_formula_value_primary(
    val: alchemy_shared_sim::FormulaValue,
    msg: &mut alchemy_protocol::DualAstNodeState,
) {
    use alchemy_shared_sim::FormulaValue;
    msg.formula_value_type = val.value_type() as u32;
    match val {
        FormulaValue::Bool(b) => msg.formula_bool = b,
        FormulaValue::I32(i) => msg.formula_i32 = i,
        FormulaValue::F32(f) => msg.formula_f0 = f,
        FormulaValue::Vec3(a) => {
            msg.formula_f0 = a[0];
            msg.formula_f1 = a[1];
            msg.formula_f2 = a[2];
        }
        FormulaValue::Quat(q) => {
            msg.formula_f0 = q[0];
            msg.formula_f1 = q[1];
            msg.formula_f2 = q[2];
            msg.formula_f3 = q[3];
        }
        FormulaValue::EntityRef(id) => msg.formula_entity_ref = id,
        FormulaValue::ComponentRef(id) => msg.formula_component_ref = id,
    }
}

fn encode_formula_value_last_applied(
    val: alchemy_shared_sim::FormulaValue,
    msg: &mut alchemy_protocol::DualAstNodeState,
) {
    use alchemy_shared_sim::FormulaValue;
    msg.last_applied_formula_value_type = val.value_type() as u32;
    match val {
        FormulaValue::Bool(b) => msg.last_applied_formula_bool = b,
        FormulaValue::I32(i) => msg.last_applied_formula_i32 = i,
        FormulaValue::F32(f) => msg.last_applied_formula_f0 = f,
        FormulaValue::Vec3(a) => {
            msg.last_applied_formula_f0 = a[0];
            msg.last_applied_formula_f1 = a[1];
            msg.last_applied_formula_f2 = a[2];
        }
        FormulaValue::Quat(q) => {
            msg.last_applied_formula_f0 = q[0];
            msg.last_applied_formula_f1 = q[1];
            msg.last_applied_formula_f2 = q[2];
            msg.last_applied_formula_f3 = q[3];
        }
        FormulaValue::EntityRef(id) => msg.last_applied_formula_entity_ref = id,
        FormulaValue::ComponentRef(id) => msg.last_applied_formula_component_ref = id,
    }
}

struct RawWireFormulaValue {
    value_type: u32,
    b: bool,
    i: i32,
    f: [f32; 4],
    entity_ref: u32,
    component_ref: u64,
}

fn decode_formula_value(raw: RawWireFormulaValue) -> Option<alchemy_shared_sim::FormulaValue> {
    use alchemy_shared_sim::{FormulaValue, FormulaValueType};
    match FormulaValueType::from_u32(raw.value_type)? {
        FormulaValueType::Bool => Some(FormulaValue::Bool(raw.b)),
        FormulaValueType::I32 => Some(FormulaValue::I32(raw.i)),
        FormulaValueType::F32 => Some(FormulaValue::F32(raw.f[0])),
        FormulaValueType::Vec3 => Some(FormulaValue::Vec3([raw.f[0], raw.f[1], raw.f[2]])),
        FormulaValueType::Quat => Some(FormulaValue::Quat(raw.f)),
        FormulaValueType::EntityRef => Some(FormulaValue::EntityRef(raw.entity_ref)),
        FormulaValueType::ComponentRef => Some(FormulaValue::ComponentRef(raw.component_ref)),
    }
}

/// Decode wire `DualAstNodeState` entries into [`alchemy_shared_sim::DualAstRuntimeState`] (S24 / s-910).
pub fn dual_ast_state_from_proto(
    nodes: &[alchemy_protocol::DualAstNodeState],
) -> alchemy_shared_sim::DualAstRuntimeState {
    let mut states = std::collections::BTreeMap::new();
    let mut formula_states = std::collections::BTreeMap::new();
    for n in nodes {
        if n.is_formula_node {
            let value = if n.has_formula_value {
                decode_formula_value(RawWireFormulaValue {
                    value_type: n.formula_value_type,
                    b: n.formula_bool,
                    i: n.formula_i32,
                    f: [n.formula_f0, n.formula_f1, n.formula_f2, n.formula_f3],
                    entity_ref: n.formula_entity_ref,
                    component_ref: n.formula_component_ref,
                })
            } else {
                None
            };
            let last_applied_value = if n.has_last_applied_formula_value {
                decode_formula_value(RawWireFormulaValue {
                    value_type: n.last_applied_formula_value_type,
                    b: n.last_applied_formula_bool,
                    i: n.last_applied_formula_i32,
                    f: [
                        n.last_applied_formula_f0,
                        n.last_applied_formula_f1,
                        n.last_applied_formula_f2,
                        n.last_applied_formula_f3,
                    ],
                    entity_ref: n.last_applied_formula_entity_ref,
                    component_ref: n.last_applied_formula_component_ref,
                })
            } else {
                None
            };
            let mut pending_delays = [0.0f32; alchemy_shared_sim::MAX_PENDING_DELAYS_PER_NODE];
            let pending_delay_len =
                if n.pending_delay_sec.len() > alchemy_shared_sim::MAX_PENDING_DELAYS_PER_NODE {
                    // Preserve an out-of-bounds marker so quarantine rejects it fail-closed.
                    u8::MAX
                } else {
                    for (dst, &src) in pending_delays.iter_mut().zip(n.pending_delay_sec.iter()) {
                        *dst = src;
                    }
                    n.pending_delay_sec.len() as u8
                };
            formula_states.insert(
                n.component_id,
                alchemy_shared_sim::FormulaNodeRuntimeState {
                    value,
                    prev_pulse: n.prev_pulse,
                    prev_button_pulse: n.has_prev_button_pulse.then_some(n.prev_button_pulse),
                    prev_grabbed: n.prev_grabbed,
                    prev_contact: n.prev_contact,
                    prev_gaze: n.prev_gaze,
                    timer_accum_sec: n.timer_accum_sec,
                    initialized: n.initialized,
                    last_applied_value,
                    pending_delays,
                    pending_delay_len,
                },
            );
        } else {
            states.insert(
                n.component_id,
                alchemy_shared_sim::NodeRuntimeState {
                    output: n.output,
                    prev_pulse: n.prev_pulse,
                    prev_button_pulse: n.has_prev_button_pulse.then_some(n.prev_button_pulse),
                    timer_accum_sec: n.timer_accum_sec,
                    initialized: n.initialized,
                    last_applied_output: n.has_last_applied_output.then_some(n.last_applied_output),
                },
            );
        }
    }
    alchemy_shared_sim::DualAstRuntimeState {
        states,
        formula_states,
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
    for (&cid, st) in &bundle.dual_ast_state.formula_states {
        let delay_len = usize::from(st.pending_delay_len);
        let delays_invalid = delay_len > alchemy_shared_sim::MAX_PENDING_DELAYS_PER_NODE
            || st.pending_delays[..delay_len].iter().any(|&d| {
                !d.is_finite() || d < 0.0 || d > alchemy_shared_sim::MAX_DELAY_DURATION_SEC
            });
        if st.value.is_some_and(|v| !v.is_finite())
            || !st.timer_accum_sec.is_finite()
            || st.timer_accum_sec < 0.0
            || st.last_applied_value.is_some_and(|v| !v.is_finite())
            || delays_invalid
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
