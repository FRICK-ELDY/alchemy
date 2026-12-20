//! Inventory take-out spawn control plane (x006d / x0081 / x0098 / x00b5 / #305).
//!
//! Guarantees: Zenoh `…/inventory/spawn` is **Room AEAD** (`AeadKind::InventorySpawn`);
//! after open, session Ed25519 + SessionTable Dual auth (**`role=host` ∧ `sub` == host Token
//! sub** **or** **`sub` == `owner_sub`** from shared scene); world HTTP append uses **host**
//! Token, PoP, SpawnTicket, and **packed scene revision CAS** against **`…/overlay/entries`**
//! (session_overlay — dormant で破棄; canonical は明示 Save). Physics installs the composed
//! scene + reseal (ManifestSeal と一致). Tip/Commit for `…/edit` deferred until physics-ok.
//! Order: evaluate → rate → commit seq → overlay CAS → Ready (unbound / non-owner guest
//! cannot burn shared rate).
//!
//! Non-guarantees: Invite / arbitrary-guest ACL; put-back; Intent path;
//! distributed TX / **HTTP failure after `control_seq` commit** (seq stays advanced);
//! evaluate→rate→commit のあいだに host→guest 降格が挟まると **rate だけ消費して commit 失敗**
//! しうる；`owner_sub` 未取得時の owner 経路; XPBD / inbox 失敗後の overlay 補償 DELETE の完了保証
//! （best-effort；DELETE 後も shared に entity が残れば `is_overlay` を保持し後続 despawn で
//! 再 DELETE 可能だが、再 GET／強制同期の自動回復はしない；補償キュー満杯時はジョブ破棄）.
//!
//! ## Submodules
//!
//! - `apply`: physics-thread `SpawnInbox`, `ReadySpawn`, and `apply_ready_spawn`
//! - `compensate`: best-effort overlay DELETE compensation worker and stale-spawn follow-up
//! - `listener`: Zenoh subscriber, AEAD open, session Dual auth, rate gate, and overlay CAS append

mod apply;
mod compensate;
mod listener;

#[cfg(test)]
mod tests;

pub use apply::{apply_ready_spawn, ReadySpawn, SpawnInbox};
#[cfg(test)]
pub use compensate::should_clear_overlay_after_compensate;
pub use compensate::{
    compensate_overlay_spawn_delete, enqueue_compensate_overlay_spawn_delete, stale_spawn_followup,
    StaleSpawnFollowup,
};
pub use listener::spawn_listener;
