//! Selection, multi-selection, pane wheel routing, and transient UI reset for [`SpatialLensState`].
//!
//! Guarantees: deterministic primary/multi-selection invariants capped to `MAX_EDIT_BATCH_OPS`
//! and consistent X-Ray row synchronization.
//! Non-guarantees: click dispatch (see `click`) or reference bind completion (`ref_bind`).

use std::sync::Arc;

use alchemy_shared_sim::PropValue;

use super::super::super::frame_view::{
    flatten_scene_hierarchy, flatten_scene_hierarchy_from,
    flatten_scene_hierarchy_from_with_collapsed, flatten_scene_hierarchy_with_collapsed,
    FrameViewPair, HierarchyTreeRow, NODE_PROP_NAME,
};
use super::super::layout::{content_pad, row_id_for_entity};
use super::model::{left_pane_width, InspectorAction, SpatialLensState, PANE_GAP};
use crate::sync::epoch_view::EpochViewState;

impl SpatialLensState {
    /// Borrow the panel-local set of collapsed Hierarchy entity IDs (s-904).
    #[cfg(test)]
    #[inline]
    pub fn collapsed_entities(&self) -> &std::collections::HashSet<u32> {
        &self.collapsed_entities
    }

    /// True when `entity_id` is currently collapsed in this panel's Hierarchy (s-904).
    #[inline]
    pub fn is_hierarchy_collapsed(&self, entity_id: u32) -> bool {
        self.collapsed_entities.contains(&entity_id)
    }

    /// Remove non-live entity IDs from `collapsed_entities` (panel-local prune · s-904).
    pub fn prune_dead_collapsed_entities(&mut self, scene: &alchemy_shared_sim::SceneStore) {
        self.collapsed_entities.retain(|&id| scene.is_live(id));
    }

    /// Clamp `hierarchy_scroll` to the valid range for the current `hierarchy_cache` (s-904).
    #[inline]
    pub(super) fn clamp_hierarchy_scroll(&mut self) {
        let total = self.hierarchy_cache.len();
        if total == 0 {
            self.hierarchy_scroll = 0;
        } else {
            let max_scroll = total.saturating_sub(1);
            if self.hierarchy_scroll > max_scroll {
                self.hierarchy_scroll = max_scroll;
            }
        }
    }

    /// Toggle collapse state for `entity_id` in this panel's Hierarchy without resetting scroll (s-904).
    pub fn toggle_hierarchy_collapse(&mut self, entity_id: u32) {
        if !self.collapsed_entities.remove(&entity_id) {
            self.collapsed_entities.insert(entity_id);
        }
        self.hierarchy_cache_key = (0, 0, 0, None);
    }

    /// Handle a primary click on a Hierarchy collapse chevron toggle (s-904).
    ///
    /// Flips `collapsed_entities` without changing selection or emitting any network action.
    pub(super) fn handle_hierarchy_collapse_click(
        &mut self,
        vis_idx: u32,
        frame: &FrameViewPair,
    ) -> (bool, Option<InspectorAction>) {
        if !self.hierarchy_filter.trim().is_empty() {
            return (false, None);
        }
        self.ensure_hierarchy_cache(frame);
        let Some(row) = self.hierarchy_cache.get(vis_idx as usize).copied() else {
            return (false, None);
        };
        if !row.has_children {
            return (false, None);
        }
        self.toggle_hierarchy_collapse(row.entity_id);
        self.ensure_hierarchy_cache(frame);
        (true, None)
    }

    /// Refresh flattened Hierarchy cache when `frame.scene` generation, `root_entity_id`,
    /// filter, or `collapsed_entities` changed (S7 / s-887 / s-904).
    pub fn ensure_hierarchy_cache(&mut self, frame: &FrameViewPair) -> &[HierarchyTreeRow] {
        let live_root = self
            .root_entity_id
            .filter(|&eid| eid != 0 && frame.scene.is_live(eid));
        let key = (
            Arc::as_ptr(&frame.scene) as usize,
            frame.scene.max_lamport(),
            frame.scene.len(),
            live_root,
        );
        if self.hierarchy_cache_key != key {
            self.prune_dead_collapsed_entities(&frame.scene);
            let filter = self.hierarchy_filter.trim();
            let bypass_collapse = !filter.is_empty();
            let mut rows = match (live_root, bypass_collapse) {
                (Some(root_eid), true) => flatten_scene_hierarchy_from(&frame.scene, root_eid),
                (Some(root_eid), false) => flatten_scene_hierarchy_from_with_collapsed(
                    &frame.scene,
                    root_eid,
                    &self.collapsed_entities,
                ),
                (None, true) => flatten_scene_hierarchy(&frame.scene),
                (None, false) => {
                    flatten_scene_hierarchy_with_collapsed(&frame.scene, &self.collapsed_entities)
                }
            };
            if !filter.is_empty() {
                let needle = filter.to_lowercase();
                let needle_is_digits = needle.bytes().all(|b| b.is_ascii_digit());
                let mut id_buf = String::with_capacity(16);
                rows.retain(|row| {
                    let name_matches = match frame.scene.property(row.entity_id, NODE_PROP_NAME) {
                        Some(PropValue::Bytes(b)) => {
                            std::str::from_utf8(b).is_ok_and(|s| s.to_lowercase().contains(&needle))
                        }
                        _ => false,
                    };
                    if name_matches {
                        return true;
                    }
                    if !needle_is_digits {
                        return false;
                    }
                    id_buf.clear();
                    let _ =
                        std::fmt::Write::write_fmt(&mut id_buf, format_args!("{}", row.entity_id));
                    id_buf.contains(&needle)
                });
            }
            self.hierarchy_cache = rows;
            self.hierarchy_cache_key = key;
            self.clamp_hierarchy_scroll();
            self.prune_dead_multi_selected(&frame.scene);
        }
        &self.hierarchy_cache
    }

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

    /// Route 2D scroll `(vertical_steps, horizontal_steps)` to Code Editor (when hovered) or
    /// Hierarchy / Inspector panes (I-1 / s-1061).
    pub fn scroll_at_hover_xy(&mut self, vertical_steps: isize, horizontal_steps: isize) {
        if vertical_steps == 0 && horizontal_steps == 0 {
            return;
        }
        let hovering_embedded_code = self.formula_text.root_entity_id.is_some()
            && !self.formula_text.is_detached_visible()
            && self
                .last_hover_uv
                .is_some_and(|uv| self.formula_text.editor.contains_uv(uv));
        if (self.last_hover_detached_code && self.formula_text.is_detached_visible())
            || hovering_embedded_code
        {
            self.formula_text
                .on_scroll(vertical_steps, horizontal_steps);
            return;
        }
        let hovering_embedded_shader = self.shader_text.root_entity_id.is_some()
            && !self.shader_text.is_detached_visible()
            && self
                .last_hover_uv
                .is_some_and(|uv| self.shader_text.editor.contains_uv(uv));
        if (self.last_hover_detached_code && self.shader_text.is_detached_visible())
            || hovering_embedded_shader
        {
            self.shader_text.on_scroll(vertical_steps, horizontal_steps);
            return;
        }
        if vertical_steps == 0 {
            return;
        }
        let right_pane_x = content_pad() + left_pane_width(self.width_px) + PANE_GAP;
        let in_right = self.last_hover_uv.is_some_and(|uv| uv[0] >= right_pane_x);
        if in_right {
            // Upper bound is applied in `build_lens_view` once the real content height is known.
            self.inspector_scroll =
                (self.inspector_scroll + (vertical_steps as f32) * 28.0).max(0.0);
        } else {
            let next = self.hierarchy_scroll as isize + vertical_steps;
            self.hierarchy_scroll = next.max(0) as usize;
        }
    }

    /// Select an entity by `EntityId` and reset right-pane transient state (S7).
    pub fn select_entity(&mut self, entity_id: u32, epoch: &EpochViewState) {
        self.selected_entity_id = Some(entity_id);
        self.multi_selected.clear();
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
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

    /// Drop transient Name / Hierarchy-filter / Formula-code typing, Attach popup, reparent pick mode, active draft, and scalar scrub.
    pub fn reset_transient_ui(&mut self) {
        self.name_editing = false;
        self.finish_hierarchy_filter_edit();
        self.formula_text.end_edit();
        self.shader_text.end_edit();
        self.close_attach_browser();
        self.reparent_pending_child = None;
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
