//! Context radial menu (x00ce / x0100).
//!
//! Guarantees: Arc button click on primary **release** (falling edge); Desktop MMB/T toggle;
//! leave-pad exit via board-ray Miss (XR + Desktop spatial plate · x00f8 S3);
//! pointer crosshair as AdaptedLayout paint (look-capture / XR have no OS cursor);
//! world-anchored board (pose frozen at open/re-anchor); Save enabled when grab+blake3 ready.
//! Non-guarantees: flick-through; submenu hierarchy; shared multi-user visibility;
//! simple_controller Context; hit AABB matching the drawn Save rect (polar Arc band).

mod paint;
mod state;
#[cfg(test)]
mod tests;

pub use paint::build_context_view;
pub use state::{
    build_items_with_history, context_board_size, ContextEvent, ContextItemId, ContextRadialState,
    HandSide, CONTEXT_FORWARD_M, LEAVE_MISS_FRAMES, MENU_LEAVE_PAD,
};

#[cfg(test)]
pub use state::{build_items, pointer_left_menu};
