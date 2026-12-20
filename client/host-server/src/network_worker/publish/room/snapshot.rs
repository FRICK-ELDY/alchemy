//! Snapshot roster construction and publish-gate catch-up synthesis (#359).

use crate::network_worker::{to_entity, Pose};
use alchemy_protocol::Entity;
use std::collections::{HashMap, HashSet};

/// Wire catch-up after publish gate: removes for ids last sent but no longer live,
/// plus full upserts of current poses. Updates `last_sent` to the live set.
pub fn catchup_after_publish_gate(
    last_sent: &mut HashMap<u32, Pose>,
    all_poses: &[(u32, Pose)],
    remove_ids: &mut Vec<u32>,
) -> Vec<Entity> {
    let live: HashSet<u32> = all_poses.iter().map(|(id, _)| *id).collect();
    let mut synthesized: Vec<u32> = last_sent
        .keys()
        .copied()
        .filter(|id| !live.contains(id) && !remove_ids.contains(id))
        .collect();
    synthesized.sort_unstable();
    remove_ids.extend(synthesized);
    let upserts: Vec<_> = all_poses
        .iter()
        .map(|(id, pose)| to_entity(*id, *pose))
        .collect();
    last_sent.clear();
    for &(id, pose) in all_poses {
        last_sent.insert(id, pose);
    }
    upserts
}

/// Full late-join roster for `…/snapshot` cache (#359).
///
/// Builds from `last_sent` (complete last-published map), not the Frame sample's
/// dirty-only `poses`. `removes` are excluded because `handle_frame` applies them to
/// `last_sent` only after the cache refresh + Room put.
pub(in crate::network_worker) fn snapshot_roster_from_last_sent(
    last_sent: &HashMap<u32, Pose>,
    removes: &[u32],
) -> Vec<Entity> {
    last_sent
        .iter()
        .filter(|(id, _)| !removes.contains(id))
        .map(|(&id, &pose)| to_entity(id, pose))
        .collect()
}

/// Gated / pre-publish warm of snapshot upserts (#359).
///
/// `last_sent` wins when non-empty. An empty map may be seeded only from a **full**
/// sample; dirty-authored subsets leave upserts empty so the queryable stays
/// "not ready" instead of advertising a partial roster.
pub(super) fn warm_snapshot_upserts(
    last_sent: &HashMap<u32, Pose>,
    poses: &[(u32, Pose)],
    dirty_authored: bool,
) -> Vec<Entity> {
    if !last_sent.is_empty() {
        snapshot_roster_from_last_sent(last_sent, &[])
    } else if dirty_authored {
        Vec::new()
    } else {
        poses
            .iter()
            .map(|(id, pose)| to_entity(*id, *pose))
            .collect()
    }
}
