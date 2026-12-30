//! Zenoh room key expressions, segment validators, and liveliness / audio key routing.

mod segments;
mod topics;

pub use segments::{
    format_cell_id_segment, parse_cell_id_segment, validate_audio_sender_sub, validate_room_id,
    validate_wire_cap, AudioSenderSubError, CellIdSegmentError, RoomIdError, WireCapError,
    AUDIO_SENDER_SUB_MAX_BYTES, ROOM_ID_MAX_BYTES, WIRE_CAP_MAX_BYTES,
};
#[allow(deprecated)]
pub use topics::liveliness_sub_from_key;
pub use topics::{
    audio_key, audio_sender_sub_from_key, audio_wildcard_key, cell_to_lod_cell, edit_key,
    edit_log_key, frame_cell_interest_keyexpr, frame_cell_key, frame_cell_wildcard_key, frame_key,
    frame_lod_key, frame_lod_key_from_cell, frame_lod_wildcard_key, grab_correct_key,
    grab_correct_wildcard_key, host_control_key, input_key, inventory_despawn_key,
    inventory_spawn_key, liveliness_binding_from_key, liveliness_key, liveliness_wildcard,
    manifest_key, moore_neighborhood_cells, presence_key, scrub_key, sim_state_key, snapshot_key,
    visual_overrides_key, EDIT_KEY_LOCAL, FRAME_CELL_KEY_LOCAL_ORIGIN, FRAME_KEY_LOCAL,
    FRAME_LOD_KEY_LOCAL_ORIGIN, GRAB_CORRECT_KEY_LOCAL_SLOT0, HOST_CONTROL_KEY_LOCAL,
    HOST_CONTROL_SHUTDOWN, INPUT_KEY_LOCAL, INVENTORY_DESPAWN_KEY_LOCAL, INVENTORY_SPAWN_KEY_LOCAL,
    LIVELINESS_KEY_LOCAL_PREFIX, LOCAL_ROOM_KEY, LOCAL_WIRE_CAP, LOD_CELL_STRIDE,
    MANIFEST_KEY_LOCAL, MOORE_NEIGHBORHOOD_LEN, PRESENCE_KEY_LOCAL, SCRUB_KEY_LOCAL,
    SIM_STATE_KEY_LOCAL, SNAPSHOT_KEY_LOCAL, VISUAL_OVERRIDES_KEY_LOCAL,
};
