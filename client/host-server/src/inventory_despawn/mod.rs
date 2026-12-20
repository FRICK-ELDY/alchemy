//! Inventory scene despawn control plane (x007b / x0081 / x0098 / #305).
//!
//! Guarantees: Zenoh `…/inventory/despawn` is **Room AEAD**; session Ed25519 + SessionTable
//! Dual auth (**`role=host` ∧ `sub` == host Token sub** **or** **`sub` == `owner_sub`**);
//! **overlay-sourced** ids use host Token + PoP + packed CAS `DELETE …/overlay/entries/:id`
//! then physics install + reseal; **canonical-sourced** ids are physics-hidden only until
//! explicit Save (`pending_despawns`) — shared composed / ManifestSeal are not mutated live.
//! Order: evaluate → rate → commit seq → live-despawn preflight → (overlay DELETE |
//! canonical Ready). Preflight (x0110) rejects before overlay HTTP / XPBD when
//! [`crate::live_edit::LiveEditLedger::note_live_despawn`] would return `Failed`.
//!
//! Non-guarantees: Invite / arbitrary-guest ACL; put-back coupling; Intent path;
//! **HTTP failure after `control_seq` commit** (seq stays advanced); evaluate→rate→commit
//! のあいだの host→guest 降格で rate のみ消費；`owner_sub` 未取得時の owner 経路;
//! overlay DELETE 成功後に shared install が stale で entity が共有面に残る場合、HostLoop は
//! reject（edit 経路）した上で world 正本を非同期に再取得して収束させる（P2-6）:
//! `DespawnPrepare::Resync` を受けた物理スレッドが、共有ビュー（世代ガード付き）・
//! Scene Store（`LiveEditLedger`）・XPBD を正本に揃えて reseal する。再取得できないとき
//! （HTTP 失敗・キュー満杯）は、共有ビューが既に行を持たなければ共有ビューを正本として同経路で
//! 収束し、行を持つなら overlay 印を保ったまま諦める（印を外すと次の despawn が CanonicalHide
//! に誤誘導され Save が壊れる）。打ち切りは HostLoop と共有する
//! [`host_server::metrics::OverlayResyncTracker`] に未収束 id として残り、後続の成功
//! install（共有ビュー更新）で物理スレッドが突き合わせて収束／解消する（P2-4）。
//! **打ち切り〜後続 install までのあいだ** world と ManifestSeal(shared) のずれは残りうる。
//! 収束の保証は「再取得できた正本の世代」または「後続 install が共有ビューを進めた世代」に
//! 対してのみ。再取得〜適用のあいだに別 install が進んだ場合は再取得を繰り返し（最大
//! `MAX_RESYNC_ROUNDS` 回）、尽きたら上記の諦め＋追跡。
//!
//! ## Submodules
//!
//! - `apply`: `DespawnPrepare`, `ReadyDespawn`, `DespawnInbox`, and physics-thread `apply_ready_despawn`
//! - `prepare`: `DespawnPrepareError`, `DespawnIntent`, and `prepare_despawn`
//! - `listener`: Zenoh subscriber, AEAD open, session Dual auth, rate gate, and dispatch
//! - `resync`: lost-race world re-fetch worker, generation-guarded convergence, and reconcile

mod apply;
mod listener;
mod prepare;
mod resync;

#[cfg(test)]
mod tests;

pub use apply::{apply_ready_despawn, DespawnInbox, DespawnPrepare, ReadyDespawn};
pub use listener::despawn_listener;
pub use prepare::{prepare_despawn, DespawnPrepareError};
#[cfg(test)]
pub use resync::MAX_RESYNC_ROUNDS;
pub use resync::{
    abandon_overlay_resync, apply_overlay_resync, enqueue_overlay_despawn_resync,
    next_resync_round, reconcile_abandoned_overlay_resync, ResyncOutcome,
};
