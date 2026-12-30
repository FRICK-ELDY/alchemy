//! Alchemy wire contracts (Protobuf).
//!
//! # Guarantees
//! - `PROTOCOL_PIN` identifies the schema generation expected by peers (also on Manifest/Presence).
//! - `RenderFrame` (delta upserts/removes + host_sig), `SceneManifest` (+ `LocomotionConfig`, host_pub),
//!   `InputEvent` (session Ed25519), `PresenceState` (`sub`→entity) encode/decode.
//! - [`wire_crypto`] sign/verify helpers for Intent / Frame (x0023).
//! - [`wire_aead`] Room-key XChaCha20Poly1305 for Zenoh payloads (x0069).
//! - [`port_framing`] Erlang `{:packet, 4}` helpers for `blake3-hash` / `manifest-seal-hash --serve` (x0075).
//! - [`manifest_seal_json`] JSON → SceneManifest for `manifest-seal-hash` (x0039 / x0075).
//! - [`demo_scene_vector`] DemoScene ManifestSeal blake3 **test vector** only (x0079).
//! - [`vcs_object`] Spatial VCS Tree/Commit deterministic CBOR codec + id (x00c8; **does not bump** pin —
//!   content-addressed objects, not peer wire).
//! - [`vcs_object_port`] JSON Port contract for `vcs-object` bin (TRS = f32 LE b64 only).
//! - [`sim_capability`] role → Intent/HTTP capability bits (x002a; not a wire schema).
//! - [`item_ref`] CAS spawn pointer draft (`blake3` only; x0055; **does not bump** pin —
//!   not on Manifest / Frame / Intent yet).
//! - [`audio_wire`] voice wire contract (x0149; **bumps** pin): [`AudioFrame`] /
//!   [`AudioCheckpoint`] / [`VoiceReportClip`], sender Ed25519 over domain-separated canonical
//!   bytes, `PresenceAssignment.session_pub`, `…/audio/{sender_sub}` keys.
//! - [`voice_report_intake`] bounded `VoiceReportClip` parse / digest reply for the
//!   `voice-report-intake --serve` Port (x0153; **does not bump** pin — no wire change; signature
//!   verification and issuance attribution stay on the OTP side).
//! - [`wt_ticket`] WebTransport ticket **claim** contract + shared vectors (x0155; **does not
//!   bump** pin — JWT claims, not peer protobuf; signature stays with world JWKS).
//! - [`wt_control`] WebTransport Gateway control framing / close codes / P2 prefix / `protocols`
//!   (x0156; **does not bump** pin — not peer protobuf).
//! - [`space_transport`] SpaceTransport kind → carriage (D11) + Echo / narrow-join keys
//!   (x0158 / x0159 / x015a; **does not bump** pin — WT framing, not peer protobuf).
//! - [`generation_gate`] monotonic `(host_generation, revision)` (x003a).
//! - [`decode_limits`] class-specific pre/post decode ceilings (x003b; **does not bump** pin —
//!   local validation, wire-compatible with x003a peers).
//! - [`frame_delta`] 30Hz FlatBuffers `FrameDelta` contract + domain-separated outer Ed25519
//!   envelope (`[host_sig(64B) || "ALCHFD01" || fb_payload]`, `file_identifier "ALFD"`) and
//!   zero-copy Verifier + `decode_limits` validation (s-897 contract; s-899 active wire format
//!   on `…/frame*` (s-899). `PROTOCOL_PIN` is `0.31.0-s1205` after dedicated
//!   `…/visual_overrides` / `…/grab_correct/{slot}` keys; `…/snapshot` stays
//!   Protobuf `RenderFrame`; host `NET_HZ=30`, internal physics `PHYSICS_HZ=60` · s-941).
//! - Delivery class table: [`peer-delivery.md`](../peer-delivery.md). Frame tick gap → snapshot
//!   ([`decide_frame_tick`], [`FRAME_TICK_GAP_RESYNC`]; x0024). Spatial Interest tick gates:
//!   Room [`decide_room_frame_tick`] (x00c0; default client path), cell [`decide_cell_frame_tick`]
//!   (x00c3; opt-in cell mainline · x00c4 — Room `…/frame` not subscribed when enabled).
//!
//! # Non-guarantees
//! - Bit-packing / prediction coding, DrawCommand taxonomy, tracking frames.
//! - Cryptographic verification of `InputEvent.room_token` (host-server JWKS).
//! - Rapier / Dual-AST Kernel execution (see `alchemy-shared-sim` EntityKind index; x0030).
//! - Frame scale animation / non-uniform collider resize (x0029 emits unit scale).
//! - Caps on Presence / JWT claim; invite ACL; reliable-delivery ACK / event-id channel.
//! - Manifest scale resizing Rapier colliders (half_extent stays definition size).
//! - Locomotion module list UI / suppress sources.
//! - Tenant namespace `alchemy/tenant/...` (dev keys: `alchemy/dev/room/{room_id}/{wire_cap}/…` · x004e).
//! - Room capacity beyond [`USER_ROOT_SLOTS_MAX`] (DoS ceiling) / non-contiguous user_root ids (x004d / x009b).
//! - WAN liveliness ACL beyond Relay Agent MVP (x004e).
//! - Full host handoff UX / Wake-on-Join (generation advance is the contract only).
//! - Router max-payload / per-peer QoS (app-level decode limits only; x003b).
//! - Long-running fuzz campaigns (x004c ships short CI smoke + seed corpus only).
//! - `wire_cap` topic-name secrecy (x0069: confidentiality is Room-key AEAD).
//! - ItemRef `repo@rev` / spawn execution / wire carriage (x0055 draft only; → x0063+).
//! - Spatial VCS push / DB / assets Port pool (x00c8 ships codec + `vcs-object` bin only).
//! - Auth Age Gate / Room `content_rating` execution or peer-wire carriage (s-1125: `age_tier`
//!   and `content_rating` are HTTP JWT + world Room API only; never carried on peer wire so age
//!   bands are not exposed to other peers; `zoning.proto` retired without bumping `PROTOCOL_PIN`).
//! - Audio capture / Opus codec execution, `session_pub` host/client wiring, `zenohd` audio ACL,
//!   world report intake (x0149 ships wire + crypto contract only).
//! - Live-frame computation correctness, checkpoint delivery, or whole-conversation integrity
//!   (checkpoints cover only spans whose frames all arrived).
//! - WT ticket JWT signature (x0155 claim vectors; x015d lease framing is [`wt_lease`]).
//! - Live `wtransport` bind (x0156/x0158 runtime is `wt-gateway/`; this crate is the wire SSoT).
//! - Live WebTransport sockets in the browser (follow-up after x015a harness); client-core
//!   executes carriage via `wt_space` (x0159). Gateway Echo / narrow-join I/O is `wt-gateway/`.

#![forbid(unsafe_code)]

pub use prost::Message;

pub mod asset_uri;
pub mod audio_wire;
pub mod control_plane;
pub mod decode_limits;
pub mod demo_scene_vector;
pub mod edit_field;
mod edit_field_ids;
pub mod frame_delta;
mod frame_tick;
pub mod generation_gate;
pub mod host_ipc;
pub mod http_pop;
pub mod item_ref;
pub mod manifest_seal_json;
pub mod port_framing;
pub mod render_frame_compat;
mod room_keys;
mod scene_entity;
pub mod sim_capability;
pub mod space_transport;
pub mod vcs_object;
pub mod vcs_object_port;
pub mod voice_report_intake;
pub mod wire_aead;
pub mod wire_crypto;
pub mod wt_control;
pub mod wt_lease;
pub mod wt_ticket;

#[cfg(test)]
mod tests;

pub use asset_uri::{
    asset_uri_blob_blake3_bytes, decode_asset_uri, decode_blake3_hex_32, encode_asset_uri,
    encode_blake3_hex_32, format_relative_blob_uri, is_valid_asset_uri,
    is_valid_public_dns_authority, normalize_asset_uri, parse_asset_uri, AssetUriError,
    AssetUriRef, ASSET_URI_SCHEME_PREFIX, MAX_ASSET_URI_BYTES,
};

pub use edit_field::{
    blake3_hash_32, decode_avatar_eye_height_m, decode_avatar_owner_sub,
    decode_avatar_schema_version, decode_bool_u8, decode_color_rgba, decode_component_ref,
    decode_component_ref_list, decode_entity_ref, decode_f32, decode_f32x3, decode_f64,
    decode_flags, decode_node_name, decode_quat_f64, decode_ui_text, encode_avatar_eye_height_m,
    encode_avatar_owner_sub, encode_avatar_schema_version, encode_bool_u8, encode_color_rgba,
    encode_component_ref, encode_component_ref_list, encode_entity_ref, encode_f32, encode_f32x3,
    encode_f64, encode_flags, encode_node_name, encode_quat_f64, encode_ui_text, field_value_hash,
    hash_blake3_hex, hash_color_rgba, hash_component_ref, hash_entity_ref, hash_f32, hash_f64,
    hash_flags, hash_quat_f64, is_avatar_field_id, is_formula_field_id, is_lil_toon_field_id,
    is_logic_field_id, is_material_or_light_field_id, is_planar_mirror_field_id, is_pos_field_id,
    is_procedural_box_field_id, is_procedural_cone_field_id, is_procedural_quad_field_id,
    is_procedural_sphere_field_id, is_rigid_body_field_id, is_rot_field_id, is_scale_field_id,
    is_shader_node_field_id, is_shader_root_field_id, is_static_mesh_field_id,
    is_texture_2d_field_id, is_transform_field_id, is_ui_field_id, is_valid_avatar_eye_height_m,
    is_valid_avatar_owner_sub, is_valid_avatar_schema_version,
    is_valid_material_dynamic_param_name, is_valid_material_dynamic_params_bytes,
    is_valid_mesh_material_slots_bytes, is_valid_node_name, is_valid_non_empty_avatar_owner_sub,
    is_valid_ui_text, known_field_id, pos_field_axis, scale_field_axis,
    AVATAR_EYE_HEIGHT_DEFAULT_M, AVATAR_EYE_HEIGHT_MAX_M, AVATAR_EYE_HEIGHT_MIN_M,
    AVATAR_SCHEMA_VERSION_V1, MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES, MATERIAL_DYNAMIC_PARAMS_MAGIC,
    MATERIAL_DYNAMIC_PARAMS_VERSION, MATERIAL_DYNAMIC_PARAM_TAG_COLOR,
    MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF,
    MATERIAL_DYNAMIC_PARAM_TAG_VEC4, MAX_AVATAR_OWNER_SUB_BYTES, MAX_EDIT_BATCH_OPS,
    MAX_MATERIAL_DYNAMIC_PARAMS_BYTES, MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES,
    MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES, MAX_MESH_MATERIAL_SLOTS, MAX_MESH_MATERIAL_SLOTS_BYTES,
    MAX_NODE_NAME_BYTES, MAX_PREFAB_SPAWN_COMPONENTS, MAX_PREFAB_SPAWN_NODES,
    MAX_PREFAB_SPAWN_PROPS_PER_ITEM, MAX_UI_TEXT_BYTES, UNSET_FIELD_HASH, UNSET_FIELD_HASH_DOMAIN,
};

pub use edit_field_ids::{
    edit_field_id, edit_reject, liltoon_cull_mode, liltoon_render_mode, matcap_blend_mode,
    node_browser_domain, primitive_kind, shader_mode, texture_color_space, texture_filter_mode,
    texture_wrap_mode,
};

#[allow(deprecated)]
pub use frame_tick::{cell_frame_sub_enabled, cell_frame_sub_enabled_from, CELL_FRAME_SUB_ENV};
pub use frame_tick::{
    decide_cell_frame_tick, decide_frame_tick, decide_room_frame_tick, host_control_zenoh_enabled,
    host_control_zenoh_enabled_from, protocol_pin_matches, room_frame_sub_enabled,
    room_frame_sub_enabled_from, FrameTickDecision, FRAME_TICK_GAP_RESYNC, HOST_CONTROL_ZENOH_ENV,
    PREVIOUS_PROTOCOL_PIN, PROTOCOL_PIN, ROOM_FRAME_SUB_ENV,
};

#[allow(deprecated)]
pub use room_keys::liveliness_sub_from_key;
pub use room_keys::{
    audio_key, audio_sender_sub_from_key, audio_wildcard_key, cell_to_lod_cell, edit_key,
    edit_log_key, format_cell_id_segment, frame_cell_interest_keyexpr, frame_cell_key,
    frame_cell_wildcard_key, frame_key, frame_lod_key, frame_lod_key_from_cell,
    frame_lod_wildcard_key, grab_correct_key, grab_correct_wildcard_key, host_control_key,
    input_key, inventory_despawn_key, inventory_spawn_key, liveliness_binding_from_key,
    liveliness_key, liveliness_wildcard, manifest_key, moore_neighborhood_cells,
    parse_cell_id_segment, presence_key, scrub_key, sim_state_key, snapshot_key,
    validate_audio_sender_sub, validate_room_id, validate_wire_cap, visual_overrides_key,
    AudioSenderSubError, CellIdSegmentError, RoomIdError, WireCapError, AUDIO_SENDER_SUB_MAX_BYTES,
    EDIT_KEY_LOCAL, FRAME_CELL_KEY_LOCAL_ORIGIN, FRAME_KEY_LOCAL, FRAME_LOD_KEY_LOCAL_ORIGIN,
    GRAB_CORRECT_KEY_LOCAL_SLOT0, HOST_CONTROL_KEY_LOCAL, HOST_CONTROL_SHUTDOWN, INPUT_KEY_LOCAL,
    INVENTORY_DESPAWN_KEY_LOCAL, INVENTORY_SPAWN_KEY_LOCAL, LIVELINESS_KEY_LOCAL_PREFIX,
    LOCAL_ROOM_KEY, LOCAL_WIRE_CAP, LOD_CELL_STRIDE, MANIFEST_KEY_LOCAL, MOORE_NEIGHBORHOOD_LEN,
    PRESENCE_KEY_LOCAL, ROOM_ID_MAX_BYTES, SCRUB_KEY_LOCAL, SIM_STATE_KEY_LOCAL,
    SNAPSHOT_KEY_LOCAL, VISUAL_OVERRIDES_KEY_LOCAL, WIRE_CAP_MAX_BYTES,
};

pub use scene_entity::{
    clamp_release_velocity, entity_at, entity_holder_from_slot, entity_holder_slot, entity_trs,
    input_buttons, normalize_scene_entry_trs, scene_entry_grabbable, scene_entry_is_box,
    scene_entry_is_user_root, scene_entry_locked, scene_entry_quat_xyzw, scene_entry_scale,
    scrub_dirty, user_root_entity_last, user_root_slots_from_entries, UserRootSlotsError,
    DEFAULT_MOVE_SPEED, ENTITY_HOLDER_NONE, ENTITY_QUAT_IDENTITY, ENTITY_SCALE_ONE,
    RELEASE_ANGULAR_SPEED_MAX, RELEASE_LINEAR_SPEED_MAX, SCENE_FLAG_GRABBABLE, SCENE_FLAG_LOCKED,
    USER_ROOT_ENTITY_FIRST, USER_ROOT_SLOTS_MAX,
};

include!(concat!(env!("OUT_DIR"), "/alchemy.render.rs"));
include!(concat!(env!("OUT_DIR"), "/alchemy.input.rs"));
include!(concat!(env!("OUT_DIR"), "/alchemy.scene.rs"));
include!(concat!(env!("OUT_DIR"), "/alchemy.presence.rs"));
include!(concat!(env!("OUT_DIR"), "/alchemy.edit.rs"));
include!(concat!(env!("OUT_DIR"), "/alchemy.scrub.rs"));
include!(concat!(env!("OUT_DIR"), "/alchemy.audio.rs"));
