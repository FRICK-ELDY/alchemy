//! XR world Grab state, bimanual item/user scale math, stick grab manipulation, and
//! grip hysteresis helpers (#560 / s-697 / s-698).
//!
//! Guarantees: deterministic bimanual scale clamping, hysteresis grip transitions, and
//! fail-closed GrabGate selection.
//! Non-guarantees: OpenXR action polling or per-frame UI dispatch (see [`super::frame`]).

mod bimanual;
mod hold;

#[cfg(test)]
pub(super) use bimanual::xr_grab_release_scale_commit_entries;
pub(super) use bimanual::{
    opposite_hand, xr_grab_release_scale_command, XR_BIMANUAL_MIN_HAND_DIST,
};
pub use bimanual::{
    xr_bimanual_grab_scale_active, xr_bimanual_latch_update,
    xr_bimanual_uniform_scale_from_hand_dist, xr_floor_model_from_user_root, xr_user_scale_gate,
    xr_user_scale_uniform_from_hand_dist,
};
#[allow(unused_imports)] // Preserves pre-split `pub fn` visibility in binary crate.
pub use hold::adjust_grab_distance_continuous;
pub(super) use hold::{
    apply_stick_grab_manipulate, build_held_grab_state, grab_anchor_stage_pos, hand_index,
    mask_locomotion_sticks, resolve_active_aim_pose, resolve_held_grab_world_aim, select_grab_gate,
    write_grab_intent,
};
#[cfg(test)]
pub(super) use hold::{point_along_ray_clamped, MIN_GRAB_DISTANCE};
pub use hold::{update_grip_hysteresis, GrabGate, HeldGrabState};
