//! Inventory take-out / put-back / despawn client helpers (x006d / x006e / x007b / x007f / x0081 / x0098 / x00b2 / x00b5).
//!
//! Guarantees: Drive list / take_out / put_back over assets HTTP; spawn/despawn put on
//! Zenoh `…/edit` as session-signed `EditProposal` (Room AEAD · x00b2); no Drive node_id
//! on the wire to host. Owner may use guest Room Token + Intent bind; host Dual-auth
//! accepts `owner_sub` or host-role (x0098). Put-back is Bearer→assets only (no Zenoh);
//! Despawn removes the room entity via host. Prefab take_out expands children (x007f);
//! client `session.put`s each blake3 sequentially with the take_out SpawnTicket (x00b5).
//! Desktop paces puts under host `SharedControlRate` (8/10s across edit + legacy inventory)
//! on an auth/inventory worker (not the UI loop); status reports `spawn put N/M`
//! (Zenoh success ≠ host accept).
//! Non-guarantees: atomic multi-spawn rollback; XR-direct HTTP/Zenoh; put-back+despawn TX.

mod blobs;
mod drive;
mod subtree_v2;
#[cfg(test)]
mod tests;

pub use blobs::{issue_spawn_ticket, upload_blob, BlobUploadError, SpawnTicketError};
pub use drive::{
    list_drive_nodes, publish_edit_proposal, put_back_auto_name, put_back_children_for_entities,
    put_back_prefab_children, put_back_subtree_prefab, put_back_subtree_prefab_checked,
    room_token_role_unverified, take_out_node, TakeOutResult,
};
pub use subtree_v2::{subtree_prefab_from_v2_json, subtree_prefab_to_v2_payload_json};

#[cfg(test)]
pub use drive::{DriveNodeDto, TakeOutBlob};
