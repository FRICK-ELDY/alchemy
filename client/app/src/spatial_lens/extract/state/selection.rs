//! Selection, multi-selection, pane wheel routing, and transient UI reset for [`SpatialLensState`].
//!
//! Guarantees: deterministic primary/multi-selection invariants capped to `MAX_EDIT_BATCH_OPS`
//! and consistent X-Ray row synchronization.
//! Non-guarantees: click dispatch (see `click`) or reference bind completion (`ref_bind`).

use alchemy_shared_sim::PropValue;

use super::super::super::frame_view::FrameViewPair;
use super::super::layout::{content_pad, row_id_for_entity};
use super::model::{left_pane_width, InspectorAction, SpatialLensState, PANE_GAP};
use crate::sync::epoch_view::EpochViewState;

impl SpatialLensState {
    /// Remove non-live entity IDs from `multi_selected` (and promote if primary died · S14).
    pub fn prune_dead_multi_selected(&mut self, scene: &alchemy_shared_sim::SceneStore) {
        self.multi_selected.retain(|&id| scene.is_live(id));
        if let Some(primary) = self.selected_entity_id {
            if !scene.is_live(primary) {
                self.close_attach_browser();
                self.selected_entity_id = if self.multi_selected.is_empty() {
                    None
                } else {
                    Some(self.multi_selected.remove(0))
                };
            }
        }
    }

    /// Route mouse wheel scroll to either left (Hierarchy) or right (Inspector) pane (I-1).
    pub fn scroll_at_hover(&mut self, steps: isize) {
        if steps == 0 {
            return;
        }
        let right_pane_x = content_pad() + left_pane_width(self.width_px) + PANE_GAP;
        let in_right = self.last_hover_uv.is_some_and(|uv| uv[0] >= right_pane_x);
        if in_right {
            // Upper bound is applied in `build_lens_view` once the real content height is known.
            self.inspector_scroll = (self.inspector_scroll + (steps as f32) * 28.0).max(0.0);
        } else {
            let next = self.hierarchy_scroll as isize + steps;
            self.hierarchy_scroll = next.max(0) as usize;
        }
    }

    /// Select an entity by `EntityId` and reset right-pane transient state (S7).
    ///
    /// Preserves an active `ComponentRef` [`Self::ref_bind_pending`] request so the user can
    /// click another entity in Hierarchy and then click `[Pick]` on any of its component headers (S15).
    pub fn select_entity(&mut self, entity_id: u32, epoch: &EpochViewState) {
        let keep_ref_bind = self.ref_bind_pending.filter(|p| p.is_component_ref());
        self.selected_entity_id = Some(entity_id);
        self.multi_selected.clear();
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
        self.ref_bind_pending = keep_ref_bind;
        epoch.set_xray_row(row_id_for_entity(epoch, entity_id));
    }

    /// True if `entity_id` is either the primary selection or part of `multi_selected` (S14).
    #[inline]
    pub fn is_entity_selected(&self, entity_id: u32) -> bool {
        self.selected_entity_id == Some(entity_id) || self.multi_selected.contains(&entity_id)
    }

    /// Return all unique selected entity IDs (primary first, capped to `MAX_EDIT_BATCH_OPS` · S14).
    pub fn all_selected_entity_ids(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(1 + self.multi_selected.len());
        if let Some(primary) = self.selected_entity_id {
            out.push(primary);
        }
        for &id in &self.multi_selected {
            if out.len() >= alchemy_protocol::MAX_EDIT_BATCH_OPS {
                break;
            }
            if id != 0 && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// Toggle `entity_id` in the multi-selection set (Shift+Click on Desktop or Multi mode · S14).
    pub fn toggle_multi_select(&mut self, entity_id: u32, epoch: &EpochViewState) {
        if entity_id == 0 {
            return;
        }
        if self.selected_entity_id == Some(entity_id) {
            // Promote next multi_selected member to primary, or clear if none remain.
            if let Some(next_primary) = self.multi_selected.first().copied() {
                self.close_attach_browser();
                self.multi_selected.remove(0);
                self.selected_entity_id = Some(next_primary);
                epoch.set_xray_row(row_id_for_entity(epoch, next_primary));
            } else {
                self.clear_selection(epoch);
            }
            return;
        }
        if let Some(pos) = self.multi_selected.iter().position(|&id| id == entity_id) {
            self.multi_selected.remove(pos);
            return;
        }
        if self.selected_entity_id.is_none() {
            self.select_entity(entity_id, epoch);
            return;
        }
        if 1 + self.multi_selected.len() < alchemy_protocol::MAX_EDIT_BATCH_OPS {
            self.multi_selected.push(entity_id);
        }
    }

    /// Drop transient Name / Hierarchy-filter typing, Attach popup, reparent pick mode, active draft, and scalar scrub.
    pub fn reset_transient_ui(&mut self) {
        self.name_editing = false;
        self.finish_hierarchy_filter_edit();
        self.close_attach_browser();
        self.reparent_pending_child = None;
        self.ref_bind_pending = None;
        self.scalar_scrub = None;
        self.draft = None;
    }

    /// Clear the right-pane target: drop selection, X-Ray, scrubs, and transient edit/menu state.
    /// Clear both primary and multi-selection state (S14).
    pub fn clear_selection(&mut self, epoch: &EpochViewState) {
        self.selected_entity_id = None;
        self.multi_selected.clear();
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
        epoch.set_xray_row(None);
    }

    /// Build a `SetComponentField` action updating a `SceneInspector` EntityRef field on this
    /// panel's bound shared Slot (returns `None` when offline / unbound / read-only · s-887).
    pub(crate) fn shared_inspector_ref_action(
        &self,
        frame: &FrameViewPair,
        field_id: u32,
        target: Option<u32>,
    ) -> Option<InspectorAction> {
        if self.read_only {
            return None;
        }
        let slot_eid = self.shared_slot_entity_id?;
        let cid =
            crate::spatial_lens::shared_slot::resolve_scene_inspector_cid(&frame.scene, slot_eid)?;
        Some(InspectorAction::SetComponentField {
            entity_id: slot_eid,
            component_id: cid,
            field_id,
            value: PropValue::EntityRef(target.unwrap_or(0)),
        })
    }
}
