//! Controller-scoped Resonite-style reference grab & Hierarchy drop-Reparent lifecycle
//! (`HeldRefGrab` · s-905 / s-906).
//!
//! Guarantees:
//! - Holds a single client-local volatile [`HeldRefGrab`] across all live shared `SceneInspector`
//!   panels so a reference grabbed on panel A can be applied on panel B via Primary interact or
//!   dropped onto a valid Hierarchy row / `* Root` to emit `InspectorAction::ReparentNode`.
//! - Ray-based grab start (`try_begin_ref_grab_for_ray`) inspects both the active panel and any
//!   extra shared panels; returns `None` on panel margins / non-grabbable controls so normal
//!   shared-panel Grab proceeds unhindered.
//! - Releasing the grab (`release_held_ref` / `release_held_ref_for_ray`) never emits a reference
//!   bind action (`SetComponentField`).
//!
//! Non-guarantees:
//! - Network replication of held reference tokens.
//! - Sibling ordering or Component drag-and-drop relocation.

use crate::spatial_lens::extract::HeldRefGrab;
#[cfg(test)]
use crate::spatial_lens::extract::InspectorAction;
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::spatial_lens::hit::pick_panel;
use crate::world_hit::Ray;

use super::session::{SpatialLensCommand, SpatialLensController};

/// Outcome of releasing a locally held `s-905` [`HeldRefGrab`] along a pointer ray (s-906 / s-1060).
#[derive(Clone, Debug)]
pub enum HeldRefReleaseOutcome {
    /// Released over a valid Hierarchy row / `* Root` -> emit `ReparentNode`.
    Reparent(SpatialLensCommand),
    /// Released over an Inspector panel surface (non-reparentable area; not empty space).
    DroppedOnPanel,
    /// Released outside all visible Inspector panels (eligible for `FluxTool` spatial node spawn).
    DroppedInSpace(HeldRefGrab),
}

impl SpatialLensController {
    /// Currently held local reference grab token, if any (s-905 / s-914).
    #[inline]
    pub fn held_ref(&self) -> Option<HeldRefGrab> {
        self.held_ref
    }

    /// True while a local `EntityRef` / `ComponentRef` grab is active (s-905).
    #[inline]
    pub fn is_holding_ref(&self) -> bool {
        self.held_ref.is_some()
    }

    /// Release any held reference grab token without emitting an action (cancel path · s-905).
    /// Returns `true` if a token was held.
    #[inline]
    pub fn release_held_ref(&mut self) -> bool {
        let had = self.held_ref.take().is_some();
        if had {
            self.fresh_pack = false;
        }
        had
    }

    /// Release any held reference grab token and, if a `GrabbedRefPayload::Entity` is released
    /// over a valid Hierarchy row or `* Root` on any visible interactive panel, emit
    /// `SpatialLensCommand::Action(InspectorAction::ReparentNode { .. })` (s-906).
    ///
    /// Always clears `self.held_ref` regardless of whether a valid drop target was hit.
    /// Never emits a reference bind (`SetComponentField`); reference fields respond exclusively
    /// to Primary interact.
    #[cfg(test)]
    pub fn release_held_ref_for_ray(
        &mut self,
        ray: Option<Ray>,
        frame: &FrameViewPair,
    ) -> Option<SpatialLensCommand> {
        match self.release_held_ref_for_ray_with_outcome(ray, frame) {
            Some(HeldRefReleaseOutcome::Reparent(cmd)) => Some(cmd),
            _ => None,
        }
    }

    /// Release any held reference grab token and classify the drop as Hierarchy `Reparent`,
    /// `DroppedOnPanel`, or `DroppedInSpace(held)` for `FluxTool` spatial node spawn (s-1060).
    pub fn release_held_ref_for_ray_with_outcome(
        &mut self,
        ray: Option<Ray>,
        frame: &FrameViewPair,
    ) -> Option<HeldRefReleaseOutcome> {
        let held = self.held_ref.take()?;
        self.fresh_pack = false;
        let Some(ray) = ray else {
            return Some(HeldRefReleaseOutcome::DroppedInSpace(held));
        };
        if !self.state.visible
            || self.state.scrub.is_some()
            || self.state.scalar_scrub.is_some()
            || self.headers.is_empty()
        {
            return Some(HeldRefReleaseOutcome::DroppedInSpace(held));
        }
        let Some(hit) = pick_panel(ray, &self.headers, &self.prims) else {
            return Some(HeldRefReleaseOutcome::DroppedInSpace(held));
        };
        if hit.binding_id == 0 {
            return Some(HeldRefReleaseOutcome::DroppedOnPanel);
        }
        let action = if hit.panel_index == 0 {
            self.state
                .try_drop_reparent_at_binding(hit.binding_id, held, frame)
        } else {
            let visible_extra_idx = (hit.panel_index - 1) as usize;
            let Some(extra) = self
                .extra_slots
                .iter_mut()
                .filter(|e| e.visible)
                .nth(visible_extra_idx)
            else {
                return Some(HeldRefReleaseOutcome::DroppedOnPanel);
            };
            extra.try_drop_reparent_at_binding(hit.binding_id, held, frame)
        };
        Some(match action {
            Some(act) => HeldRefReleaseOutcome::Reparent(SpatialLensCommand::Action(act)),
            None => HeldRefReleaseOutcome::DroppedOnPanel,
        })
    }

    /// Attempt to start a reference grab from `binding` on the currently focused panel (s-905).
    #[cfg(test)]
    pub fn try_begin_ref_grab_at_binding(
        &mut self,
        binding: u32,
        frame: &FrameViewPair,
    ) -> Option<HeldRefGrab> {
        if !self.state.visible
            || self.state.read_only
            || self.state.scrub.is_some()
            || self.state.scalar_scrub.is_some()
        {
            return None;
        }
        let payload = self.state.resolve_grabbable_ref(binding, frame)?;
        let held = HeldRefGrab {
            payload,
            source_slot_entity_id: self.state.shared_slot_entity_id,
        };
        self.held_ref = Some(held);
        self.fresh_pack = false;
        Some(held)
    }

    /// Attempt to start a reference grab by ray-picking across all visible panels (s-905).
    ///
    /// Returns `Some(held)` and stores it in `self.held_ref` only when `ray` hits a Hierarchy
    /// entity row or Component header bar on an interactive panel; returns `None` on panel
    /// margins / empty space / read-only panels so world/panel Grab can fall through.
    pub fn try_begin_ref_grab_for_ray(
        &mut self,
        ray: Ray,
        frame: &FrameViewPair,
    ) -> Option<HeldRefGrab> {
        if !self.state.visible
            || self.state.scrub.is_some()
            || self.state.scalar_scrub.is_some()
            || self.headers.is_empty()
        {
            return None;
        }
        let hit = pick_panel(ray, &self.headers, &self.prims)?;
        if hit.binding_id == 0 {
            return None;
        }
        let (payload, source_slot_entity_id) = if hit.panel_index == 0 {
            let payload = self.state.resolve_grabbable_ref(hit.binding_id, frame)?;
            (payload, self.state.shared_slot_entity_id)
        } else {
            let visible_extra_idx = (hit.panel_index - 1) as usize;
            let extra = self
                .extra_slots
                .iter_mut()
                .filter(|e| e.visible)
                .nth(visible_extra_idx)?;
            let payload = extra.resolve_grabbable_ref(hit.binding_id, frame)?;
            (payload, extra.shared_slot_entity_id)
        };
        let held = HeldRefGrab {
            payload,
            source_slot_entity_id,
        };
        self.held_ref = Some(held);
        self.fresh_pack = false;
        Some(held)
    }

    /// Apply the currently held reference to a compatible reference field at `binding` on the
    /// currently focused panel without releasing `self.held_ref` (s-905).
    #[cfg(test)]
    pub fn try_apply_held_ref_at_binding(
        &self,
        binding: u32,
        frame: &FrameViewPair,
    ) -> Option<InspectorAction> {
        let held = self.held_ref?;
        self.state
            .try_apply_held_ref_at_binding(binding, held, frame)
    }
}
