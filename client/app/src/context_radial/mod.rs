//! Context radial menu (x00ce / x0100 / s-870 / s-888).
//!
//! Guarantees:
//! - Room-connected (`Privileged` / `CoEditor`): spawns a shared `SceneStore` UIX tree rooted at
//!   `ContextRadialRoot` + `Canvas` with `EDIT_SCOPE_OWNER_SUB = local_sub` so other room peers
//!   see the exact pose, sectors, and status, while interaction is strictly owner-only.
//! - Offline / pre-login / disconnected / `view-only`: falls back seamlessly to the local
//!   in-memory `SceneStore` + shared `UixEngine` (`ContextRadialUix`; 0 network bytes).
//! - Arc button click on primary **release** (falling edge); Desktop MMB/T toggle;
//!   leave-pad exit via board-ray Miss (XR + Desktop spatial plate · x00f8 S3);
//!   world-anchored board (pose frozen at open/re-anchor); Save enabled when grab+blake3 ready.
//! - Owned shared `ContextRadialRoot` slots are cleaned up on close and room leave without
//!   polluting Undo history.
//!
//! Non-guarantees: flick-through; submenu hierarchy; tool/item Install injection;
//! simple_controller Context; Dash (`system_ui`) UIX migration.

#[cfg(test)]
mod avatar_wear_tests;
mod items;
mod shared;
mod shared_publish;
mod state;
#[cfg(test)]
mod tests;
mod uix;

#[cfg(test)]
pub use items::build_items;
pub use items::{
    build_avatar_wear_items, build_items_with_history, cycle_gizmo_mode, gizmo_mode_radial_label,
    ContextRadialItemsInput,
};
#[cfg(test)]
pub use shared::build_shared_context_radial_prefab;
pub use shared::{
    has_live_shared_context_radial, resolve_owned_hover_button_cid, ContextRadialSyncTracker,
    SharedContextRadialCommand,
};
pub use shared_publish::{apply_shared_context_radial_command, despawn_owned_context_radials};
pub use state::{
    context_board_size, ContextEvent, ContextItemId, ContextRadialMode, ContextRadialState,
    HandSide, CONTEXT_FORWARD_M, LEAVE_MISS_FRAMES, MENU_LEAVE_PAD,
};
pub use uix::ContextRadialUix;

#[cfg(test)]
pub use state::pointer_left_menu;
