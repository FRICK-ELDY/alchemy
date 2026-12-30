//! Protocol pin matching, opt-in env flags, and delta-frame tick gates.

/// Bump when `proto/` has an incompatible wire change.
///
/// x0069: Zenoh payloads are Room-key AEAD envelopes (incompatible with x004e plain protobuf peers).
/// x0081: inventory control JSON drops `room_token` (session sig); host HTTP adds PoP headers.
/// x009b: user_root entity band moves to high ids (`USER_ROOT_ENTITY_FIRST`); peers must agree.
/// x00af: `RenderFrame.sim_tick` / `redundancy` / `acked_intent_seq`; `Entity.holder`;
///        Intent `release_v*` / `release_w*` (throw apply still host-local).
/// x00b2: `EditProposal` / `EditCommit` on `…/edit` (Spawn/Despawn ops).
/// x00b3: Reparent/SetField + `RenderFrame.scene_rev`; Commit tip = host live_scene_rev.
/// x00b7: `EditSave` overlay→canonical; Commit tip unchanged on Save.
/// x00b8: `SceneEntry.parent_entity_id`; Save folds live parent/SetField.
/// x00f2 POS_X/Y/Z is additive on `EditSetField.field_id` (no pin bump; unknown → OP_UNSUPPORTED).
/// x00f3: `EditCommit.lease_holder_actor_id` SoftLease visibility.
/// x012a: `InspectorPosScrub` on `…/scrub` (volatile Frame overlay; CRDT non-carriage).
/// x0149: `PresenceAssignment.session_pub` (additive field 3) + audio wire (`AudioFrame` /
///        `AudioCheckpoint` on `…/audio/{sender_sub}`).
/// s-562: `InputEvent.grab_rot_{x,y,z,w}` (additive fields 21..24; signed in `sign_input`).
/// s24: `RenderFrame.visual_overrides` (field 11) enters `frame_signing_bytes`. Peers that drop
///      unknown fields when re-encoding for verify reject non-empty overrides; pin must differ
///      so Manifest/Presence mismatch fails closed at join instead of silent Frame discard.
/// s-899: 30Hz `…/frame*` deltas (`AeadKind::Frame`; host `NET_HZ=30`, physics `PHYSICS_HZ=60`)
///        cut over from Protobuf `RenderFrame` to FlatBuffers `FrameDelta` with domain-separated
///        outer Ed25519 envelope (`[host_sig(64B) || "ALCHFD01" || fb_payload]`); `…/snapshot`
///        stays Protobuf `RenderFrame`.
/// s-1205: cell-mainline delivery of visual overrides and grab acks via dedicated keys
///         `…/visual_overrides` (`AeadKind::VisualOverrides`) and `…/grab_correct/{slot}`
///         (`AeadKind::GrabCorrect`). Cell / lod FrameDelta still omit those fields.
pub const PROTOCOL_PIN: &str = "alchemy-protocol/0.31.0-s1205";

/// Pin string of the s-899 FlatBuffers `…/frame*` cutover. Compat tests assert
/// [`protocol_pin_matches`] rejects it — the same predicate used by Manifest/Presence entry
/// gates (`alchemy-client-trust`).
pub const PREVIOUS_PROTOCOL_PIN: &str = "alchemy-protocol/0.30.0-s899";

/// True when wire `protocol_pin` matches this crate's [`PROTOCOL_PIN`].
pub fn protocol_pin_matches(pin: &str) -> bool {
    pin == PROTOCOL_PIN
}

/// Env var that opts into unauthenticated Zenoh `host_control` (x001e; default off).
pub const HOST_CONTROL_ZENOH_ENV: &str = "ALCHEMY_HOST_CONTROL";

/// Deprecated env name from x00bf / x00c4 cell-frame opt-in (`ALCHEMY_CELL_FRAME`).
///
/// **x00c5:** setting this variable does **not** change frame subscribe mode. Mode is
/// selected only via [`ROOM_FRAME_SUB_ENV`] (`ALCHEMY_ROOM_FRAME`). Clients may log a
/// deprecation warning when this env is present. Prefer unset (cell mainline) or
/// [`ROOM_FRAME_SUB_ENV`] for Room-only opt-out.
#[allow(clippy::deprecated_semver)]
#[deprecated(
    since = "x00c5",
    note = "ignored for frame mode; use ALCHEMY_ROOM_FRAME for Room-only opt-out"
)]
pub const CELL_FRAME_SUB_ENV: &str = "ALCHEMY_CELL_FRAME";

/// Env var that opts into Room `…/frame` as the exclusive frame path
/// (x00c5 Spatial Interest; default **off** — Moore cell mainline).
///
/// When enabled, clients subscribe to Room `…/frame` only (cell keys are **not** subscribed).
/// When unset/false, clients use Moore cell mainline; gap→resync still uses Room `…/snapshot`.
pub const ROOM_FRAME_SUB_ENV: &str = "ALCHEMY_ROOM_FRAME";

/// Shared truthy parse for Alchemy opt-in env flags (`1` / `true` / `yes`, case variants).
fn env_flag_enabled_from(value: Option<&str>) -> bool {
    matches!(
        value,
        Some("1") | Some("true") | Some("TRUE") | Some("yes") | Some("YES")
    )
}

/// Parse whether Zenoh host_control is enabled from an env value (testable).
///
/// Accepted truthy: `1`, `true`, `TRUE`, `yes`, `YES`. Anything else (incl. unset) is off.
pub fn host_control_zenoh_enabled_from(value: Option<&str>) -> bool {
    env_flag_enabled_from(value)
}

/// Read [`HOST_CONTROL_ZENOH_ENV`]; default **false** so WAN peers cannot stop host.
pub fn host_control_zenoh_enabled() -> bool {
    host_control_zenoh_enabled_from(std::env::var(HOST_CONTROL_ZENOH_ENV).ok().as_deref())
}

/// Parse legacy `ALCHEMY_CELL_FRAME` (testable). **x00c5:** not used for mode selection.
///
/// Same truthy set as [`host_control_zenoh_enabled_from`]. Historical default off.
#[allow(clippy::deprecated_semver)]
#[deprecated(
    since = "x00c5",
    note = "ignored for frame mode; use room_frame_sub_enabled_from / ALCHEMY_ROOM_FRAME"
)]
pub fn cell_frame_sub_enabled_from(value: Option<&str>) -> bool {
    env_flag_enabled_from(value)
}

/// Read `ALCHEMY_CELL_FRAME`; legacy x00bf/x00c4 API. Prefer [`room_frame_sub_enabled`].
#[allow(clippy::deprecated_semver)]
#[deprecated(
    since = "x00c5",
    note = "ignored for frame mode; use room_frame_sub_enabled / ALCHEMY_ROOM_FRAME"
)]
pub fn cell_frame_sub_enabled() -> bool {
    // Avoid deprecated const / self-call noise; string is the public env name.
    #[allow(deprecated)]
    {
        cell_frame_sub_enabled_from(std::env::var("ALCHEMY_CELL_FRAME").ok().as_deref())
    }
}

/// Parse whether Room-frame opt-out is enabled (testable; x00c5).
///
/// Same truthy set as [`host_control_zenoh_enabled_from`]. Default off → cell mainline.
pub fn room_frame_sub_enabled_from(value: Option<&str>) -> bool {
    env_flag_enabled_from(value)
}

/// Read [`ROOM_FRAME_SUB_ENV`]; default **false** so clients use Moore cell mainline.
/// When true, Room `…/frame` is the exclusive tick path (cell not subscribed; x00c5).
pub fn room_frame_sub_enabled() -> bool {
    room_frame_sub_enabled_from(std::env::var(ROOM_FRAME_SUB_ENV).ok().as_deref())
}

/// Max tick advance allowed on a **delta** `frame` without treating local state as unknown (x0024).
///
/// `1` = consecutive only (`last + 1`). Larger values tolerate small drops under latest semantics
/// but risk ghost entities from missed `removes`. See [`peer-delivery.md`](../peer-delivery.md).
pub const FRAME_TICK_GAP_RESYNC: u64 = 1;

/// What a client should do with a delta `RenderFrame.tick` relative to `last_frame_tick` (x0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameTickDecision {
    /// Apply the delta (`upserts` / `removes`).
    Apply,
    /// Stale or duplicate tick — drop without resync.
    DropStale,
    /// Tick jumped past [`FRAME_TICK_GAP_RESYNC`]; do **not** apply; fetch `…/snapshot`.
    ResyncSnapshot,
}

/// Decide delta-frame tick handling (snapshot path skips this and replaces entities).
///
/// `max_gap` is normally [`FRAME_TICK_GAP_RESYNC`].
///
/// Monotonic forward only: `tick <= prev` → [`FrameTickDecision::DropStale`].
/// Host uses `wrapping_add` after each **publish**, but u64 wrap is not handled here
/// (would look like a huge rewind → DropStale until Manifest/snapshot resets `last`).
///
/// Strict monotonic gate (legacy / non-interest callers). Spatial Interest cell frames
/// use [`decide_cell_frame_tick`]; Room frames use [`decide_room_frame_tick`].
pub fn decide_frame_tick(last: Option<u64>, tick: u64, max_gap: u64) -> FrameTickDecision {
    let Some(prev) = last else {
        return FrameTickDecision::Apply;
    };
    if tick <= prev {
        return FrameTickDecision::DropStale;
    }
    let advance = tick - prev;
    if advance <= max_gap {
        FrameTickDecision::Apply
    } else {
        FrameTickDecision::ResyncSnapshot
    }
}

/// Room `…/frame` tick gate (x00c0; Room opt-out path after x00c5).
///
/// Introduced for Spatial Interest when Room could override a same-tick partial cell.
/// Runtime 併読 is gone under cell mainline (x00c4/x00c5); this gate still applies when
/// `ALCHEMY_ROOM_FRAME=1` selects Room-only subscribe, and in unit tests.
///
/// Same as [`decide_frame_tick`], except `tick == prev` **Applies** when the previous
/// commit was a partial cell (`last_from_room == false`), so Room full dirty + removes
/// can override. When `last_from_room` is already true, same tick stays [`FrameTickDecision::DropStale`]
/// (duplicate Room / snapshot-stamped tick regression guard · x0024).
pub fn decide_room_frame_tick(
    last: Option<u64>,
    tick: u64,
    max_gap: u64,
    last_from_room: bool,
) -> FrameTickDecision {
    decide_partial_frame_tick(last, tick, max_gap, last_from_room)
}

/// Cell interest tick gate under Spatial Interest (x00c3).
///
/// Same decision shape as [`decide_room_frame_tick`]: `tick == prev` **Applies** when the
/// previous commit was also a partial cell (`last_from_room == false`), so multiple cell
/// samples for one `net_tick` can merge. After a Room/snapshot commit (`last_from_room`),
/// same-tick cell stays [`FrameTickDecision::DropStale`].
pub fn decide_cell_frame_tick(
    last: Option<u64>,
    tick: u64,
    max_gap: u64,
    last_from_room: bool,
) -> FrameTickDecision {
    decide_partial_frame_tick(last, tick, max_gap, last_from_room)
}

/// Shared gate for Room override and multi-cell same-tick merge (x00c0 / x00c3).
fn decide_partial_frame_tick(
    last: Option<u64>,
    tick: u64,
    max_gap: u64,
    last_from_room: bool,
) -> FrameTickDecision {
    let Some(prev) = last else {
        return FrameTickDecision::Apply;
    };
    if tick < prev {
        return FrameTickDecision::DropStale;
    }
    if tick == prev {
        return if last_from_room {
            FrameTickDecision::DropStale
        } else {
            FrameTickDecision::Apply
        };
    }
    let advance = tick - prev;
    if advance <= max_gap {
        FrameTickDecision::Apply
    } else {
        FrameTickDecision::ResyncSnapshot
    }
}
