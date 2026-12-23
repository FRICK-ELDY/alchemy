//! Room / in-session shell page views, Save status paint, and Room → Voice sub-tab.

#[cfg(feature = "ai-experimental")]
mod ai;
mod session;
mod users;
mod voice;

#[cfg(test)]
pub(super) use self::session::room_save_status_is_progress;
pub(crate) use self::session::{
    build_room_view, room_scroll_content_height, room_scroll_viewport_rect,
};
pub use self::session::{HOST_CONNECTION_LOST_MSG, INTENT_BIND_PENDING_STATUS};
pub(crate) use self::voice::voice_peer_row_index;
