//! Context radial menu (x00ce / x0100 / s-870).
//!
//! Guarantees:
//! - Non-network local `SceneStore` + shared `UixEngine` rendering (`Canvas` → `ArcLayout` →
//!   per-item `OutlinedArc` + `Button` + `Text`, center hub, status bar, crosshair; 0 network bytes).
//! - Arc button click on primary **release** (falling edge); Desktop MMB/T toggle;
//!   leave-pad exit via board-ray Miss (XR + Desktop spatial plate · x00f8 S3);
//!   world-anchored board (pose frozen at open/re-anchor); Save enabled when grab+blake3 ready.
//!
//! Non-guarantees: flick-through; submenu hierarchy; shared multi-user visibility;
//! simple_controller Context; Dash (`system_ui`) UIX migration.

mod state;
#[cfg(test)]
mod tests;
mod uix;

pub use state::{
    build_items_with_history, context_board_size, ContextEvent, ContextItemId, ContextRadialState,
    HandSide, CONTEXT_FORWARD_M, LEAVE_MISS_FRAMES, MENU_LEAVE_PAD,
};
pub use uix::ContextRadialUix;

#[cfg(test)]
pub use state::{build_items, pointer_left_menu};
