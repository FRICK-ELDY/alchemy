//! Desktop grab, wheel-scale, mouse-rotate, laser beam, and input-gating helpers.
//!
//! Guarantees: pure math and gating helpers for Desktop RMB grab, Shift/Ctrl wheel scaling,
//! `E` + mouse rotation, and laser beam draw assembly; plus `App` grab/wheel methods.
//! Non-guarantees: winit event dispatch or GPU rendering.

mod dual_editor;
mod hold;
mod input_gate;
mod laser;
mod math;

pub(super) use hold::DesktopHeldGrab;
#[cfg(test)]
pub(super) use input_gate::desktop_grab_may_start;
pub(super) use input_gate::{
    dash_requires_look_release, desktop_lens_scroll_steps_xy, desktop_wheel_mode,
    desktop_world_grab_button_held, escape_toggles_dash, has_any_modifier, is_shortcut_chord,
    DesktopWheelMode,
};
#[cfg(test)]
pub(super) use laser::build_desktop_laser_draw;
pub(super) use laser::{
    resolve_desktop_laser_draw, resolve_garden_desktop_laser_draw, DesktopLaserInput,
    GardenDesktopLaserInput,
};
pub(super) use math::{
    adjust_desktop_grab_local_distance, adjust_desktop_grab_uniform_scale,
    adjust_desktop_user_scale_uniform, apply_desktop_grab_mouse_rotate, desktop_grab_world_aim,
    grab_release_scale_commit_entries,
};
#[cfg(test)]
pub(super) use math::{desktop_grab_local_offset, sanitize_desktop_grab_rot};
