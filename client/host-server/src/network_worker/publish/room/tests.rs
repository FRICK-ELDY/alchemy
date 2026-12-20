use super::snapshot::{snapshot_roster_from_last_sent, warm_snapshot_upserts};
use crate::network_worker::Pose;
use std::collections::HashMap;

fn pose_at_x(x: f64) -> Pose {
    Pose {
        x,
        ..Pose::default()
    }
}

/// #359: snapshot roster must keep the full last_sent map, not a dirty subset.
#[test]
fn snapshot_roster_keeps_full_last_sent_minus_removes() {
    let mut last_sent = HashMap::new();
    last_sent.insert(1, pose_at_x(1.0));
    last_sent.insert(2, pose_at_x(2.0));
    last_sent.insert(9, pose_at_x(9.0));
    // Dirty sample this tick would only carry ids 1 and 9 — roster must still be 3−1.
    let mut ids: Vec<u32> = snapshot_roster_from_last_sent(&last_sent, &[2])
        .iter()
        .map(|e| e.id)
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 9]);
    assert_eq!(
        snapshot_roster_from_last_sent(&last_sent, &[]).len(),
        3,
        "empty removes → full roster"
    );
    assert!(snapshot_roster_from_last_sent(&HashMap::new(), &[1]).is_empty());
}

/// #359: gated warm path must not seed snapshot from a dirty-only sample.
#[test]
fn gated_warm_upserts_skip_dirty_when_last_sent_empty() {
    let last_sent = HashMap::new();
    let poses = [(1, pose_at_x(1.0)), (9, pose_at_x(9.0))];
    assert!(
        warm_snapshot_upserts(&last_sent, &poses, true).is_empty(),
        "dirty + empty last_sent → not-ready, not a 2-entity snapshot"
    );
    assert_eq!(
        warm_snapshot_upserts(&last_sent, &poses, false).len(),
        2,
        "full sample may warm when last_sent is empty"
    );
    let mut last_sent = HashMap::new();
    last_sent.insert(1, pose_at_x(1.0));
    last_sent.insert(2, pose_at_x(2.0));
    last_sent.insert(3, pose_at_x(3.0));
    assert_eq!(
        warm_snapshot_upserts(&last_sent, &poses, true).len(),
        3,
        "non-empty last_sent wins over dirty sample"
    );
}
