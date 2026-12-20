//! SceneManifest subscriber + cold-join GET (x0026 seal + x0025 attestation, x0027 classification).
//!
//! Guarantees:
//! - Manifest `world_seal` + `host_attestation` verified via world JWKS before adopting `host_pub`
//! - `(host_generation, revision)` monotonic gate; regression → discard (x003a)
//! - Verify / decode / limits / AEAD failure → discard and keep joined; leave only on explicit
//!   Leave (x0038)
//! - PROTOCOL_PIN mismatch rejects apply (x0023 / x0038 discard)
//! - Entries drive mesh blake3 / Grab flags / box half-extents (x0027); **distinct** mesh blake3s
//!   are sent to the remount channel **before** snapshot GET (x003c / x007d / #354); new hexes
//!   re-send, already-sent hexes skip; `last_sent_blake3s` advances only after a successful
//!   remount `try_send` per hex
//! - Accepted `world_seal` is stored for PlaceRead (x006c)
//! - Cold join: after subscribe, one `…/manifest` GET (#306) so `host_pub` does not wait on
//!   JoinAssist / 5s republish. Zenoh's 10s `queries_default_timeout` is **not** used — GET is
//!   capped at `MANIFEST_GET_TIMEOUT` (≤500ms) before put fallback; Accept also stops replies.
//!   Follow-on snapshot get uses the same short timeout so cold-join stays bounded.
//! - Vacant EntityPose TRS seed from Manifest only while Frame/snapshot pose authority is absent
//!   (`last_frame_tick` is `None`), **or** on the Accept that advances `host_generation`
//!   (`force_vacant_trs_seed`) so Intent RTT inside `reset_for_host_generation` cannot let a
//!   racing Frame suppress author-TRS bootstrap. After ordinary pose authority, Vacant entries
//!   stay empty so AOI-pruned entities do not resurrect at author TRS on Manifest republish (#356).
//!   Occupied entries still take tint only (x002c).
//!
//! Non-guarantees: assets download / GPU upload (see `api::assets_fetch` / `SceneGpu::apply_world_mesh_state`);
//! reliable delivery of Manifest puts alone; remount channel Full eventually recovers on a later put
//! (unsent hexes retry because they were not inserted into `last_sent_blake3s`);
//! GET success while host credential-gated or queryable not yet declared; GET retries;
//! zero-block put drain (GET/snapshot still run serially for ≤ timeout before the recv loop);
//! mid-session Vacant seed for brand-new scene ids (live pose arrives via Frame / Interest snapshot).

mod apply;
mod subscriber;
#[cfg(test)]
mod tests;

pub(crate) use subscriber::spawn_manifest_subscriber;
