use super::{frame_subscribe_mode, FrameSubscribeMode};
use alchemy_protocol::room_frame_sub_enabled_from;

#[test]
fn frame_subscribe_mode_defaults_to_cell_mainline() {
    assert!(!room_frame_sub_enabled_from(None));
    assert_eq!(
        frame_subscribe_mode(room_frame_sub_enabled_from(None)),
        FrameSubscribeMode::CellMainline
    );
    assert_eq!(
        frame_subscribe_mode(room_frame_sub_enabled_from(Some("0"))),
        FrameSubscribeMode::CellMainline
    );
}

#[test]
fn frame_subscribe_mode_room_opt_out_is_exclusive() {
    assert_eq!(
        frame_subscribe_mode(room_frame_sub_enabled_from(Some("1"))),
        FrameSubscribeMode::Room
    );
    assert_eq!(
        frame_subscribe_mode(room_frame_sub_enabled_from(Some("true"))),
        FrameSubscribeMode::Room
    );
    // XOR: enabling Room never selects CellMainline in the same mode.
    assert_ne!(frame_subscribe_mode(true), FrameSubscribeMode::CellMainline);
}
