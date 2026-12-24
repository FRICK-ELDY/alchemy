//! Component header & field primary click handling for [`SpatialLensState`].
//!
//! Guarantees: fail-closed validation when applying a [`HeldRefGrab`] to `EntityRef` / `ComponentRef`
//! fields on Primary interact, and clean inline text draft transitions for `Utf8Text` / `AssetUri`.
//! Non-guarantees: top-level toolbar/Hierarchy click handling (see `click`).

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_shared_sim::{ComponentKind, ComponentSpec, FieldValueKind, PropValue};

use super::super::super::binding::{
    decode_attach_category_slot, decode_attach_kind_disc, decode_inspector_binding,
    InspectorSection, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY, COMP_HEADER_COLLAPSE,
    COMP_HEADER_ENABLED, COMP_HEADER_REMOVE, MESH_MATERIAL_SLOT_SUB_ADD,
};
use super::super::super::frame_view::{resolve_component_field, FrameViewPair, InspectorDraft};
use super::super::bindings::attach_browser_subcategories_capped;
use super::model::{InspectorAction, SpatialLensState};
use super::ref_bind::HeldRefGrab;

impl SpatialLensState {
    /// Handle hierarchical category drill-down / kind Attach clicks from the Attach browser
    /// (s-716 / s-771). Returns `Some((consumed, action))` when `binding` belongs to the browser.
    pub(super) fn handle_attach_browser_click(
        &mut self,
        binding: u32,
        selected_entity: Option<u32>,
        frame: &FrameViewPair,
    ) -> Option<(bool, Option<InspectorAction>)> {
        if let Some(sub_slot) = decode_attach_category_slot(binding) {
            if selected_entity.is_none() || !self.attach_menu_open {
                return Some((false, None));
            }
            let idx = usize::from(sub_slot);
            let next_seg = {
                let (entries, _) = self.ensure_attach_browser_cache();
                attach_browser_subcategories_capped(entries)
                    .get(idx)
                    .copied()
            };
            if let Some(seg) = next_seg {
                self.attach_browser_path.push(seg);
            }
            return Some((true, None));
        }
        if let Some(disc) = decode_attach_kind_disc(binding) {
            let Some(eid) = selected_entity.filter(|_| self.attach_menu_open) else {
                return Some((false, None));
            };
            let Some(kind) = ComponentKind::from_u16(disc) else {
                // Unknown discriminant: consume, keep browser open (fail-closed · matches category).
                return Some((true, None));
            };
            self.close_attach_browser();
            let cid = self.alloc_component_id(frame);
            return Some((
                true,
                Some(InspectorAction::AttachComponent {
                    entity_id: eid,
                    component_id: cid,
                    kind,
                }),
            ));
        }
        None
    }

    pub(super) fn handle_component_section_click(
        &mut self,
        binding: u32,
        eid: u32,
        frame: &FrameViewPair,
        pending: &PendingEditOverlay,
        held_ref: Option<HeldRefGrab>,
    ) -> (bool, Option<InspectorAction>) {
        let Some(dec) = decode_inspector_binding(binding) else {
            return (false, None);
        };

        match dec.section {
            InspectorSection::ComponentHeader => {
                let Some(comp) = frame
                    .scene
                    .entity_components(eid)
                    .nth(dec.comp_slot as usize)
                else {
                    return (false, None);
                };
                match dec.sub_slot {
                    COMP_HEADER_COLLAPSE => {
                        if !self.collapsed_components.remove(&comp.id) {
                            self.collapsed_components.insert(comp.id);
                        }
                        (true, None)
                    }
                    COMP_HEADER_ENABLED => (
                        true,
                        Some(InspectorAction::SetComponentEnabled {
                            component_id: comp.id,
                            enabled: !comp.enabled,
                        }),
                    ),
                    COMP_HEADER_REMOVE => (
                        true,
                        Some(InspectorAction::DetachComponent {
                            component_id: comp.id,
                        }),
                    ),
                    _ => (false, None),
                }
            }
            InspectorSection::ComponentField => {
                let Some(comp) = frame
                    .scene
                    .entity_components(eid)
                    .nth(dec.comp_slot as usize)
                else {
                    return (false, None);
                };
                let Some(spec) = ComponentSpec::lookup(comp.kind)
                    .fields
                    .get(dec.field_idx as usize)
                else {
                    return (false, None);
                };
                if alchemy_shared_sim::is_box_collider_field_driven(
                    &frame.scene,
                    comp.id,
                    spec.field_id,
                ) {
                    return (false, None);
                }
                match spec.kind {
                    FieldValueKind::Bool if dec.sub_slot == COMP_FIELD_SUB_PRIMARY => {
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::Bool(b) => b,
                            _ => false,
                        };
                        return (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                value: PropValue::Bool(!cur),
                            }),
                        );
                    }
                    FieldValueKind::U32Enum { labels } => {
                        let count = labels.len() as u32;
                        if count == 0 {
                            return (false, None);
                        }
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::U32(v) => v,
                            _ => 0,
                        };
                        let next = (cur + 1) % count;
                        return (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                value: PropValue::U32(next),
                            }),
                        );
                    }
                    FieldValueKind::EntityRef => {
                        if dec.sub_slot == COMP_FIELD_SUB_CLEAR {
                            return (
                                true,
                                Some(InspectorAction::SetComponentField {
                                    entity_id: eid,
                                    component_id: comp.id,
                                    field_id: spec.field_id,
                                    value: PropValue::EntityRef(0),
                                }),
                            );
                        }
                        if dec.sub_slot == COMP_FIELD_SUB_PRIMARY {
                            if let Some(held) = held_ref {
                                return (
                                    true,
                                    self.try_apply_held_ref_at_binding(binding, held, frame),
                                );
                            }
                            return (true, None);
                        }
                    }
                    FieldValueKind::ComponentRef { .. } => {
                        if dec.sub_slot == COMP_FIELD_SUB_CLEAR {
                            return (
                                true,
                                Some(InspectorAction::SetComponentField {
                                    entity_id: eid,
                                    component_id: comp.id,
                                    field_id: spec.field_id,
                                    value: PropValue::ComponentRef(0),
                                }),
                            );
                        }
                        if dec.sub_slot == COMP_FIELD_SUB_PRIMARY {
                            if let Some(held) = held_ref {
                                return (
                                    true,
                                    self.try_apply_held_ref_at_binding(binding, held, frame),
                                );
                            }
                            return (true, None);
                        }
                    }
                    FieldValueKind::Utf8Text | FieldValueKind::AssetUri
                        if dec.sub_slot == COMP_FIELD_SUB_PRIMARY =>
                    {
                        self.finish_hierarchy_filter_edit();
                        let already_editing_this = self.name_editing
                            && matches!(
                                self.draft,
                                Some(InspectorDraft::Text {
                                    entity_id,
                                    component_id: Some(d_cid),
                                    field_id,
                                    ..
                                }) if entity_id == eid
                                    && d_cid == comp.id
                                    && field_id == spec.field_id
                            );
                        let prev_commit = if !already_editing_this && self.name_editing {
                            self.finish_name_edit()
                        } else {
                            None
                        };
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::Bytes(b) => String::from_utf8(b).unwrap_or_default(),
                            _ => String::new(),
                        };
                        self.draft = Some(InspectorDraft::Text {
                            entity_id: eid,
                            component_id: Some(comp.id),
                            field_id: spec.field_id,
                            text: cur,
                        });
                        self.name_editing = true;
                        self.close_attach_browser();
                        return (true, prev_commit);
                    }
                    FieldValueKind::TriggerPulse if dec.sub_slot == COMP_FIELD_SUB_PRIMARY => {
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::U32(v) => v,
                            _ => 0,
                        };
                        return (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                value: PropValue::U32(cur.wrapping_add(1)),
                            }),
                        );
                    }
                    _ => {}
                }
                (false, None)
            }
            InspectorSection::DynamicShaderParam => {
                super::dynamic_param_scrub::handle_dynamic_tex_click(
                    eid,
                    dec,
                    frame,
                    pending,
                    held_ref,
                    self.read_only,
                )
            }
            InspectorSection::MeshMaterialSlot => {
                if self.read_only {
                    return (false, None);
                }
                let Some(comp) = frame
                    .scene
                    .entity_components(eid)
                    .nth(dec.comp_slot as usize)
                else {
                    return (false, None);
                };
                if !comp.attached || comp.kind != ComponentKind::MeshRenderer {
                    return (false, None);
                }
                let slot_idx = dec.field_idx as usize;
                match dec.sub_slot {
                    COMP_FIELD_SUB_PRIMARY => {
                        let Some(held) = held_ref else {
                            return (false, None);
                        };
                        let action = self.try_apply_held_ref_at_binding_with_pending(
                            binding, held, frame, pending,
                        );
                        (action.is_some(), action)
                    }
                    COMP_FIELD_SUB_CLEAR => {
                        if slot_idx >= alchemy_protocol::MAX_MESH_MATERIAL_SLOTS {
                            return (false, None);
                        }
                        let mut slots =
                            super::super::inspector_fields::mesh_material_slots::resolve_mesh_material_slots(
                                &frame.scene,
                                pending,
                                self.draft.as_ref(),
                                eid,
                                comp.id,
                            );
                        if slots.get(slot_idx).copied().unwrap_or(0) == 0 {
                            return (false, None);
                        }
                        slots[slot_idx] = 0;
                        let Some(value) =
                            super::super::inspector_fields::mesh_material_slots::encode_mesh_material_slots_value(
                                &slots,
                            )
                        else {
                            return (false, None);
                        };
                        (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS,
                                value,
                            }),
                        )
                    }
                    MESH_MATERIAL_SLOT_SUB_ADD => {
                        let mut slots =
                            super::super::inspector_fields::mesh_material_slots::resolve_mesh_material_slots(
                                &frame.scene,
                                pending,
                                self.draft.as_ref(),
                                eid,
                                comp.id,
                            );
                        let next_len = slots.len().max(1) + 1;
                        if next_len > alchemy_protocol::MAX_MESH_MATERIAL_SLOTS {
                            return (false, None);
                        }
                        slots.resize(next_len, 0);
                        let Some(value) =
                            super::super::inspector_fields::mesh_material_slots::encode_mesh_material_slots_value(
                                &slots,
                            )
                        else {
                            return (false, None);
                        };
                        (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS,
                                value,
                            }),
                        )
                    }
                    _ => (false, None),
                }
            }
            _ => (false, None),
        }
    }

    /// True when `binding` targets a `FieldValueKind::Utf8Text` or `FieldValueKind::AssetUri`
    /// primary control on the selected entity.
    pub(super) fn is_utf8_text_field_binding(&self, binding: u32, frame: &FrameViewPair) -> bool {
        let Some(eid) = self.selected_entity_id else {
            return false;
        };
        let Some(dec) = decode_inspector_binding(binding) else {
            return false;
        };
        if dec.section != InspectorSection::ComponentField || dec.sub_slot != COMP_FIELD_SUB_PRIMARY
        {
            return false;
        }
        let Some(comp) = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)
        else {
            return false;
        };
        let cspec = ComponentSpec::lookup(comp.kind);
        cspec
            .fields
            .get(dec.field_idx as usize)
            .is_some_and(|f| matches!(f.kind, FieldValueKind::Utf8Text | FieldValueKind::AssetUri))
    }
}
