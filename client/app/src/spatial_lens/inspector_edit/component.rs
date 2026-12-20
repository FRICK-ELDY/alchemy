//! Component lifecycle and component field `…/edit` publishers (S6 / S13).
//!
//! Guarantees: rejects zero IDs and non-component field IDs fail-closed, records Undo steps for
//! attach/detach, and tracks `PendingEditOp::SetComponentField` with rollback on send error.
//! Non-guarantees: node-level field or lifecycle publishing (see `node_fields` / `node_lifecycle`).

use alchemy_client_core::pending_edits::PendingEditOp;
use alchemy_shared_sim::{ComponentKind, PropValue};
use anyhow::{anyhow, Result};

use super::signing::{publish_signed_edit_with_pending, validate_and_encode_client_field};
use crate::scene::SharedState;

/// Sign + put `EditAttachComponent` on `…/edit` and record Undo step (S6 / S13).
pub fn publish_attach_component(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    component_id: u64,
    kind: ComponentKind,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    let op_id =
        publish_signed_edit_with_pending(shared, zenoh, None, |intent, room_id, base_rev| {
            intent.sign_edit_attach_component(
                room_id,
                base_rev,
                entity_id,
                component_id,
                u32::from(kind.as_u16()),
            )
        })?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_attach_component(entity_id, component_id, kind);
    }
    Ok(op_id)
}

/// Sign + put `EditDetachComponent` on `…/edit` and record Undo snapshot (S6 / S13).
pub fn publish_detach_component(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    component_id: u64,
) -> Result<u64> {
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    let prior = shared
        .scene_store
        .load()
        .component(component_id)
        .map(|rec| {
            let mut props = rec.properties();
            props.sort_by_key(|(k, _)| *k);
            (rec.owner, rec.kind, rec.enabled, props)
        });
    let op_id =
        publish_signed_edit_with_pending(shared, zenoh, None, |intent, room_id, base_rev| {
            intent.sign_edit_detach_component(room_id, base_rev, component_id)
        })?;
    if let Some((owner, kind, enabled, props)) = prior {
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_detach_component(owner, component_id, kind, enabled, props);
        }
    }
    Ok(op_id)
}

/// Sign + put `EditSetComponentEnabled` on `…/edit` (S6).
pub fn publish_set_component_enabled(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    component_id: u64,
    enabled: bool,
) -> Result<u64> {
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    publish_signed_edit_with_pending(shared, zenoh, None, |intent, room_id, base_rev| {
        intent.sign_edit_set_component_enabled(room_id, base_rev, component_id, enabled)
    })
}

/// Sign + put component-level `EditSetField` (`component_id > 0`) on `…/edit` and record
/// [`PendingEditOp::SetComponentField`] (S6).
pub fn publish_set_component_field(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    component_id: u64,
    field_id: u32,
    value: PropValue,
    expected_value_hash: Vec<u8>,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    let is_component_field = alchemy_shared_sim::ALL_COMPONENT_SPECS
        .iter()
        .any(|spec| spec.field(field_id).is_some());
    if !is_component_field {
        return Err(anyhow!("field_id {field_id} is not a component field"));
    }
    let bytes = validate_and_encode_client_field(field_id, &value, &expected_value_hash)?;
    publish_signed_edit_with_pending(
        shared,
        zenoh,
        Some(PendingEditOp::SetComponentField {
            entity_id,
            component_id,
            field_id,
            value,
        }),
        |intent, room_id, base_rev| {
            intent.sign_edit_set_component_field(
                room_id,
                base_rev,
                entity_id,
                component_id,
                field_id,
                bytes,
                expected_value_hash,
            )
        },
    )
}
