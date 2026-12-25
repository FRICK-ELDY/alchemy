//! Per-frame [`super::XrFrameCore`] execution: Dash, Context Radial, Spatial Lens,
//! Virtual Keyboard, Grab / bimanual scale, locomotion, and laser beam assembly (x0120).
//!
//! Guarantees: one deterministic frame step from `XrInputSample` to `XrFrameDraw`.
//! Non-guarantees: GPU rendering or OpenXR session lifecycle.

mod avatar_wear_step;
mod context_input;
mod context_radial_pack;
mod context_step;
mod dash_actions;
mod dual_editor_step;
mod garden_step;
mod grab_step;
mod laser_beams;
mod lens_step;
mod lens_text_apply;
mod lifecycle;
mod node_browser_step;
mod ref_grab_step;
mod step;
mod thumbnails_sync;
mod tools_step;
mod ui_pack;

#[cfg(test)]
mod avatar_wear_tests;
#[cfg(test)]
mod flux_tool_tests;
#[cfg(test)]
mod tools_tests;
#[cfg(test)]
mod xr_parity_tests;
