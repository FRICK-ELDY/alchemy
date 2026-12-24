//! Multi-Slot panel packing and stack-allocated Slot queries on [`SpatialLensController`] (s-887).
//!
//! Guarantees:
//! - [`SpatialLensController::shared_slot_entity_ids`] returns a fixed-size stack array capped at
//!   [`MAX_SHARED_INSPECTOR_SLOTS`] with zero heap allocation on XR / Desktop hot paths.
//! - [`SpatialLensController::pack_all_panels`] packs active and extra visible `SceneInspector`
//!   panels into a single rebased `headers`/`prims` batch using reusable scratch buffers.
//!
//! Non-guarantees: room Slot discovery or permission checks (see `shared_slot`).

use crate::scene::SharedState;
#[cfg(test)]
use crate::spatial_lens::extract::SpatialLensState;
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::shared_slot::MAX_SHARED_INSPECTOR_SLOTS;

use super::rebase::append_rebased_panels;
use super::session::SpatialLensController;

impl SpatialLensController {
    /// All currently bound live shared `SceneInspector` Slot entity IDs (active + extra · s-887),
    /// returned as `(ids, len)` on the stack with zero heap allocation.
    pub fn shared_slot_entity_ids(&self) -> ([u32; MAX_SHARED_INSPECTOR_SLOTS], usize) {
        let mut out = [0u32; MAX_SHARED_INSPECTOR_SLOTS];
        let mut len = 0usize;
        if let Some(eid) = self.state.shared_slot_entity_id {
            out[0] = eid;
            len = 1;
        }
        for slot in &self.extra_slots {
            if len >= MAX_SHARED_INSPECTOR_SLOTS {
                break;
            }
            if let Some(eid) = slot.shared_slot_entity_id {
                if !out[..len].contains(&eid) {
                    out[len] = eid;
                    len += 1;
                }
            }
        }
        (out, len)
    }

    /// True when `entity_id` is any currently bound live shared `SceneInspector` Slot (s-887).
    #[cfg(test)]
    #[inline]
    pub fn is_shared_slot_entity(&self, entity_id: u32) -> bool {
        self.state.shared_slot_entity_id == Some(entity_id)
            || self
                .extra_slots
                .iter()
                .any(|s| s.shared_slot_entity_id == Some(entity_id))
    }

    /// Total number of visible inspector panels managed by this controller (s-887).
    #[cfg(test)]
    #[inline]
    pub fn visible_panel_count(&self) -> usize {
        if !self.state.visible {
            return 0;
        }
        1 + self.extra_slots.iter().filter(|s| s.visible).count()
    }

    /// Look up the per-Slot [`SpatialLensState`] for `entity_id` (active or extra · s-887).
    #[cfg(test)]
    pub fn slot_state(&self, entity_id: u32) -> Option<&SpatialLensState> {
        if self.state.shared_slot_entity_id == Some(entity_id) {
            return Some(&self.state);
        }
        self.extra_slots
            .iter()
            .find(|s| s.shared_slot_entity_id == Some(entity_id))
    }

    /// Look up the mutable per-Slot [`SpatialLensState`] for `entity_id` (s-887).
    #[cfg(test)]
    pub fn slot_state_mut(&mut self, entity_id: u32) -> Option<&mut SpatialLensState> {
        if self.state.shared_slot_entity_id == Some(entity_id) {
            return Some(&mut self.state);
        }
        self.extra_slots
            .iter_mut()
            .find(|s| s.shared_slot_entity_id == Some(entity_id))
    }

    /// Pack the active panel plus all visible extra shared `SceneInspector` panels into
    /// `self.headers` / `self.prims` with cleanly rebased panel indices (s-887).
    pub(super) fn pack_all_panels(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        mut tier2: Option<(
            &mut alchemy_ui_text::Tier2Atlas,
            crate::spatial_lens::Tier2GpuSlot,
        )>,
    ) {
        self.headers.clear();
        self.prims.clear();
        self.panel_owners.clear();
        if !self.state.visible {
            return;
        }
        let pending = shared
            .pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let held_ref = self.held_ref;
        let _ = crate::spatial_lens::extract::pack_personal_lens_with_frame_tier2_with_held_ref(
            &mut self.state,
            frame,
            &pending,
            &shared.epoch,
            &mut self.headers,
            &mut self.prims,
            tier2.as_mut().map(|(atlas, slot)| (&mut **atlas, *slot)),
            held_ref,
        );
        self.panel_owners
            .push(super::session::PanelOwner::PrimaryInspector);
        if self.state.formula_text.is_detached_visible() {
            crate::spatial_lens::formula_text::pack_detached_code_editor_panel(
                &mut self.state,
                &mut self.scratch_headers,
                &mut self.scratch_prims,
                tier2.as_mut().map(|(atlas, slot)| (&mut **atlas, *slot)),
            );
            if !self.scratch_headers.is_empty() {
                append_rebased_panels(
                    &self.scratch_headers,
                    &self.scratch_prims,
                    &mut self.headers,
                    &mut self.prims,
                );
                self.panel_owners
                    .push(super::session::PanelOwner::DetachedCodeEditor);
            }
        } else if self.state.shader_text.is_detached_visible() {
            crate::spatial_lens::shader_text::pack_detached_shader_code_editor_panel(
                &mut self.state,
                &mut self.scratch_headers,
                &mut self.scratch_prims,
                tier2.as_mut().map(|(atlas, slot)| (&mut **atlas, *slot)),
            );
            if !self.scratch_headers.is_empty() {
                append_rebased_panels(
                    &self.scratch_headers,
                    &self.scratch_prims,
                    &mut self.headers,
                    &mut self.prims,
                );
                self.panel_owners
                    .push(super::session::PanelOwner::DetachedCodeEditor);
            }
        }
        for (extra_idx, extra) in self.extra_slots.iter_mut().enumerate() {
            if !extra.visible {
                continue;
            }
            let _ = crate::spatial_lens::extract::pack_personal_lens_with_frame_tier2_with_held_ref(
                extra,
                frame,
                &pending,
                &shared.epoch,
                &mut self.scratch_headers,
                &mut self.scratch_prims,
                tier2.as_mut().map(|(atlas, slot)| (&mut **atlas, *slot)),
                held_ref,
            );
            append_rebased_panels(
                &self.scratch_headers,
                &self.scratch_prims,
                &mut self.headers,
                &mut self.prims,
            );
            self.panel_owners
                .push(super::session::PanelOwner::ExtraInspector(extra_idx));
        }
    }

    /// Repack the visible Spatial Lens panels using the Tier-2 CJK dynamic atlas so non-ASCII
    /// entity names and live IME edits render with real glyphs (S24 / s-887).
    pub fn repack_with_tier2(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        tier2_boards: &mut alchemy_ui_text::Tier2Atlas,
    ) {
        self.pack_all_panels(
            shared,
            frame,
            Some((tier2_boards, crate::spatial_lens::Tier2GpuSlot::Boards)),
        );
    }

    /// Append this controller's packed panels into a shared GPU upload buffer, rebasing
    /// `prim_start_index` and `GpuUiPrim::panel_and_kind` panel indices cleanly.
    pub fn append_panels_to(
        &self,
        dst_headers: &mut Vec<GpuPanelHeader>,
        dst_prims: &mut Vec<GpuUiPrim>,
    ) {
        append_rebased_panels(&self.headers, &self.prims, dst_headers, dst_prims);
    }

    /// Scroll with explicit 2D vertical/horizontal steps (s-1061).
    pub fn scroll_at_hover_xy(&mut self, vertical_steps: isize, horizontal_steps: isize) {
        self.state
            .scroll_at_hover_xy(vertical_steps, horizontal_steps);
        self.fresh_pack = false;
    }

    /// Forward navigation / selection / Undo / Redo / edit key into the focused code editor (s-1061 / s-1051).
    pub fn on_code_editor_key(
        &mut self,
        key: crate::code_editor::CodeEditorKey,
        mods: crate::code_editor::CodeEditorModifiers,
    ) {
        if self.state.is_editing_formula_text() {
            let _ = self
                .state
                .formula_text
                .on_key(key, mods, self.state.read_only);
            self.fresh_pack = false;
        } else if self.state.is_editing_shader_text() {
            let _ = self
                .state
                .shader_text
                .on_key(key, mods, self.state.read_only);
            self.fresh_pack = false;
        }
    }

    /// Forward clipboard paste into the focused code editor (s-1061 / s-1051).
    pub fn on_code_editor_paste(&mut self, text: &str) {
        if self.state.is_editing_formula_text() {
            let _ = self.state.formula_text.on_paste(text, self.state.read_only);
            self.fresh_pack = false;
        } else if self.state.is_editing_shader_text() {
            let _ = self.state.shader_text.on_paste(text, self.state.read_only);
            self.fresh_pack = false;
        }
    }

    /// Release focus from the code editor without discarding unapplied edits (s-1061 / s-1051).
    pub fn end_formula_text_edit(&mut self) {
        self.state.formula_text.end_edit();
        self.state.shader_text.end_edit();
        self.fresh_pack = false;
    }

    /// Visit the Shader DSL text surface state of the primary slot and all extra shared slots
    /// so in-flight two-phase Apply commits still reach their originating panel after focus swaps (s-1051).
    pub fn for_each_shader_text_mut(
        &mut self,
        mut f: impl FnMut(&mut crate::spatial_lens::shader_text::ShaderTextSurfaceState),
    ) {
        f(&mut self.state.shader_text);
        for extra in &mut self.extra_slots {
            f(&mut extra.shader_text);
        }
    }
}
