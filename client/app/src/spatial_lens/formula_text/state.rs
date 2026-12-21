//! Local Formula DSL text buffer, remote-change protection, and two-phase Apply state machine (s-912).
//!
//! Guarantees:
//! - Never overwrites dirty local buffer bytes when another user updates the same `FormulaRoot`.
//! - Rejects edits and Apply fail-closed when `read_only` is true or `EDIT_SCENE` is absent.
//! - Emits zero Ops on syntax/type error or batch-limit overflow, storing structured line/column
//!   diagnostics for UI rendering.
//! - Resolves Phase B ops from Phase A `EditCommit` `entity_remap` / `component_remap`, aborting
//!   without changes on Phase A reject and surfacing a diagnostic on Phase B reject.
//!
//! Non-guarantees:
//! - Transport signing or Zenoh publishing (handled by `inspector_edit`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_protocol::{edit_reject, EditCommit};
use alchemy_shared_sim::{
    format_formula_root_dsl, plan_formula_text_diff, ComponentKind, FormulaDiffError,
    FormulaDiffPlan, SceneStore, MAX_DSL_TEXT_BYTES,
};

use super::commit::{
    extract_spawn_remaps, reject_reason_label, FormulaApplyDispatch, FormulaApplyPhase,
};

/// Maximum formatted code / diagnostic lines cached for zero-allocation UI rendering.
const MAX_VISIBLE_CODE_LINES: usize = 8;
const MAX_VISIBLE_DIAG_LINES: usize = 3;

/// One structured diagnostic line shown in the Formula text surface (s-912).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormulaTextDiagnostic {
    /// 1-based line number (`0` when not bound to a specific source line).
    pub line: usize,
    /// 1-based column number (`0` when not bound to a specific source column).
    pub column: usize,
    /// Concise human-readable error message.
    pub message: String,
}

impl FormulaTextDiagnostic {
    pub fn format_display(&self) -> String {
        if self.line > 0 {
            format!("L{}:C{} {}", self.line, self.column, self.message)
        } else {
            self.message.clone()
        }
    }
}

/// Per-panel local Formula DSL text surface state (s-912).
#[derive(Clone, Debug, Default)]
pub struct FormulaTextSurfaceState {
    /// Bound `FormulaRoot` entity ID (`None` when selected entity has no `FormulaRoot`).
    pub root_entity_id: Option<u32>,
    /// Last canonical DSL snapshot formatted from `SceneStore`.
    pub source_snapshot: String,
    /// Local editable text buffer (never directly mutates published `SceneStore`).
    pub buffer: String,
    /// True when `buffer` differs from `source_snapshot`.
    pub dirty: bool,
    /// True when `SceneStore` changed while `dirty == true` (local buffer preserved safely).
    pub remote_changed_while_dirty: bool,
    /// True when keyboard input is focused on the Formula text buffer.
    pub editing: bool,
    /// Structured parse / type / apply diagnostics.
    pub diagnostics: Vec<FormulaTextDiagnostic>,
    /// Two-phase Apply RTT state machine.
    pub apply_phase: FormulaApplyPhase,
    /// `SceneStore::mutation_rev()` at last sync for zero-allocation steady frames.
    last_synced_mutation_rev: Option<u64>,
    /// Pre-formatted visible code lines (`Arc<str>`) updated only on buffer mutations.
    cached_code_lines: Vec<Arc<str>>,
    /// Pre-formatted diagnostic lines (`Arc<str>`) updated only on diagnostic mutations.
    cached_diag_lines: Vec<Arc<str>>,
}

impl FormulaTextSurfaceState {
    /// Pre-formatted visible code lines for zero-allocation per-frame UI emission.
    #[inline]
    pub(super) fn visible_code_lines(&self) -> &[Arc<str>] {
        &self.cached_code_lines
    }

    /// Pre-formatted diagnostic lines for zero-allocation per-frame UI emission.
    #[inline]
    pub(super) fn visible_diag_lines(&self) -> &[Arc<str>] {
        &self.cached_diag_lines
    }

    fn refresh_code_cache(&mut self) {
        self.cached_code_lines.clear();
        if self.buffer.is_empty() {
            return;
        }
        for (idx, line) in self.buffer.lines().take(MAX_VISIBLE_CODE_LINES).enumerate() {
            self.cached_code_lines
                .push(Arc::<str>::from(format!("{:>2} | {line}", idx + 1)));
        }
    }

    fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
        self.cached_diag_lines.clear();
    }

    /// Clear all bound state (e.g. selection cleared or panel closed).
    pub fn clear(&mut self) {
        self.root_entity_id = None;
        self.source_snapshot.clear();
        self.buffer.clear();
        self.dirty = false;
        self.remote_changed_while_dirty = false;
        self.editing = false;
        self.clear_diagnostics();
        self.cached_code_lines.clear();
        self.last_synced_mutation_rev = None;
        self.apply_phase = FormulaApplyPhase::Idle;
    }

    /// True when an Apply RTT (Phase A or Phase B) is currently in flight.
    #[inline]
    pub fn is_applying(&self) -> bool {
        matches!(
            self.apply_phase,
            FormulaApplyPhase::AwaitingPhaseA { .. } | FormulaApplyPhase::AwaitingPhaseB { .. }
        )
    }

    /// Synchronize with the currently selected entity in `store`.
    ///
    /// - When a different `FormulaRoot` is selected, loads its canonical formatted DSL.
    /// - When the same `FormulaRoot` changes remotely:
    ///   - If `!self.dirty`, updates both `source_snapshot` and `buffer` immediately.
    ///   - If `self.dirty`, updates `source_snapshot` and raises `remote_changed_while_dirty`
    ///     while preserving the user's unapplied local `buffer` intact.
    pub fn sync_from_scene(&mut self, store: &SceneStore, selected_entity_id: Option<u32>) {
        let valid_root = selected_entity_id.filter(|&eid| {
            store.is_live(eid)
                && store
                    .entity_components(eid)
                    .any(|c| c.kind == ComponentKind::FormulaRoot)
        });
        let Some(root_eid) = valid_root else {
            if self.root_entity_id.is_some() {
                self.clear();
            }
            return;
        };

        let cur_rev = store.mutation_rev();
        if self.root_entity_id == Some(root_eid) && self.last_synced_mutation_rev == Some(cur_rev) {
            return;
        }
        self.last_synced_mutation_rev = Some(cur_rev);

        let latest = format_formula_root_dsl(store, root_eid).unwrap_or_default();
        if self.root_entity_id != Some(root_eid) {
            self.root_entity_id = Some(root_eid);
            self.source_snapshot = latest.clone();
            self.buffer = latest;
            self.dirty = false;
            self.remote_changed_while_dirty = false;
            self.editing = false;
            self.clear_diagnostics();
            self.refresh_code_cache();
            self.apply_phase = FormulaApplyPhase::Idle;
            return;
        }

        if latest != self.source_snapshot {
            self.source_snapshot = latest;
            if self.dirty {
                self.remote_changed_while_dirty = true;
            } else {
                self.buffer = self.source_snapshot.clone();
                self.remote_changed_while_dirty = false;
                self.refresh_code_cache();
            }
        }
    }

    /// Focus keyboard editing on the Formula text buffer (fail-closed when `read_only`).
    pub fn begin_edit(&mut self, read_only: bool) {
        if read_only || self.root_entity_id.is_none() {
            self.editing = false;
            return;
        }
        self.editing = true;
    }

    /// Release keyboard focus from the Formula text buffer (keeps unapplied buffer intact).
    #[inline]
    pub fn end_edit(&mut self) {
        self.editing = false;
    }

    /// Replace the entire local buffer (e.g. programmatic edit or paste; fail-closed on `read_only`).
    #[cfg(test)]
    pub fn set_buffer(&mut self, text: &str, read_only: bool) -> bool {
        if read_only || self.root_entity_id.is_none() || text.len() > MAX_DSL_TEXT_BYTES {
            return false;
        }
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return false;
        }
        self.buffer = text.replace("\r\n", "\n").replace('\r', "\n");
        self.dirty = self.buffer != self.source_snapshot;
        if !self.dirty {
            self.remote_changed_while_dirty = false;
        }
        self.clear_diagnostics();
        self.refresh_code_cache();
        if matches!(self.apply_phase, FormulaApplyPhase::Failed { .. }) {
            self.apply_phase = FormulaApplyPhase::Idle;
        }
        true
    }

    /// Append typed UTF-8 characters (allowing `\n` / `\t`, rejecting other control chars).
    pub fn on_text_input(&mut self, text: &str, read_only: bool) {
        if read_only || !self.editing || self.root_entity_id.is_none() {
            return;
        }
        let mut changed = false;
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            let norm = if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                '\n'
            } else {
                ch
            };
            if norm.is_control() && !matches!(norm, '\n' | '\t') {
                continue;
            }
            if self.buffer.len() + norm.len_utf8() > MAX_DSL_TEXT_BYTES {
                break;
            }
            self.buffer.push(norm);
            changed = true;
        }
        if changed {
            self.dirty = self.buffer != self.source_snapshot;
            if !self.dirty {
                self.remote_changed_while_dirty = false;
            }
            self.clear_diagnostics();
            self.refresh_code_cache();
            if matches!(self.apply_phase, FormulaApplyPhase::Failed { .. }) {
                self.apply_phase = FormulaApplyPhase::Idle;
            }
        }
    }

    /// Delete one character from the end of the focused Formula text buffer.
    pub fn on_backspace(&mut self, read_only: bool) {
        if read_only || !self.editing || self.root_entity_id.is_none() {
            return;
        }
        if self.buffer.pop().is_some() {
            self.dirty = self.buffer != self.source_snapshot;
            if !self.dirty {
                self.remote_changed_while_dirty = false;
            }
            self.clear_diagnostics();
            self.refresh_code_cache();
            if matches!(self.apply_phase, FormulaApplyPhase::Failed { .. }) {
                self.apply_phase = FormulaApplyPhase::Idle;
            }
        }
    }

    /// Revert local buffer to the latest canonical `source_snapshot` from `SceneStore`.
    pub fn revert(&mut self) {
        self.buffer = self.source_snapshot.clone();
        self.dirty = false;
        self.remote_changed_while_dirty = false;
        self.clear_diagnostics();
        self.refresh_code_cache();
        if !self.is_applying() {
            self.apply_phase = FormulaApplyPhase::Idle;
        }
    }

    /// Validate, parse, diff-plan, and return the next wire dispatch payload for Apply (s-912).
    ///
    /// Fail-closed: returns `None` (zero Ops emitted) on `read_only`, missing `EDIT_SCENE`,
    /// missing `FormulaRoot`, syntax/type error, or `MAX_EDIT_BATCH_OPS` overflow.
    pub fn prepare_apply(
        &mut self,
        store: &SceneStore,
        read_only: bool,
        can_edit_scene: bool,
    ) -> Option<FormulaApplyDispatch> {
        self.clear_diagnostics();
        if read_only {
            self.push_diagnostic(0, 0, "Panel is read-only (view-only mode)");
            return None;
        }
        if !can_edit_scene {
            self.push_diagnostic(0, 0, "EDIT_SCENE capability required to apply Formula");
            return None;
        }
        if self.is_applying() {
            return None;
        }
        let Some(root_eid) = self.root_entity_id else {
            self.push_diagnostic(0, 0, "No FormulaRoot selected");
            return None;
        };

        let plan = match plan_formula_text_diff(store, root_eid, &self.buffer) {
            Ok(p) => p,
            Err(FormulaDiffError::Parse(err)) => {
                self.push_diagnostic(err.span.line, err.span.col, err.to_string());
                return None;
            }
            Err(err) => {
                self.push_diagnostic(0, 0, err.to_string());
                return None;
            }
        };

        if plan.is_noop() {
            self.dirty = false;
            self.remote_changed_while_dirty = false;
            self.apply_phase = FormulaApplyPhase::Idle;
            return None;
        }

        if let Some(spawn_prefab) = plan.phase_a_spawn.clone() {
            return Some(FormulaApplyDispatch::PhaseASpawnPrefab {
                spawn_prefab,
                plan: Box::new(plan),
            });
        }

        match plan.resolve_phase_b_ops(&[], &[]) {
            Ok(ops) => Some(FormulaApplyDispatch::PhaseBBatch { ops }),
            Err(err) => {
                self.push_diagnostic(0, 0, err.to_string());
                None
            }
        }
    }

    /// Record Phase A (`EditSpawnPrefab`) as in flight after transport publish succeeded.
    pub fn mark_phase_a_in_flight(&mut self, op_id: u64, plan: Box<FormulaDiffPlan>) {
        self.apply_phase = FormulaApplyPhase::AwaitingPhaseA { op_id, plan };
    }

    /// Record Phase B (`apply_batch`) as in flight after transport publish succeeded.
    pub fn mark_phase_b_in_flight(&mut self, op_id: u64) {
        self.apply_phase = FormulaApplyPhase::AwaitingPhaseB { op_id };
    }

    /// Record a local transport publish failure before an `EditCommit` arrives.
    pub fn mark_publish_failed(&mut self, detail: impl Into<String>, phase_b_partial: bool) {
        let msg = detail.into();
        self.clear_diagnostics();
        self.push_diagnostic(0, 0, msg.clone());
        self.apply_phase = FormulaApplyPhase::Failed {
            message: msg,
            phase_b_partial,
        };
    }

    /// Advance the two-phase Apply state machine upon receiving a host `EditCommit` (s-912).
    ///
    /// - If Phase A is rejected -> aborts cleanly (`phase_b_partial = false`), returns `None`.
    /// - If Phase A succeeds -> extracts `entity_remap` / `component_remap` and returns
    ///   `Some(FormulaApplyDispatch::PhaseBBatch { ops })` when Phase B is needed, or finishes.
    /// - If Phase B is rejected -> records `Failed { phase_b_partial: true }` diagnostic for
    ///   Undo / re-Apply recovery, returns `None`.
    pub fn on_edit_commit(&mut self, commit: &EditCommit) -> Option<FormulaApplyDispatch> {
        let cur = std::mem::take(&mut self.apply_phase);
        match cur {
            FormulaApplyPhase::AwaitingPhaseA { op_id, plan } if commit.op_id == op_id => {
                if commit.reject_reason != edit_reject::NONE {
                    let msg = format!(
                        "Phase A rejected ({}) — no scene changes applied",
                        reject_reason_label(commit.reject_reason)
                    );
                    self.clear_diagnostics();
                    self.push_diagnostic(0, 0, msg.clone());
                    self.apply_phase = FormulaApplyPhase::Failed {
                        message: msg,
                        phase_b_partial: false,
                    };
                    return None;
                }
                if plan.phase_b_op_count() == 0 {
                    self.dirty = false;
                    self.remote_changed_while_dirty = false;
                    self.clear_diagnostics();
                    self.apply_phase = FormulaApplyPhase::Idle;
                    return None;
                }
                let Some((entity_remap, component_remap)) = extract_spawn_remaps(commit) else {
                    let msg = "Phase A commit missing remap tables".to_owned();
                    self.clear_diagnostics();
                    self.push_diagnostic(0, 0, msg.clone());
                    self.apply_phase = FormulaApplyPhase::Failed {
                        message: msg,
                        phase_b_partial: true,
                    };
                    return None;
                };
                match plan.resolve_phase_b_ops(&entity_remap, &component_remap) {
                    Ok(ops) => {
                        self.apply_phase = FormulaApplyPhase::Idle;
                        Some(FormulaApplyDispatch::PhaseBBatch { ops })
                    }
                    Err(err) => {
                        let msg = format!("Phase B resolve failed: {err} (use Undo or re-Apply)");
                        self.clear_diagnostics();
                        self.push_diagnostic(0, 0, msg.clone());
                        self.apply_phase = FormulaApplyPhase::Failed {
                            message: msg,
                            phase_b_partial: true,
                        };
                        None
                    }
                }
            }
            FormulaApplyPhase::AwaitingPhaseB { op_id } if commit.op_id == op_id => {
                if commit.reject_reason != edit_reject::NONE {
                    let msg = format!(
                        "Phase B rejected ({}) — use Undo or re-Apply to recover",
                        reject_reason_label(commit.reject_reason)
                    );
                    self.clear_diagnostics();
                    self.push_diagnostic(0, 0, msg.clone());
                    self.apply_phase = FormulaApplyPhase::Failed {
                        message: msg,
                        phase_b_partial: true,
                    };
                    return None;
                }
                self.dirty = false;
                self.remote_changed_while_dirty = false;
                self.clear_diagnostics();
                self.apply_phase = FormulaApplyPhase::Idle;
                None
            }
            other => {
                self.apply_phase = other;
                None
            }
        }
    }

    fn push_diagnostic(&mut self, line: usize, column: usize, message: impl Into<String>) {
        let diag = FormulaTextDiagnostic {
            line,
            column,
            message: message.into(),
        };
        if self.cached_diag_lines.len() < MAX_VISIBLE_DIAG_LINES {
            self.cached_diag_lines
                .push(Arc::<str>::from(diag.format_display()));
        }
        self.diagnostics.push(diag);
    }
}
