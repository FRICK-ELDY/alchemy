//! Local Shader DSL text buffer, remote-change protection, built-in template expansion,
//! and two-phase Apply state machine (s-1051).
//!
//! Guarantees:
//! - Single SSoT for buffer text, caret, selection, Undo/Redo, syntax highlight cache, and
//!   structured diagnostics via [`crate::code_editor::CodeEditorState`] (`CodeLanguage::Shader`).
//! - Never overwrites dirty local buffer bytes when another user updates the same `ShaderRoot`.
//! - Rejects edits, template expansion, and Apply fail-closed when `read_only` is true or
//!   `EDIT_SCENE` capability is absent.
//! - Emits zero Ops on syntax/type/budget error or batch-limit overflow, storing structured
//!   1-based `(line, col)` diagnostics for clickable jump and UI rendering.
//! - Resolves Phase B ops from Phase A `EditCommit` `entity_remap` / `component_remap`,
//!   aborting without changes on Phase A reject and surfacing recovery diagnostics on Phase B reject.
//!
//! Non-guarantees:
//! - Transport signing or Zenoh publishing (handled by `inspector_edit`).

#![forbid(unsafe_code)]

use alchemy_protocol::{edit_reject, EditCommit};
use alchemy_shared_sim::{
    builtin_liltoon_dsl, builtin_pbs_dsl, format_shader_root_dsl, plan_shader_text_diff,
    ComponentKind, SceneStore, ShaderDiffError, ShaderDiffPlan, MAX_SHADER_DSL_BYTES,
};

use super::commit::{
    extract_spawn_remaps, reject_reason_label, ShaderApplyDispatch, ShaderApplyPhase,
};
#[cfg(test)]
use crate::code_editor::CodeDiagnostic;
use crate::code_editor::{CodeEditorKey, CodeEditorModifiers, CodeEditorState, CodeLanguage};

/// Presentation mode for the Shader code editor (s-1051).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShaderEditorDisplayMode {
    /// Embedded inside the Inspector right pane.
    #[default]
    Embedded,
    /// Side-by-side detached spatial panel next to the Inspector.
    Detached,
}

/// Per-panel local Shader DSL text surface state (s-1051).
#[derive(Clone, Debug)]
pub struct ShaderTextSurfaceState {
    /// Bound `ShaderRoot` entity ID (`None` when selected entity has no `ShaderRoot`).
    pub root_entity_id: Option<u32>,
    /// Last canonical DSL snapshot formatted from `SceneStore`.
    pub source_snapshot: String,
    /// Shared Pure-Rust code editor state (`CodeLanguage::Shader`).
    pub editor: CodeEditorState,
    /// Embedded inside Inspector vs side-by-side Detached panel.
    pub display_mode: ShaderEditorDisplayMode,
    /// True when local buffer differs from `source_snapshot`.
    pub dirty: bool,
    /// True when `SceneStore` changed while `dirty == true` (local buffer preserved safely).
    pub remote_changed_while_dirty: bool,
    /// Two-phase Apply RTT state machine.
    pub apply_phase: ShaderApplyPhase,
    /// `SceneStore::mutation_rev()` at last sync for zero-allocation steady frames.
    last_synced_mutation_rev: Option<u64>,
}

impl Default for ShaderTextSurfaceState {
    fn default() -> Self {
        Self {
            root_entity_id: None,
            source_snapshot: String::new(),
            editor: CodeEditorState::new(CodeLanguage::Shader),
            display_mode: ShaderEditorDisplayMode::Embedded,
            dirty: false,
            remote_changed_while_dirty: false,
            apply_phase: ShaderApplyPhase::Idle,
            last_synced_mutation_rev: None,
        }
    }
}

impl ShaderTextSurfaceState {
    /// Borrow the current local editable Shader DSL text.
    #[cfg(test)]
    #[inline]
    pub fn buffer(&self) -> &str {
        self.editor.text()
    }

    /// True when keyboard input is focused on the Shader code editor.
    #[inline]
    pub fn is_editing(&self) -> bool {
        self.editor.editing && self.root_entity_id.is_some()
    }

    /// Structured diagnostics currently attached to the editor.
    #[cfg(test)]
    #[inline]
    pub fn diagnostics(&self) -> &[CodeDiagnostic] {
        &self.editor.diagnostics
    }

    /// True when the side-by-side Detached Shader code editor panel should be rendered.
    #[inline]
    pub fn is_detached_visible(&self) -> bool {
        self.display_mode == ShaderEditorDisplayMode::Detached && self.root_entity_id.is_some()
    }

    /// Toggle between Inspector-embedded and side-by-side Detached panel modes.
    pub fn toggle_display_mode(&mut self) {
        self.display_mode = match self.display_mode {
            ShaderEditorDisplayMode::Embedded => ShaderEditorDisplayMode::Detached,
            ShaderEditorDisplayMode::Detached => ShaderEditorDisplayMode::Embedded,
        };
    }

    /// Clear all bound state (e.g. selection cleared or panel closed).
    pub fn clear(&mut self) {
        self.root_entity_id = None;
        self.source_snapshot.clear();
        self.editor.reset_from_snapshot("");
        self.editor.end_edit();
        self.editor.clear_diagnostics();
        self.dirty = false;
        self.remote_changed_while_dirty = false;
        self.last_synced_mutation_rev = None;
        self.apply_phase = ShaderApplyPhase::Idle;
    }

    /// True when an Apply RTT (Phase A or Phase B) is currently in flight.
    #[inline]
    pub fn is_applying(&self) -> bool {
        matches!(
            self.apply_phase,
            ShaderApplyPhase::AwaitingPhaseA { .. } | ShaderApplyPhase::AwaitingPhaseB { .. }
        )
    }

    /// Synchronize with the currently selected entity in `store`.
    ///
    /// - When a different `ShaderRoot` is selected, loads its canonical formatted DSL.
    /// - When the same `ShaderRoot` changes remotely:
    ///   - If `!self.dirty`, updates both `source_snapshot` and local buffer immediately.
    ///   - If `self.dirty`, updates `source_snapshot` and raises `remote_changed_while_dirty`
    ///     while preserving the user's unapplied local buffer intact.
    pub fn sync_from_scene(&mut self, store: &SceneStore, selected_entity_id: Option<u32>) {
        let valid_root = selected_entity_id.filter(|&eid| {
            store.is_live(eid)
                && store
                    .entity_components(eid)
                    .any(|c| c.attached && c.kind == ComponentKind::ShaderRoot)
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

        let Some(latest) = format_shader_root_dsl(store, root_eid) else {
            if self.root_entity_id.is_some() {
                self.clear();
            }
            return;
        };
        if self.root_entity_id != Some(root_eid) {
            self.root_entity_id = Some(root_eid);
            self.source_snapshot = latest.clone();
            self.editor.reset_from_snapshot(&latest);
            self.editor.end_edit();
            self.editor.clear_diagnostics();
            self.dirty = false;
            self.remote_changed_while_dirty = false;
            self.apply_phase = ShaderApplyPhase::Idle;
            return;
        }

        if latest != self.source_snapshot {
            self.source_snapshot = latest;
            if self.dirty {
                self.remote_changed_while_dirty = true;
            } else {
                self.editor.reset_from_snapshot(&self.source_snapshot);
                self.remote_changed_while_dirty = false;
            }
        }
    }

    /// Focus keyboard editing on the Shader code editor (fail-closed when `read_only`).
    pub fn begin_edit(&mut self, read_only: bool) {
        if read_only || self.root_entity_id.is_none() {
            self.editor.end_edit();
            return;
        }
        self.editor.begin_edit(false);
    }

    /// Click inside the code editor box at canvas UV `(px, py)` to place caret and focus editing.
    pub fn click_editor_at_uv(&mut self, uv_px: [f32; 2], read_only: bool) {
        if read_only || self.root_entity_id.is_none() {
            self.editor.end_edit();
            return;
        }
        self.editor.click_at_uv(uv_px, false);
    }

    /// Release keyboard focus from the Shader code editor (keeps unapplied buffer intact).
    #[inline]
    pub fn end_edit(&mut self) {
        self.editor.end_edit();
    }

    /// Replace the entire local buffer (fail-closed on `read_only`, control chars, or byte cap).
    pub fn set_buffer(&mut self, text: &str, read_only: bool) -> bool {
        if read_only || self.root_entity_id.is_none() || text.len() > MAX_SHADER_DSL_BYTES {
            return false;
        }
        if !self.editor.set_text(text) {
            return false;
        }
        self.after_buffer_mutated();
        true
    }

    /// Expand the built-in standard lilToon Shader DSL template into the local buffer (s-1051).
    pub fn expand_liltoon_template(&mut self, read_only: bool) -> bool {
        self.set_buffer(builtin_liltoon_dsl(), read_only)
    }

    /// Expand the built-in standard PBS Shader DSL template into the local buffer (s-1051).
    pub fn expand_pbs_template(&mut self, read_only: bool) -> bool {
        self.set_buffer(builtin_pbs_dsl(), read_only)
    }

    /// Append/insert typed UTF-8 characters at the caret (fail-closed when `read_only`).
    pub fn on_text_input(&mut self, text: &str, read_only: bool) {
        if read_only || self.root_entity_id.is_none() {
            return;
        }
        if self.editor.on_text_input(text, false) {
            self.after_buffer_mutated();
        }
    }

    /// Paste UTF-8 text from clipboard at the caret (fail-closed when `read_only` or byte cap exceeded).
    pub fn on_paste(&mut self, text: &str, read_only: bool) -> bool {
        !read_only && self.mutate_buffer(|ed| ed.on_paste(text, false))
    }

    /// Route a navigation, selection, Undo/Redo, or editing key into the code editor.
    pub fn on_key(
        &mut self,
        key: CodeEditorKey,
        mods: CodeEditorModifiers,
        read_only: bool,
    ) -> bool {
        self.mutate_buffer(|ed| ed.on_key(key, mods, read_only))
    }

    /// Delete selection or one character before the caret.
    pub fn on_backspace(&mut self, read_only: bool) {
        let _ = self.on_key(
            CodeEditorKey::Backspace,
            CodeEditorModifiers::default(),
            read_only,
        );
    }

    /// Scroll the code editor viewport vertically and/or horizontally.
    pub fn on_scroll(&mut self, delta_lines: isize, delta_cols: isize) {
        if self.root_entity_id.is_some() {
            self.editor.on_scroll(delta_lines, delta_cols);
        }
    }

    /// Click a structured diagnostic row to jump caret and scroll to its `(line, column)`.
    pub fn jump_to_diagnostic(&mut self, index: usize, read_only: bool) -> bool {
        self.root_entity_id.is_some() && self.editor.jump_to_diagnostic(index, read_only)
    }

    /// Open or refresh the inline `NodeCatalog` Shader completion popup at the caret (s-1063).
    pub fn trigger_completion(&mut self, read_only: bool) -> bool {
        self.root_entity_id.is_some() && self.editor.trigger_completion(read_only)
    }

    /// Confirm the `index`-th Shader completion candidate via mouse/XR click (s-1063).
    pub fn confirm_completion_at(&mut self, index: usize, read_only: bool) -> bool {
        !read_only && self.mutate_buffer(|ed| ed.confirm_completion_at(Some(index), false))
    }

    /// Insert the `index`-th Shader starter template from the `NodeCatalog` toolbar (s-1063).
    pub fn insert_template_by_index(&mut self, index: usize, read_only: bool) -> bool {
        !read_only && self.mutate_buffer(|ed| ed.insert_template_by_index(index, false))
    }

    fn mutate_buffer(&mut self, f: impl FnOnce(&mut CodeEditorState) -> bool) -> bool {
        if self.root_entity_id.is_none() {
            return false;
        }
        let changed = f(&mut self.editor);
        if changed {
            self.after_buffer_mutated();
        }
        changed
    }

    /// Revert local buffer to the latest canonical `source_snapshot` from `SceneStore`.
    pub fn revert(&mut self) {
        self.editor.reset_from_snapshot(&self.source_snapshot);
        self.dirty = false;
        self.remote_changed_while_dirty = false;
        self.editor.clear_diagnostics();
        if !self.is_applying() {
            self.apply_phase = ShaderApplyPhase::Idle;
        }
    }

    /// Validate, parse, diff-plan, and return the next wire dispatch payload for Apply (s-1051).
    ///
    /// Fail-closed: returns `None` (zero Ops emitted) on `read_only`, missing `EDIT_SCENE`,
    /// missing `ShaderRoot`, syntax/type/budget error, or `MAX_EDIT_BATCH_OPS` overflow.
    pub fn prepare_apply(
        &mut self,
        store: &SceneStore,
        read_only: bool,
        can_edit_scene: bool,
    ) -> Option<ShaderApplyDispatch> {
        self.editor.clear_diagnostics();
        if read_only {
            self.editor
                .push_diagnostic(0, 0, "Panel is read-only (view-only mode)");
            return None;
        }
        if !can_edit_scene {
            self.editor
                .push_diagnostic(0, 0, "EDIT_SCENE capability required to apply Shader");
            return None;
        }
        if self.is_applying() {
            return None;
        }
        let Some(root_eid) = self.root_entity_id else {
            self.editor.push_diagnostic(0, 0, "No ShaderRoot selected");
            return None;
        };

        let plan = match plan_shader_text_diff(store, root_eid, self.editor.text()) {
            Ok(p) => p,
            Err(ShaderDiffError::Parse(err)) => {
                self.editor
                    .push_diagnostic(err.span.line, err.span.col, err.to_string());
                return None;
            }
            Err(err) => {
                self.editor.push_diagnostic(0, 0, err.to_string());
                return None;
            }
        };

        if plan.is_noop() {
            self.dirty = false;
            self.remote_changed_while_dirty = false;
            self.apply_phase = ShaderApplyPhase::Idle;
            return None;
        }

        if let Some(spawn_prefab) = plan.phase_a_spawn.clone() {
            return Some(ShaderApplyDispatch::PhaseASpawnPrefab {
                spawn_prefab,
                plan: Box::new(plan),
            });
        }

        match plan.resolve_phase_b_ops(&[], &[]) {
            Ok(ops) => Some(ShaderApplyDispatch::PhaseBBatch { ops }),
            Err(err) => {
                self.editor.push_diagnostic(0, 0, err.to_string());
                None
            }
        }
    }

    /// Record Phase A (`EditSpawnPrefab`) as in flight after transport publish succeeded.
    pub fn mark_phase_a_in_flight(&mut self, op_id: u64, plan: Box<ShaderDiffPlan>) {
        self.apply_phase = ShaderApplyPhase::AwaitingPhaseA { op_id, plan };
    }

    /// Record Phase B (`apply_batch`) as in flight after transport publish succeeded.
    pub fn mark_phase_b_in_flight(&mut self, op_id: u64) {
        self.apply_phase = ShaderApplyPhase::AwaitingPhaseB { op_id };
    }

    /// Record a local transport publish failure before an `EditCommit` arrives.
    pub fn mark_publish_failed(&mut self, detail: impl Into<String>, phase_b_partial: bool) {
        let msg = detail.into();
        self.editor.clear_diagnostics();
        self.editor.push_diagnostic(0, 0, msg.clone());
        self.apply_phase = ShaderApplyPhase::Failed {
            message: msg,
            phase_b_partial,
        };
    }

    /// Advance the two-phase Apply state machine upon receiving a host `EditCommit` (s-1051).
    pub fn on_edit_commit(&mut self, commit: &EditCommit) -> Option<ShaderApplyDispatch> {
        let cur = std::mem::take(&mut self.apply_phase);
        match cur {
            ShaderApplyPhase::AwaitingPhaseA { op_id, plan } if commit.op_id == op_id => {
                if commit.reject_reason != edit_reject::NONE {
                    let msg = format!(
                        "Phase A rejected ({}) — no scene changes applied",
                        reject_reason_label(commit.reject_reason)
                    );
                    self.editor.clear_diagnostics();
                    self.editor.push_diagnostic(0, 0, msg.clone());
                    self.apply_phase = ShaderApplyPhase::Failed {
                        message: msg,
                        phase_b_partial: false,
                    };
                    return None;
                }
                if plan.phase_b_op_count() == 0 {
                    self.dirty = false;
                    self.remote_changed_while_dirty = false;
                    self.editor.clear_diagnostics();
                    self.apply_phase = ShaderApplyPhase::Idle;
                    return None;
                }
                let Some((entity_remap, component_remap)) = extract_spawn_remaps(commit) else {
                    let msg = "Phase A commit missing remap tables".to_owned();
                    self.editor.clear_diagnostics();
                    self.editor.push_diagnostic(0, 0, msg.clone());
                    self.apply_phase = ShaderApplyPhase::Failed {
                        message: msg,
                        phase_b_partial: true,
                    };
                    return None;
                };
                match plan.resolve_phase_b_ops(&entity_remap, &component_remap) {
                    Ok(ops) => {
                        self.apply_phase = ShaderApplyPhase::Idle;
                        Some(ShaderApplyDispatch::PhaseBBatch { ops })
                    }
                    Err(err) => {
                        let msg = format!("Phase B resolve failed: {err} (use Undo or re-Apply)");
                        self.editor.clear_diagnostics();
                        self.editor.push_diagnostic(0, 0, msg.clone());
                        self.apply_phase = ShaderApplyPhase::Failed {
                            message: msg,
                            phase_b_partial: true,
                        };
                        None
                    }
                }
            }
            ShaderApplyPhase::AwaitingPhaseB { op_id } if commit.op_id == op_id => {
                if commit.reject_reason != edit_reject::NONE {
                    let msg = format!(
                        "Phase B rejected ({}) — use Undo or re-Apply to recover",
                        reject_reason_label(commit.reject_reason)
                    );
                    self.editor.clear_diagnostics();
                    self.editor.push_diagnostic(0, 0, msg.clone());
                    self.apply_phase = ShaderApplyPhase::Failed {
                        message: msg,
                        phase_b_partial: true,
                    };
                    return None;
                }
                self.dirty = false;
                self.remote_changed_while_dirty = false;
                self.editor.clear_diagnostics();
                self.apply_phase = ShaderApplyPhase::Idle;
                None
            }
            other => {
                self.apply_phase = other;
                None
            }
        }
    }

    fn after_buffer_mutated(&mut self) {
        self.dirty = self.editor.text() != self.source_snapshot;
        if !self.dirty {
            self.remote_changed_while_dirty = false;
        }
        self.editor.clear_diagnostics();
        if matches!(self.apply_phase, ShaderApplyPhase::Failed { .. }) {
            self.apply_phase = ShaderApplyPhase::Idle;
        }
    }
}
