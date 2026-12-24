//! Inventory Spatial VCS UI state (`s-1105`).
//!
//! Guarantees: holds promoted `node_id -> repo_id` mapping, branch/message form inputs,
//! secret-free status readout, and one-shot XR peer request override; `clear()` resets
//! all fields on sign-out or operator switch.
//! Non-guarantees: local VCS store persistence or HTTP/Zenoh I/O.

use std::collections::BTreeMap;

/// Inventory detail Spatial VCS UI state nested inside [`super::DashState`] (`s-1105`).
#[derive(Clone, Debug)]
pub struct InventoryVcsState {
    /// Promoted Spatial VCS `repo_id` per Drive `node_id`.
    pub repos: BTreeMap<String, String>,
    /// Target branch input (default `"main"`).
    pub branch: String,
    /// Commit message input.
    pub message: String,
    /// Status / error readout (never contains JWTs).
    pub status: String,
    /// One-shot XR peer VCS request payload; consumed at Desktop handler entry.
    pub override_req: Option<crate::system_ui::InventoryPeerRequest>,
}

impl Default for InventoryVcsState {
    fn default() -> Self {
        Self {
            repos: BTreeMap::new(),
            branch: "main".into(),
            message: String::new(),
            status: String::new(),
            override_req: None,
        }
    }
}

impl InventoryVcsState {
    /// Clear all operator-scoped VCS state on sign-out or operator switch.
    pub fn clear(&mut self) {
        self.repos.clear();
        self.branch = "main".into();
        self.message.clear();
        self.status.clear();
        self.override_req = None;
    }
}
