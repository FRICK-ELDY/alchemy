//! Desktop Inventory / put-back / take-out / Room Save flows (x006e / x007f / x0098 / x00b7 / #355 / #430).
//!
//! Guarantees: XR peer requests map onto the same Desktop `UiAction` paths; soft UI gates
//! fail closed on missing access / Intent session; every terminal put-back publishes
//! `Some(ok)` to the inventory mirror; take-out spawn puts are paced to the host
//! `SpawnRate` on the auth worker; put `op_id`s register as pending until `EditCommit`
//! updates Inventory status; Manifest-driven scene mesh rows refresh on the Inventory tab;
//! a Take out click that is busy or armed is not silently overwritten by a prior batch's
//! leftover `placed` / reject (`#430`).
//! Non-guarantee: soft gates are UX only — the compute host / world stay the authority
//! (unknown catalog owner passes through to the host Dual check).

mod gates;
mod put_back;
mod room_ops;
mod spawn_worker;
mod take_out;
#[cfg(test)]
mod tests;
mod vcs_ops;

pub(super) use gates::{
    apply_inventory_peer_request, inventory_open, inventory_refresh,
    shared_has_host_inventory_token, sync_room_save_ui,
};
pub(super) use put_back::{
    inventory_put_back, run_put_back_for_entities_result, run_put_back_subtree_prefab_result,
};
pub(super) use room_ops::{inventory_despawn, room_save_changes};
pub(super) use take_out::{apply_inventory_job_outcome, inventory_take_out};
pub(super) use vcs_ops::{inventory_vcs_commit, inventory_vcs_promote, inventory_vcs_push};
