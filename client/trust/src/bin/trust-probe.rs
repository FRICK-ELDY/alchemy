//! x0070 / x0087 headless trust consumer — same gates as GUI client.
//!
//! Guarantees (hermetic): login → Room Token → Accept host Manifest → adversarial
//! fake-seal / wrong-key Discard leaves [`alchemy_client_trust::TrustWatermarks`] unchanged.
//! Guarantees (WAN mode via `TRUST_PROBE_MODE=wan`, x0087 / x0108 / x0113): real host-server
//! Manifest Accept + Frame open; no client cert fails; guest sim put does not reach a
//! peer guest; **guest `frame/cell/*` put does not reach a peer**; **guest does not
//! receive `sim_state`** (`guest-sub-sim` / `guest-egress-sim` omit the key — ACL-like
//! `declare_subscriber` Err **or** declare Ok + host-put non-delivery); **host
//! `frame/lod/*` put reaches guest**; **guest `frame/lod/*` put does not reach a peer**;
//! **guest `EditProposal` on `…/edit` reaches a host subscriber**; **guest-injected fake
//! `EditCommit` is delivered on `…/edit` but discarded by the same open→decode→
//! `host_pub`→`verify_edit_commit` sequence as GUI `bus/edit.rs` (tip watermark
//! unchanged)**; **s-942 `…/edit_log` incremental catchup converges after a dropped
//! `EditCommit` without `…/snapshot` (verifying `verify_edit_commit` + `op_chain_hash`
//! folding) while guest `…/edit_log` put ingress stays denied**; **x014d `…/audio/{sub}`
//! relays guest↔guest and host↔guest**;
//! old `room_key_epoch` AEAD Discard (local); wildcard other-room
//! ciphertext unreadable with own `room_key`.
//! Non-guarantees: GUI leave / SharedState / snapshot gap resync; valid old-seal JWT
//! matrix (unit); L7 room isolation;
//! `put.wait` / `declare_subscriber.wait` returning Err on ACL drop (Zenoh may return Ok).

#[path = "trust-probe/auth.rs"]
mod auth;
#[path = "trust-probe/hermetic.rs"]
mod hermetic;
#[path = "trust-probe/wan.rs"]
mod wan;
#[path = "trust-probe/wan_acl.rs"]
mod wan_acl;
#[path = "trust-probe/wan_edit_audio.rs"]
mod wan_edit_audio;
#[path = "trust-probe/wan_edit_log.rs"]
mod wan_edit_log;

use std::env;

use anyhow::Result;

pub(crate) const DEFAULT_AUTH_URL: &str = "http://127.0.0.1:4102";
pub(crate) const DEFAULT_WORLD_URL: &str = "http://127.0.0.1:4103";
pub(crate) const DEFAULT_ZENOH_CONNECT: &str = "tcp/127.0.0.1:7547";
pub(crate) const DEFAULT_ROOM_ID: &str = "local";
pub(crate) const DEFAULT_AUTH_USER: &str = "alice";
pub(crate) const DEFAULT_AUTH_PASSWORD: &str = "Password1";
pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 45;

pub(crate) fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    match env_or("TRUST_PROBE_MODE", "hermetic").as_str() {
        "wan" => wan::run_wan(),
        _ => hermetic::run_hermetic(),
    }
}
