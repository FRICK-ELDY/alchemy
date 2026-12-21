//! Top-level primary click dispatch for Hierarchy rows, toolbars, Gizmo modes, and Attach browser.
//!
//! Guarantees: commits active inline Name edits on focus loss, routes Hierarchy/toolbar/Attach
//! bindings deterministically, and delegates Component header/field clicks to `click_component`.
//! Non-guarantees: transport dispatch or continuous pointer drag scrubbing (see `scalar_scrub`).

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_shared_sim::PropValue;

use super::super::super::frame_view::{
    resolve_node_active, resolve_node_name, FrameViewPair, InspectorDraft, NODE_PROP_ACTIVE,
    NODE_PROP_NAME,
};
use super::super::bindings::{
    decode_hierarchy_binding, decode_hierarchy_collapse_binding, is_attach_browser_binding,
    INSPECT_ACTION_ATTACH_BROWSER_BACK, INSPECT_ACTION_ATTACH_MENU_BG,
    INSPECT_ACTION_CLEAR_HIERARCHY, INSPECT_ACTION_CLEAR_SELECTION, INSPECT_ACTION_CLOSE_PANEL,
    INSPECT_ACTION_CREATE_BOX, INSPECT_ACTION_CREATE_CHILD_ENTITY, INSPECT_ACTION_CREATE_EMPTY,
    INSPECT_ACTION_CREATE_LIGHT, INSPECT_ACTION_CREATE_PARENT_ENTITY, INSPECT_ACTION_CREATE_SPHERE,
    INSPECT_ACTION_DELETE_NODE, INSPECT_ACTION_FORMULA_TEXT_FOCUS, INSPECT_ACTION_GIZMO_ROTATE,
    INSPECT_ACTION_GIZMO_SCALE, INSPECT_ACTION_GIZMO_SNAP, INSPECT_ACTION_GIZMO_SPACE,
    INSPECT_ACTION_GIZMO_TRANSLATE, INSPECT_ACTION_HIERARCHY_FILTER, INSPECT_ACTION_MULTI_DELETE,
    INSPECT_ACTION_MULTI_DUPLICATE, INSPECT_ACTION_MULTI_SELECT_TOGGLE, INSPECT_ACTION_OPEN_ROOT,
    INSPECT_ACTION_REPARENT_MODE, INSPECT_ACTION_REPARENT_ROOT, INSPECT_ACTION_SAVE_PREFAB,
    INSPECT_ACTION_TOGGLE_ATTACH_MENU, INSPECT_FIELD_ACTIVE, INSPECT_FIELD_NAME,
};
use super::model::{InspectorAction, SpatialLensState};
use crate::sync::epoch_view::EpochViewState;

impl SpatialLensState {
    /// Handle a primary click on a Lens binding using the frozen [`FrameViewPair`] (S7 / S13 / s-887).
    ///
    /// Returns `(consumed, optional_network_action)`.
    /// When `self.read_only` is true (permission gate denied), all interactive mutations are
    /// fail-closed disabled (view-only).
    pub fn handle_click_with_frame(
        &mut self,
        binding: u32,
        frame: &FrameViewPair,
        pending: &PendingEditOverlay,
        epoch: &EpochViewState,
    ) -> (bool, Option<InspectorAction>) {
        if self.read_only {
            self.reset_transient_ui();
            return (false, None);
        }
        if binding == 0 {
            let name_act = self.finish_name_edit();
            self.finish_hierarchy_filter_edit();
            self.close_attach_browser();
            return (false, name_act);
        }
        let is_text_edit_target =
            binding == INSPECT_FIELD_NAME || self.is_utf8_text_field_binding(binding, frame);
        if !is_text_edit_target {
            if let Some(name_act) = self.finish_name_edit() {
                // Commit an in-progress name edit on focus loss so clicking another
                // toolbar button never silently discards the typed rename.
                self.close_attach_browser();
                // One-click focus transfer: Name → Hierarchy search (P2-2 review).
                if binding == INSPECT_ACTION_HIERARCHY_FILTER {
                    self.begin_hierarchy_filter_edit();
                }
                return (true, Some(name_act));
            }
        }
        if binding != INSPECT_ACTION_HIERARCHY_FILTER {
            self.finish_hierarchy_filter_edit();
        }
        if binding != INSPECT_ACTION_FORMULA_TEXT_FOCUS {
            self.formula_text.end_edit();
        }
        if !is_attach_browser_binding(binding) {
            self.close_attach_browser();
        }

        if let Some(vis_idx) = decode_hierarchy_collapse_binding(binding) {
            return self.handle_hierarchy_collapse_click(vis_idx, frame);
        }

        if let Some(vis_idx) = decode_hierarchy_binding(binding) {
            self.ensure_hierarchy_cache(frame);
            if let Some(row) = self.hierarchy_cache.get(vis_idx as usize).copied() {
                if let Some(pending) = self.ref_bind_pending {
                    if !pending.is_component_ref() {
                        if let Some(act) = self.try_complete_world_ref_bind(row.entity_id, frame) {
                            return (true, Some(act));
                        }
                    } else {
                        // ComponentRef pending: switch Inspector to the clicked entity while
                        // preserving `ref_bind_pending` so any of its component `[Pick]` buttons
                        // (including 2nd+ components of the same kind) can be chosen explicitly.
                        self.select_entity(row.entity_id, epoch);
                        let sync_act = self.shared_inspector_ref_action(
                            frame,
                            alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                            self.selected_entity_id,
                        );
                        return (true, sync_act);
                    }
                }
                if let Some(child) = self.reparent_pending_child.take() {
                    if child != row.entity_id {
                        return (
                            true,
                            Some(InspectorAction::ReparentNode {
                                child_entity_id: child,
                                new_parent_entity_id: row.entity_id,
                            }),
                        );
                    }
                    return (true, None);
                }
                if self.multi_select_mode {
                    self.toggle_multi_select(row.entity_id, epoch);
                } else {
                    self.select_entity(row.entity_id, epoch);
                }
                let sync_act = self.shared_inspector_ref_action(
                    frame,
                    alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                    self.selected_entity_id,
                );
                return (true, sync_act);
            }
            return (false, None);
        }

        if let Some(res) = self.handle_formula_text_click(binding) {
            return res;
        }

        let selected_entity = self.selected_entity_id;

        match binding {
            INSPECT_ACTION_CLOSE_PANEL => {
                self.visible = false;
                self.reset_transient_ui();
                self.reset_panel_dimensions();
                let close_act = match self.shared_slot_entity_id.take() {
                    Some(entity_id) => {
                        self.closing_slot_entity_id = Some(entity_id);
                        self.shared_spawn_pending = super::model::SharedSpawnPending::None;
                        Some(InspectorAction::CloseSharedInspector { entity_id })
                    }
                    None => {
                        if let super::model::SharedSpawnPending::AwaitingBind(started_at) =
                            self.shared_spawn_pending
                        {
                            self.shared_spawn_pending =
                                super::model::SharedSpawnPending::CancelOnBind(started_at);
                        }
                        None
                    }
                };
                return (true, close_act);
            }
            INSPECT_ACTION_CLEAR_HIERARCHY => {
                let had_custom_root = self.root_entity_id.is_some();
                self.hierarchy_root_open = false;
                self.set_root_entity_id(None);
                self.hierarchy_scroll = 0;
                self.hierarchy_filter_editing = false;
                self.clear_hierarchy_filter();
                self.clear_selection(epoch);
                let sync_act = if had_custom_root {
                    self.shared_slot_entity_id.and_then(|slot_eid| {
                        let cid = crate::spatial_lens::shared_slot::resolve_scene_inspector_cid(
                            &frame.scene,
                            slot_eid,
                        )?;
                        Some(InspectorAction::ClearSharedInspectorRefs {
                            entity_id: slot_eid,
                            component_id: cid,
                        })
                    })
                } else {
                    self.shared_inspector_ref_action(
                        frame,
                        alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                        None,
                    )
                };
                return (true, sync_act);
            }
            INSPECT_ACTION_OPEN_ROOT => {
                self.hierarchy_root_open = true;
                let had_custom_root = self.root_entity_id.is_some();
                self.set_root_entity_id(None);
                self.hierarchy_scroll = 0;
                let sync_act = had_custom_root
                    .then(|| {
                        self.shared_inspector_ref_action(
                            frame,
                            alchemy_protocol::edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY,
                            None,
                        )
                    })
                    .flatten();
                return (true, sync_act);
            }
            INSPECT_ACTION_HIERARCHY_FILTER => {
                self.begin_hierarchy_filter_edit();
                return (true, None);
            }
            INSPECT_ACTION_CLEAR_SELECTION => {
                self.clear_selection(epoch);
                let sync_act = self.shared_inspector_ref_action(
                    frame,
                    alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                    None,
                );
                return (true, sync_act);
            }
            INSPECT_ACTION_ATTACH_MENU_BG => {
                if self.attach_menu_open && selected_entity.is_some() {
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_ATTACH_BROWSER_BACK => {
                if self.attach_menu_open && selected_entity.is_some() {
                    self.attach_browser_path.pop();
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_CREATE_EMPTY => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Empty".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_BOX => {
                // s-736: Empty `box` + assets/view hierarchy macro (host-ID chain). Not BOX primitive.
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "box".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: true,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_SPHERE => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Sphere".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::SPHERE,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_LIGHT => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Light".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: true,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_CHILD_ENTITY => {
                let Some(parent) = selected_entity else {
                    return (false, None);
                };
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                self.close_attach_browser();
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: parent,
                        name: "Empty".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_PARENT_ENTITY => {
                let Some(child) = selected_entity else {
                    return (false, None);
                };
                let old_parent = frame.scene.parent(child).unwrap_or(0);
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                self.close_attach_browser();
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: old_parent,
                        name: "Empty".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: Some(child),
                    }),
                );
            }
            INSPECT_ACTION_DELETE_NODE => {
                if let Some(eid) = selected_entity {
                    self.clear_selection(epoch);
                    return (true, Some(InspectorAction::DeleteNode { entity_id: eid }));
                }
                return (false, None);
            }
            INSPECT_ACTION_REPARENT_MODE => {
                if let Some(eid) = selected_entity {
                    if self.reparent_pending_child == Some(eid) {
                        self.reparent_pending_child = None;
                    } else {
                        self.ref_bind_pending = None;
                        self.reparent_pending_child = Some(eid);
                        self.hierarchy_root_open = true;
                    }
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_REPARENT_ROOT => {
                if let Some(child) = self.reparent_pending_child.take() {
                    return (
                        true,
                        Some(InspectorAction::ReparentNode {
                            child_entity_id: child,
                            new_parent_entity_id: 0,
                        }),
                    );
                }
                return (true, None);
            }
            INSPECT_ACTION_SAVE_PREFAB => {
                if let Some(eid) = selected_entity {
                    self.reparent_pending_child = None;
                    self.ref_bind_pending = None;
                    return (
                        true,
                        Some(InspectorAction::SaveSubtreePrefab {
                            root_entity_id: eid,
                        }),
                    );
                }
                return (false, None);
            }
            INSPECT_ACTION_GIZMO_TRANSLATE => {
                self.gizmo_mode = alchemy_client_core::gizmo::GizmoMode::Translate;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_ROTATE => {
                self.gizmo_mode = alchemy_client_core::gizmo::GizmoMode::Rotate;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SCALE => {
                self.gizmo_mode = alchemy_client_core::gizmo::GizmoMode::Scale;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SPACE => {
                self.gizmo_space = self.gizmo_space.toggle();
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SNAP => {
                self.gizmo_snap.cycle_for_mode(self.gizmo_mode);
                return (true, None);
            }
            INSPECT_ACTION_MULTI_SELECT_TOGGLE => {
                self.multi_select_mode = !self.multi_select_mode;
                return (true, None);
            }
            INSPECT_ACTION_MULTI_DUPLICATE => {
                let ids: Vec<u32> = self
                    .all_selected_entity_ids()
                    .into_iter()
                    .filter(|&id| frame.scene.is_live(id))
                    .collect();
                if !ids.is_empty() {
                    return (
                        true,
                        Some(InspectorAction::DuplicateMulti { entity_ids: ids }),
                    );
                }
                return (false, None);
            }
            INSPECT_ACTION_MULTI_DELETE => {
                let ids: Vec<u32> = self
                    .all_selected_entity_ids()
                    .into_iter()
                    .filter(|&id| frame.scene.is_live(id))
                    .collect();
                if !ids.is_empty() {
                    return (true, Some(InspectorAction::DeleteMulti { entity_ids: ids }));
                }
                return (false, None);
            }
            INSPECT_FIELD_ACTIVE => {
                if let Some(eid) = selected_entity {
                    let cur = resolve_node_active(&frame.scene, pending, eid);
                    return (
                        true,
                        Some(InspectorAction::SetNodeField {
                            entity_id: eid,
                            field_id: NODE_PROP_ACTIVE,
                            value: PropValue::Bool(!cur),
                        }),
                    );
                }
                return (false, None);
            }
            INSPECT_FIELD_NAME => {
                if let Some(eid) = selected_entity {
                    self.finish_hierarchy_filter_edit();
                    let already_editing_node_name = self.name_editing
                        && matches!(
                            self.draft,
                            Some(InspectorDraft::Text {
                                entity_id,
                                component_id: None,
                                field_id: NODE_PROP_NAME,
                                ..
                            }) if entity_id == eid
                        );
                    let prev_commit = if !already_editing_node_name && self.name_editing {
                        self.finish_name_edit()
                    } else {
                        None
                    };
                    let cur = resolve_node_name(&frame.scene, pending, self.draft.as_ref(), eid)
                        .unwrap_or("")
                        .to_string();
                    self.draft = Some(InspectorDraft::Text {
                        entity_id: eid,
                        component_id: None,
                        field_id: NODE_PROP_NAME,
                        text: cur,
                    });
                    self.name_editing = true;
                    self.close_attach_browser();
                    return (true, prev_commit);
                }
                return (false, None);
            }
            INSPECT_ACTION_TOGGLE_ATTACH_MENU => {
                if selected_entity.is_some() {
                    if self.attach_menu_open {
                        self.close_attach_browser();
                    } else {
                        self.attach_menu_open = true;
                        self.attach_browser_path.clear();
                    }
                    return (true, None);
                }
                return (false, None);
            }
            _ => {}
        }

        // s-716 / s-771: hierarchical category_path drill-down / kind Attach from registry-driven bindings.
        if let Some(res) = self.handle_attach_browser_click(binding, selected_entity, frame) {
            return res;
        }

        let Some(eid) = selected_entity else {
            return (false, None);
        };
        self.handle_component_section_click(binding, eid, frame, pending)
    }
}
