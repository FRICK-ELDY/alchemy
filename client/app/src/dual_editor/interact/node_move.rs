//! Node-card spatial picking, local volatile move preview, and 3-axis POS batch commit (s-914).

#![forbid(unsafe_code)]

use alchemy_shared_sim::{EntityId, SceneStore};
use glam::Vec3;

use super::commands::is_entity_or_ancestor_locked;
use super::{
    DualEditorCommand, DualEditorFeedback, DualEditorInteraction, DualEditorRejectReason,
    NodeMoveDrag, PreviewWire, WireDragAnchor, NODE_MOVE_POS_EPS,
};
use crate::context_radial::HandSide;
use crate::dual_editor::extract::extract_unpacked_graph;
use crate::dual_editor::pick::{
    pick_in_extracted, DualEditorHit, DualEditorHitKind, DualEditorWireHit,
};
use crate::dual_editor::pose::{compute_bezier_controls, PoseSource};
use crate::world_hit::Ray;

impl DualEditorInteraction {
    pub const fn new() -> Self {
        Self {
            visible: true,
            drag_node: None,
            drag_wire: None,
            last_feedback: None,
            pending_pull_wires: Vec::new(),
        }
    }

    #[inline]
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.drag_node.is_some() || self.drag_wire.is_some()
    }

    #[inline]
    pub const fn active_hand(&self) -> Option<HandSide> {
        if let Some(d) = self.drag_node {
            return d.hand;
        }
        if let Some(w) = self.drag_wire {
            return w.hand;
        }
        None
    }

    /// Volatile world position override for the node currently being dragged.
    #[inline]
    pub fn preview_node_override(&self) -> Option<(EntityId, Vec3)> {
        self.drag_node
            .map(|d| (d.owner_entity_id, d.preview_world_pos))
    }

    /// Build a 3D Bezier preview wire for the active wire drag, if any.
    pub fn preview_wire(&self) -> Option<PreviewWire> {
        let drag = self.drag_wire?;
        let warning = drag
            .validation
            .is_some_and(super::WireDragValidation::is_err);
        let (start, end) = match drag.anchor {
            WireDragAnchor::Output(_) => (drag.anchor_world_pos, drag.tip_world_pos),
            WireDragAnchor::Input(_) => (drag.tip_world_pos, drag.anchor_world_pos),
        };
        let (p0, p1, p2, p3) =
            compute_bezier_controls(start, drag.anchor_rot, end, drag.anchor_rot)?;
        Some(PreviewWire {
            domain: drag.domain,
            lane: drag.lane,
            value_type: drag.value_type,
            p0,
            p1,
            p2,
            p3,
            warning,
        })
    }

    /// Cancel any in-flight local drag and clear local rejection feedback without network edits.
    pub fn cancel(&mut self) {
        self.drag_node = None;
        self.drag_wire = None;
        self.last_feedback = None;
    }

    /// Pick the closest Unpacked node body or port under `ray` (respecting `visible` and active drag).
    pub fn pick(
        &self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
    ) -> Option<DualEditorHit> {
        crate::dual_editor::pick::pick_dual_editor(
            store,
            pose_source,
            ray,
            self.visible,
            self.preview_node_override(),
        )
    }

    /// Pick the closest Unpacked 3D Bezier wire under `ray` (s-1060).
    pub fn pick_wire(
        &self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
    ) -> Option<DualEditorWireHit> {
        crate::dual_editor::pick::pick_dual_editor_wire(
            store,
            pose_source,
            ray,
            self.visible,
            self.preview_node_override(),
        )
    }

    /// Attempt to start moving an Unpacked `FormulaNode` card hit by `ray`.
    pub fn begin_node_move(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        hand: Option<HandSide>,
        read_only: bool,
    ) -> bool {
        if !self.visible || self.is_active() {
            return false;
        }
        let extracted = extract_unpacked_graph(store, pose_source);
        let Some(hit) = pick_in_extracted(&extracted, ray) else {
            return false;
        };
        if !matches!(hit.kind, DualEditorHitKind::NodeBody) {
            return false;
        }
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return false;
        }
        if is_entity_or_ancestor_locked(store, hit.owner_entity_id)
            || is_entity_or_ancestor_locked(store, hit.root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return false;
        }
        let Some(node) = extracted
            .nodes
            .iter()
            .find(|n| n.component_id == hit.component_id)
        else {
            return false;
        };
        if !node.pose.pos.is_finite() {
            return false;
        }
        // Host `POS_X/Y/Z` is authoritative in world space (`apply_pending_inspector_pos`
        // recomputes parent-local offsets), so capture the live world pose as CAS baseline.
        self.drag_node = Some(NodeMoveDrag {
            component_id: node.component_id,
            owner_entity_id: node.owner_entity_id,
            root_entity_id: node.root_entity_id,
            hand,
            grab_distance: hit.t.max(0.15),
            hit_offset: node.pose.pos - hit.world_point,
            start_world_pos: [
                f64::from(node.pose.pos.x),
                f64::from(node.pose.pos.y),
                f64::from(node.pose.pos.z),
            ],
            preview_world_pos: node.pose.pos,
        });
        self.last_feedback = None;
        true
    }

    /// Update the local volatile preview position of the currently dragged node card.
    pub fn update_node_move(&mut self, ray: Ray) {
        let Some(drag) = self.drag_node.as_mut() else {
            return;
        };
        if !ray.origin.is_finite() || !ray.dir.is_finite() || ray.dir.length_squared() <= 1e-6 {
            return;
        }
        let dir = ray.dir.normalize_or_zero();
        let next = ray.origin + dir * drag.grab_distance + drag.hit_offset;
        if next.is_finite() {
            drag.preview_world_pos = next;
        }
    }

    /// Finish the node move drag and emit a single `CommitNodeMove` command (up to 3 world POS ops).
    pub fn end_node_move(&mut self, store: &SceneStore) -> Option<DualEditorCommand> {
        let drag = self.drag_node.take()?;
        if is_entity_or_ancestor_locked(store, drag.owner_entity_id)
            || is_entity_or_ancestor_locked(store, drag.root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(drag.component_id),
                world_pos: drag.preview_world_pos,
            });
            return None;
        }
        if !drag.preview_world_pos.is_finite() {
            return None;
        }
        let after_world_pos = [
            f64::from(drag.preview_world_pos.x),
            f64::from(drag.preview_world_pos.y),
            f64::from(drag.preview_world_pos.z),
        ];
        let moved = (0..3)
            .any(|i| (after_world_pos[i] - drag.start_world_pos[i]).abs() > NODE_MOVE_POS_EPS);
        moved.then_some(DualEditorCommand::CommitNodeMove {
            entity_id: drag.owner_entity_id,
            before_world_pos: drag.start_world_pos,
            after_world_pos,
        })
    }
}
