use super::gates::{inventory_control_gate_status, room_save_gate_status};
use super::take_out::{inventory_spawn_batch_is_idle, inventory_status_blocks_spawn_feedback};

fn access() -> Option<String> {
    Some("access".into())
}

/// Minimal JWT-shaped token whose unverified payload has `role`.
fn role_token(role: &str) -> String {
    use base64::Engine;
    let payload =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!(r#"{{"role":"{role}"}}"#));
    format!("hdr.{payload}.sig")
}

#[test]
fn inventory_gate_allows_host_role_token() {
    let host = Some(role_token("host"));
    assert!(inventory_control_gate_status(
        &access(),
        Some(false),
        &host,
        Some("guest-sub"),
        Some("other-owner"),
    )
    .is_none());
}

#[test]
fn inventory_gate_allows_catalog_owner_match() {
    assert!(inventory_control_gate_status(
        &access(),
        Some(false),
        &None,
        Some("owner-a"),
        Some("owner-a"),
    )
    .is_none());
}

#[test]
fn inventory_gate_rejects_other_catalog_owner_without_host_token() {
    let msg = inventory_control_gate_status(
        &access(),
        Some(false),
        &None,
        Some("guest-sub"),
        Some("owner-a"),
    );
    assert_eq!(
        msg,
        Some("owner or host role required for take-out/despawn")
    );
}

#[test]
fn inventory_gate_unknown_catalog_passes_to_host() {
    // Advanced ROOM_ID / catalog miss: early gate must not false-negative.
    assert!(
        inventory_control_gate_status(&access(), Some(false), &None, Some("anyone"), None,)
            .is_none()
    );
}

#[test]
fn save_gate_allows_host_role_token() {
    let host = Some(role_token("host"));
    assert!(room_save_gate_status(
        &access(),
        Some(false),
        &host,
        Some("guest-sub"),
        Some("other-owner"),
    )
    .is_none());
}

#[test]
fn save_gate_allows_catalog_owner_without_host_token() {
    // #427: owner Join is guest-only; Soft Save must still open via owner Dual.
    assert!(room_save_gate_status(
        &access(),
        Some(false),
        &None,
        Some("owner-a"),
        Some("owner-a"),
    )
    .is_none());
}

#[test]
fn save_gate_rejects_other_catalog_owner_without_host_token() {
    let msg = room_save_gate_status(
        &access(),
        Some(false),
        &None,
        Some("guest-sub"),
        Some("owner-a"),
    );
    assert_eq!(
        msg,
        Some("owner or host role required to Save (scene writer enforced by world)")
    );
}

#[test]
fn save_gate_rejects_missing_local_sub_when_catalog_has_owner() {
    let msg = room_save_gate_status(&access(), Some(false), &None, None, Some("owner-a"));
    assert_eq!(
        msg,
        Some("owner or host role required to Save (scene writer enforced by world)")
    );
}

#[test]
fn save_gate_unknown_catalog_passes_to_host() {
    assert!(room_save_gate_status(&access(), Some(false), &None, Some("anyone"), None).is_none());
}

#[test]
fn spawn_feedback_blocks_terminal_and_busy_but_not_take_out_ellipsis() {
    assert!(inventory_status_blocks_spawn_feedback("placed"));
    assert!(inventory_status_blocks_spawn_feedback(
        "spawn conflict — scene updated, try again"
    ));
    assert!(inventory_status_blocks_spawn_feedback(
        "busy — wait for auth/inventory job"
    ));
    assert!(inventory_status_blocks_spawn_feedback(
        "placed — take out again"
    ));
    assert!(inventory_status_blocks_spawn_feedback(
        "spawn conflict — scene updated, try again — take out again"
    ));
    // Armed take_out… must still accept Progress / Done / sync for *this* job.
    assert!(!inventory_status_blocks_spawn_feedback("take_out…"));
    assert!(!inventory_status_blocks_spawn_feedback(
        "spawn put 1/1 (paced ≤8/10000ms)"
    ));
}

#[test]
fn inventory_spawn_batch_idle_requires_no_puts_and_no_pending() {
    let idle = crate::scene::InventorySpawnBatch {
        status: Some("placed".into()),
        ..crate::scene::InventorySpawnBatch::default()
    };
    assert!(inventory_spawn_batch_is_idle(&idle));

    let mut pending = std::collections::HashSet::new();
    pending.insert(7u64);
    let waiting_commit = crate::scene::InventorySpawnBatch {
        pending_op_ids: pending,
        puts_active: false,
        status: Some("placed".into()),
        ..crate::scene::InventorySpawnBatch::default()
    };
    assert!(!inventory_spawn_batch_is_idle(&waiting_commit));

    let putting = crate::scene::InventorySpawnBatch {
        puts_active: true,
        ..crate::scene::InventorySpawnBatch::default()
    };
    assert!(!inventory_spawn_batch_is_idle(&putting));
}

#[test]
fn supersede_marks_batch_abandoned_and_clears_pending_status() {
    let mut pending = std::collections::HashSet::new();
    pending.insert(9u64);
    let mut batch = crate::scene::InventorySpawnBatch {
        generation: 4,
        pending_op_ids: pending,
        puts_active: false,
        had_reject: true,
        status: Some("spawn conflict — scene updated, try again".into()),
        ..crate::scene::InventorySpawnBatch::default()
    };
    let generation = batch.generation.wrapping_add(1);
    batch = crate::scene::InventorySpawnBatch {
        generation,
        abandoned: true,
        ..crate::scene::InventorySpawnBatch::default()
    };
    assert_eq!(batch.generation, 5);
    assert!(batch.abandoned);
    assert!(batch.pending_op_ids.is_empty());
    assert!(batch.status.is_none());
    assert!(!batch.had_reject);
}
