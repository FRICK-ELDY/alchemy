use crate::wire_aead;

use super::segments::{format_cell_id_segment, room_prefix, validate_audio_sender_sub};

/// Fixture `wire_cap` for unit tests / `ROOM_ID=local` key constants (x004e).
///
/// Real rooms get a random cap from world-server; this value is **not** a WAN secret.
pub const LOCAL_WIRE_CAP: &str = "localdevwirecap00000001";

/// Fixture Room AEAD key for debug Token bypass / unit tests only (x0069). **Not for WAN.**
pub const LOCAL_ROOM_KEY: [u8; wire_aead::ROOM_KEY_LEN] = *b"alchemy-local-room-key-x0069!!!!";

/// Default Zenoh key for local room frames (high-frequency pose delta).
pub const FRAME_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/frame";

/// Local origin cell frame key `…/frame/cell/0_0_0` (x00be; x00c0 publishes per dirty cell).
pub const FRAME_CELL_KEY_LOCAL_ORIGIN: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/frame/cell/0_0_0";

/// Fine→LodCell stride for Avatar sync LOD (x00c7). `LodCell ≈ CELL_SIZE_M * stride` metres.
pub const LOD_CELL_STRIDE: i32 = 3;

/// Local origin lod frame key `…/frame/lod/0_0_0` (x00c7 mid-band sync LOD).
pub const FRAME_LOD_KEY_LOCAL_ORIGIN: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/frame/lod/0_0_0";

/// Default Zenoh key for local room inputs.
pub const INPUT_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/input";

/// Default Zenoh key for local Inspector POS volatile scrub (x012a).
pub const SCRUB_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/scrub";

/// Default Zenoh key for local Room-scoped visual overrides (s-1205).
pub const VISUAL_OVERRIDES_KEY_LOCAL: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/visual_overrides";

/// Default Zenoh key for local slot-0 grab correction (s-1205).
pub const GRAB_CORRECT_KEY_LOCAL_SLOT0: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/grab_correct/0";

/// Default Zenoh key for local room scene manifest (low-frequency blob refs).
pub const MANIFEST_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/manifest";

/// Default Zenoh key for local host control (Slice E stub: shutdown).
pub const HOST_CONTROL_KEY_LOCAL: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/host_control";

/// Default Zenoh key for local inventory spawn (x006d).
pub const INVENTORY_SPAWN_KEY_LOCAL: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/inventory/spawn";

/// Default Zenoh key for local inventory despawn (x007b).
pub const INVENTORY_DESPAWN_KEY_LOCAL: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/inventory/despawn";

/// Default Zenoh key for local room presence (low-frequency sub→entity; x0015).
pub const PRESENCE_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/presence";

/// Default Zenoh key for local room snapshot queryable (x0023).
pub const SNAPSHOT_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/snapshot";

/// Default Zenoh key for local planned-handover sim_state queryable (x00b0).
pub const SIM_STATE_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/sim_state";

/// Default Zenoh key for local edit lane (x00b2; proposal + commit share the key).
pub const EDIT_KEY_LOCAL: &str = "alchemy/dev/room/local/localdevwirecap00000001/edit";

/// Payload accepted by host-server on `host_control_key(room_id)` (Slice E stub).
pub const HOST_CONTROL_SHUTDOWN: &[u8] = b"shutdown";

/// Moore neighborhood size including the center cell (`3³`).
pub const MOORE_NEIGHBORHOOD_LEN: usize = 27;

/// Build a frame key (caller should [`super::validate_room_id`] + [`super::validate_wire_cap`]).
pub fn frame_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/frame", room_prefix(room_id, wire_cap))
}

/// Build a cell-scoped frame key (x00be Spatial Interest · direction A).
///
/// Room [`frame_key`] remains the tick authority / compatibility path. Caller should
/// [`super::validate_room_id`] + [`super::validate_wire_cap`].
pub fn frame_cell_key(room_id: &str, wire_cap: &str, cx: i32, cy: i32, cz: i32) -> String {
    format!(
        "{}/frame/cell/{}",
        room_prefix(room_id, wire_cap),
        format_cell_id_segment(cx, cy, cz)
    )
}

/// Moore neighborhood of `cx,cy,cz` including the center (`3×3×3` = [`MOORE_NEIGHBORHOOD_LEN`]).
///
/// **x00c6 client mainline** declares one subscriber per cell (≤27), not a `|` union.
/// [`frame_cell_interest_keyexpr`] remains for tests / optional union experiments. Does not
/// convert world coordinates (indices only). Axis math uses `saturating_add`; near `i32`
/// extremes neighbors can collide — callers that build a `|` keyexpr should go through
/// [`frame_cell_interest_keyexpr`] (dedups).
pub fn moore_neighborhood_cells(cx: i32, cy: i32, cz: i32) -> [[i32; 3]; MOORE_NEIGHBORHOOD_LEN] {
    let mut out = [[0i32; 3]; MOORE_NEIGHBORHOOD_LEN];
    let mut i = 0;
    for dx in -1i32..=1 {
        for dy in -1i32..=1 {
            for dz in -1i32..=1 {
                out[i] = [
                    cx.saturating_add(dx),
                    cy.saturating_add(dy),
                    cz.saturating_add(dz),
                ];
                i += 1;
            }
        }
    }
    debug_assert_eq!(i, MOORE_NEIGHBORHOOD_LEN);
    out
}

/// Zenoh keyexpr union of [`frame_cell_key`] for each cell (`a|b|c…`).
///
/// Empty `cells` yields an empty string (caller must not declare a subscriber on it).
/// Duplicate cell indices are emitted once (stable first-seen order).
///
/// **Not client mainline** (x00c6 uses per-key ≤27). Observed on local peer (Zenoh 1.10.1,
/// `tcp/127.0.0.1:7447`): long Moore unions (~27 keys) **declare OK** but delivered **zero**
/// samples — keep as test / optional optimization only.
pub fn frame_cell_interest_keyexpr(room_id: &str, wire_cap: &str, cells: &[[i32; 3]]) -> String {
    let mut out = String::new();
    let mut seen: Vec<[i32; 3]> = Vec::with_capacity(cells.len());
    for &[cx, cy, cz] in cells {
        let cell = [cx, cy, cz];
        if seen.contains(&cell) {
            continue;
        }
        seen.push(cell);
        if !out.is_empty() {
            out.push('|');
        }
        out.push_str(&frame_cell_key(room_id, wire_cap, cx, cy, cz));
    }
    out
}

/// ACL-aligned `…/frame/cell/*` keyexpr (WAN ACL shape).
///
/// **Not client default mainline** (x00c6: Moore per-key). Kept for ACL docs, tests, and
/// debug/計測. Receiving all dirty cells unbounded is incompatible with the VR Interest budget.
pub fn frame_cell_wildcard_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/frame/cell/*", room_prefix(room_id, wire_cap))
}

/// Map a fine `CellId` (`CELL_SIZE_M=64`) to a coarse LodCell (x00c7).
///
/// Uses Euclidean (floor) division so negatives stay contiguous:
/// `cell_to_lod_cell(-1, 0, 0) == [-1, 0, 0]` with [`LOD_CELL_STRIDE`] = 3.
pub fn cell_to_lod_cell(cx: i32, cy: i32, cz: i32) -> [i32; 3] {
    [
        cx.div_euclid(LOD_CELL_STRIDE),
        cy.div_euclid(LOD_CELL_STRIDE),
        cz.div_euclid(LOD_CELL_STRIDE),
    ]
}

/// Build a lod-scoped frame key (x00c7 Avatar sync LOD · mid band).
///
/// Separate from [`frame_cell_key`] so near-band full-rate dirty is not thinned on a shared
/// key. Caller should [`super::validate_room_id`] + [`super::validate_wire_cap`].
pub fn frame_lod_key(room_id: &str, wire_cap: &str, lx: i32, ly: i32, lz: i32) -> String {
    format!(
        "{}/frame/lod/{}",
        room_prefix(room_id, wire_cap),
        format_cell_id_segment(lx, ly, lz)
    )
}

/// [`frame_lod_key`] for the LodCell covering fine cell `(cx,cy,cz)`.
pub fn frame_lod_key_from_cell(room_id: &str, wire_cap: &str, cx: i32, cy: i32, cz: i32) -> String {
    let [lx, ly, lz] = cell_to_lod_cell(cx, cy, cz);
    frame_lod_key(room_id, wire_cap, lx, ly, lz)
}

/// ACL-aligned `…/frame/lod/*` keyexpr (WAN ACL shape · x00c7).
///
/// Wildcard is for ACL / debug only — client mid-band mainline is LodCell Moore per-key ≤27.
pub fn frame_lod_wildcard_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/frame/lod/*", room_prefix(room_id, wire_cap))
}

/// Build an input key (caller should [`super::validate_room_id`] + [`super::validate_wire_cap`]).
pub fn input_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/input", room_prefix(room_id, wire_cap))
}

/// Build Inspector POS volatile scrub key (x012a; caller should validate room/wire_cap).
pub fn scrub_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/scrub", room_prefix(room_id, wire_cap))
}

/// Room-scoped visual override table (s-1205). Host put only; full replace on change.
pub fn visual_overrides_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/visual_overrides", room_prefix(room_id, wire_cap))
}

/// Per-slot grab-correction key (s-1205). `slot` is the user_root slot index.
pub fn grab_correct_key(room_id: &str, wire_cap: &str, slot: u8) -> String {
    format!("{}/grab_correct/{slot}", room_prefix(room_id, wire_cap))
}

/// ACL-aligned `…/grab_correct/*` keyexpr (s-1205).
pub fn grab_correct_wildcard_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/grab_correct/*", room_prefix(room_id, wire_cap))
}

/// Build a manifest key (caller should [`super::validate_room_id`] + [`super::validate_wire_cap`]).
pub fn manifest_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/manifest", room_prefix(room_id, wire_cap))
}

/// Build a host-control key (caller should [`super::validate_room_id`] + [`super::validate_wire_cap`]).
pub fn host_control_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/host_control", room_prefix(room_id, wire_cap))
}

/// Low-frequency inventory spawn request (x006d). Not Intent; host verifies Room Token.
pub fn inventory_spawn_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/inventory/spawn", room_prefix(room_id, wire_cap))
}

/// Low-frequency inventory despawn request (x007b). Not Intent; host verifies session sig (x0081).
pub fn inventory_despawn_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/inventory/despawn", room_prefix(room_id, wire_cap))
}

/// Build a presence key (caller should [`super::validate_room_id`] + [`super::validate_wire_cap`]).
pub fn presence_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/presence", room_prefix(room_id, wire_cap))
}

/// Build a snapshot queryable key (x0023 / x004e).
pub fn snapshot_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/snapshot", room_prefix(room_id, wire_cap))
}

/// Build a planned-handover sim_state queryable key (x00b0 / mvcc_xpbd §4.8).
pub fn sim_state_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/sim_state", room_prefix(room_id, wire_cap))
}

/// Build the deterministic edit-lane key (x00b2 / mvcc_xpbd §4.7).
///
/// Clients put [`crate::EditProposal`]; host puts [`crate::EditCommit`]. Distinct [`wire_aead::AeadKind`]s
/// separate the envelopes on the same topic.
pub fn edit_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/edit", room_prefix(room_id, wire_cap))
}

/// Incremental `EditCommit` catchup queryable key (S16).
///
/// Clients query with [`crate::EditCatchupRequest`]; host replies with [`crate::EditCatchupResponse`]
/// sealed under [`wire_aead::AeadKind::EditLog`].
pub fn edit_log_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/edit_log", room_prefix(room_id, wire_cap))
}

/// Per-sender voice key `…/audio/{sender_sub}` (x0149; caller should validate
/// room / wire_cap / [`validate_audio_sender_sub`]). Frames and checkpoints share this key
/// (distinct [`wire_aead::AeadKind`]s).
pub fn audio_key(room_id: &str, wire_cap: &str, sender_sub: &str) -> String {
    format!("{}/audio/{sender_sub}", room_prefix(room_id, wire_cap))
}

/// Subscriber wildcard `…/audio/*` for one Room (x0149; ACL / host-side subscribe).
pub fn audio_wildcard_key(room_id: &str, wire_cap: &str) -> String {
    format!("{}/audio/*", room_prefix(room_id, wire_cap))
}

/// Extract the validated `sender_sub` from the **last** key segment of
/// `…/audio/{sender_sub}` for exactly this `(room_id, wire_cap)` (no allocation).
///
/// Returns `None` when the key is not `{room_prefix}/audio/{sub}` (wrong room / wire_cap /
/// shape) or the segment fails [`validate_audio_sender_sub`] (e.g. wildcard, extra `/`).
/// The result is a routing hint only; it must be bound by the sender signature (the signature
/// context carries `sender_sub`).
pub fn audio_sender_sub_from_key<'k>(
    room_id: &str,
    wire_cap: &str,
    key: &'k str,
) -> Option<&'k str> {
    let sub = key
        .strip_prefix("alchemy/dev/room/")?
        .strip_prefix(room_id)?
        .strip_prefix('/')?
        .strip_prefix(wire_cap)?
        .strip_prefix("/audio/")?;
    validate_audio_sender_sub(sub).ok()
}

/// Default Zenoh liveliness key prefix for local room (x0019 / x004e; `sub` appended).
pub const LIVELINESS_KEY_LOCAL_PREFIX: &str =
    "alchemy/dev/room/local/localdevwirecap00000001/alive";

/// Build a liveliness token key bound to Room Token `jti` (x0022 / x004e).
///
/// `sub` / `jti` must not contain `/`. Host reclaims on Delete only when `jti` matches
/// the last verified Input for that `sub`.
pub fn liveliness_key(room_id: &str, wire_cap: &str, sub: &str, jti: &str) -> String {
    format!("{}/alive/{sub}/{jti}", room_prefix(room_id, wire_cap))
}

/// Host wildcard subscribe key for room liveliness (x0019 / x0022 / x004e).
pub fn liveliness_wildcard(room_id: &str, wire_cap: &str) -> String {
    format!("{}/alive/**", room_prefix(room_id, wire_cap))
}

/// Parse `(sub, jti)` from `…/alive/{sub}/{jti}`. Returns `None` if shape mismatches.
pub fn liveliness_binding_from_key(key: &str) -> Option<(&str, &str)> {
    let (_, rest) = key.split_once("/alive/")?;
    let (sub, jti) = rest.split_once('/')?;
    if sub.is_empty() || jti.is_empty() || jti.contains('/') {
        return None;
    }
    Some((sub, jti))
}

/// Deprecated shape helper — x0019 single-segment keys are rejected (x0022).
#[deprecated(note = "use liveliness_binding_from_key")]
pub fn liveliness_sub_from_key(key: &str) -> Option<&str> {
    liveliness_binding_from_key(key).map(|(sub, _)| sub)
}
