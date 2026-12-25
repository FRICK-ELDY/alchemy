//! Per-frame `App` logic: Dash / Context / Spatial Lens / Gizmo updates, cursor look, and render.
//!
//! Guarantees: deterministic Desktop frame step and GPU submission from current `App` state.
//! Non-guarantees: winit event-loop wiring (see `winit_handler`) or async worker HTTP I/O.

mod avatar_wear;
mod context_radial;
mod dev_tool;
mod grab_scale;
mod look_cursor;
mod node_browser;
mod ownership_peers;
mod spatial_lens;
mod spatial_lens_actions;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(in crate::surface::desktop) use dev_tool::{
    apply_equip_common_tool, apply_unequip_common_tool,
};
