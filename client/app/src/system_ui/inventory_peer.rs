//! XR → Desktop Inventory peer channel (x007f).
//!
//! Guarantees: selection / ids travel with the request so Desktop need not share
//! per-surface `inventory_selected` / `scene_selected`; Desktop publishes Drive
//! list + status via [`InventoryMirror`] for XR display.
//! Non-guarantees: HTTP / Zenoh (Desktop surface owns those); host spawn ack.

/// XR-authored Inventory op with the ids XR selected (Desktop executes).
#[derive(Clone, Debug)]
pub enum InventoryPeerRequest {
    /// Open Inventory chrome + sync scene list (no Drive HTTP).
    Open,
    /// Reload Drive nodes on Desktop; result lands in [`InventoryMirror`].
    Refresh,
    TakeOut {
        node_id: String,
        kind: String,
    },
    PutBack {
        entity_ids: Vec<u32>,
        /// XR Context Save wait token; echoed on [`InventoryMirror`] (x00ce).
        correlation: Option<u64>,
    },
    Despawn {
        entity_id: u32,
    },
    /// Room → Session Save Changes (x00b7); Desktop puts `EditSave`.
    RoomSaveChanges,
    /// Spatial VCS: promote owner Prefab node to VcsRepo (s-1105).
    VcsPromote {
        node_id: String,
    },
    /// Spatial VCS: local commit into isolated `(operator_id, account_sub)` store (s-1105).
    VcsCommit {
        node_id: String,
        repo_id: String,
        branch: String,
        message: String,
    },
    /// Spatial VCS: push local branch to `assets-server` (s-1105).
    VcsPush {
        repo_id: String,
        branch: String,
    },
}

/// Desktop → XR snapshot of Drive rows + status (scene meshes stay on SharedState).
#[derive(Clone, Debug, Default)]
pub struct InventoryMirror {
    pub revision: u64,
    pub nodes: Vec<(String, String, String)>,
    pub status: String,
    /// Promoted `node_id -> repo_id` mapping mirrored Desktop → XR (s-1105).
    pub vcs_repos: std::collections::BTreeMap<String, String>,
    /// Spatial VCS status / error readout mirrored Desktop → XR (s-1105).
    pub vcs_status: String,
    /// Set on put_back publish (`Some(ok)`); cleared/ignored on other inventory publishes.
    pub last_put_back_ok: Option<bool>,
    /// Echo of peer/Context Save correlation; `None` for Dash-local put_back.
    pub last_put_back_correlation: Option<u64>,
}

/// Re-resolve Drive selection by `node_id` after list replace (not by stale index).
pub fn rematch_inventory_selection(
    nodes: &[(String, String, String)],
    prev_node_id: Option<&str>,
) -> Option<usize> {
    let id = prev_node_id?;
    nodes.iter().position(|(nid, _, _)| nid == id)
}

/// Re-resolve scene multi-select by entity id after Manifest refresh.
pub fn rematch_scene_selection(meshes: &[(u32, String)], entity_ids: &[u32]) -> Vec<usize> {
    entity_ids
        .iter()
        .filter_map(|eid| meshes.iter().position(|(id, _)| id == eid))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rematch_inventory_keeps_node_id_across_reorder() {
        let prev = Some("b");
        let nodes = vec![
            ("a".into(), "blob".into(), "A".into()),
            ("b".into(), "prefab".into(), "B".into()),
        ];
        assert_eq!(rematch_inventory_selection(&nodes, prev), Some(1));
        let reordered = vec![
            ("b".into(), "prefab".into(), "B".into()),
            ("a".into(), "blob".into(), "A".into()),
        ];
        assert_eq!(rematch_inventory_selection(&reordered, prev), Some(0));
    }

    #[test]
    fn rematch_inventory_clears_missing_node() {
        let nodes = vec![("a".into(), "blob".into(), "A".into())];
        assert_eq!(rematch_inventory_selection(&nodes, Some("gone")), None);
    }

    #[test]
    fn rematch_scene_keeps_entity_ids() {
        let meshes = vec![(10, "aa".into()), (20, "bb".into()), (30, "cc".into())];
        assert_eq!(rematch_scene_selection(&meshes, &[20, 10]), vec![1, 0]);
        assert_eq!(rematch_scene_selection(&meshes, &[99, 30]), vec![2]);
    }
}
