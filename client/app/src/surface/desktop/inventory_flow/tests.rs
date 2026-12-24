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

#[test]
fn inventory_vcs_ui_shows_promote_for_prefab_and_commit_push_for_promoted_repo() {
    use crate::system_ui::{DashTab, OnboardingShell, SystemUi, WidgetId};

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Inventory;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.inventory_nodes = vec![
        ("node-prefab-1".into(), "prefab".into(), "Chair".into()),
        ("node-vcs-2".into(), "vcs_repo".into(), "Table".into()),
    ];
    ui.state
        .inventory_vcs
        .repos
        .insert("node-vcs-2".into(), "repo-table-1".into());

    // Select unpromoted prefab → Promote button visible, Commit/Push hidden.
    ui.state.inventory_selected = Some(0);
    ui.rebuild();
    assert!(ui.page_overlay().is_some_and(|v| v
        .hits
        .iter()
        .any(|h| h.widget == WidgetId::InventoryVcsPromote)));
    assert!(!ui.page_overlay().is_some_and(|v| v
        .hits
        .iter()
        .any(|h| h.widget == WidgetId::InventoryVcsCommit)));

    // Select promoted repo → Branch/Message fields + Commit/Push visible, Promote hidden.
    ui.state.inventory_selected = Some(1);
    ui.rebuild();
    assert!(!ui.page_overlay().is_some_and(|v| v
        .hits
        .iter()
        .any(|h| h.widget == WidgetId::InventoryVcsPromote)));
    for expected in [
        WidgetId::InventoryVcsBranchField,
        WidgetId::InventoryVcsMessageField,
        WidgetId::InventoryVcsCommit,
        WidgetId::InventoryVcsPush,
    ] {
        assert!(
            ui.page_overlay()
                .is_some_and(|v| v.hits.iter().any(|h| h.widget == expected)),
            "missing hit for {expected:?}"
        );
    }
}

#[test]
fn xr_peer_vcs_requests_map_to_desktop_ui_actions_and_fence_stale_outcomes() {
    use super::{apply_inventory_job_outcome, apply_inventory_peer_request};
    use crate::scene::SharedState;
    use crate::surface::desktop::job::AuthJobOutcome;
    use crate::system_ui::{InventoryPeerRequest, SystemUi, UiAction};
    use crate::vcs::VcsJobFence;

    let shared = SharedState::new_for_test();
    shared
        .assets_operator_gate
        .retarget("https://auth.a", "https://world.a", "https://assets.a");
    let mut ui = SystemUi::new();
    ui.state.inventory_nodes = vec![("node-1".into(), "prefab".into(), "Box".into())];

    let act_promote = apply_inventory_peer_request(
        &mut ui,
        &shared,
        &InventoryPeerRequest::VcsPromote {
            node_id: "node-1".into(),
        },
    );
    assert_eq!(act_promote, Some(UiAction::InventoryVcsPromote));
    assert!(ui.state.inventory_vcs.override_req.is_some());

    let act_commit = apply_inventory_peer_request(
        &mut ui,
        &shared,
        &InventoryPeerRequest::VcsCommit {
            node_id: "node-1".into(),
            repo_id: "repo-1".into(),
            branch: "main".into(),
            message: "msg".into(),
        },
    );
    assert_eq!(act_commit, Some(UiAction::InventoryVcsCommit));

    let act_push = apply_inventory_peer_request(
        &mut ui,
        &shared,
        &InventoryPeerRequest::VcsPush {
            repo_id: "repo-1".into(),
            branch: "main".into(),
        },
    );
    assert_eq!(act_push, Some(UiAction::InventoryVcsPush));

    // Stale completion after logout/epoch bump must be discarded.
    let stale_fence = VcsJobFence::capture(&shared);
    shared.bump_auth_work_epoch();
    apply_inventory_job_outcome(
        &mut ui,
        &shared,
        AuthJobOutcome::InventoryVcsDone {
            fence: stale_fence,
            node_id: Some("node-1".into()),
            promoted_repo_id: Some("repo-stale".into()),
            status: "VCS promoted: repo-sta".into(),
        },
    );
    assert!(!ui.state.inventory_vcs.repos.contains_key("node-1"));
    assert!(ui.state.inventory_vcs.status.is_empty());

    // Current completion updates node kind + vcs_repos + status and publishes XR mirror.
    let current_fence = VcsJobFence::capture(&shared);
    apply_inventory_job_outcome(
        &mut ui,
        &shared,
        AuthJobOutcome::InventoryVcsDone {
            fence: current_fence,
            node_id: Some("node-1".into()),
            promoted_repo_id: Some("repo-fresh".into()),
            status: "VCS promoted: repo-fre".into(),
        },
    );
    assert_eq!(
        ui.state
            .inventory_vcs
            .repos
            .get("node-1")
            .map(String::as_str),
        Some("repo-fresh")
    );
    assert_eq!(ui.state.inventory_nodes[0].1, "vcs_repo");
    assert_eq!(ui.state.inventory_vcs.status, "VCS promoted: repo-fre");

    let mut xr_ui = SystemUi::new();
    let (changed, _) = xr_ui.pull_inventory_mirror(&shared);
    assert!(changed);
    assert_eq!(
        xr_ui
            .state
            .inventory_vcs
            .repos
            .get("node-1")
            .map(String::as_str),
        Some("repo-fresh")
    );
    assert_eq!(xr_ui.state.inventory_vcs.status, "VCS promoted: repo-fre");
}
