//! OpenXR action profile bindings and per-frame pose location helpers for wgpu XR session.
//!
//! Guarantees: interaction profile bindings for simple_controller, Oculus Touch, and Valve Index
//! (using `/squeeze/force` on Index to avoid capacitive touch false grabs; #560).
//! Non-guarantees: session lifecycle or GPU rendering (see [`super::loop_run`] and [`super::render`]).

use anyhow::Result;
use openxr as xr;

use super::super::input::openxr_pose_to_isometry;

pub(super) fn locate_aim(
    aim: &xr::Space,
    stage: &xr::Space,
    time: xr::Time,
) -> Option<(glam::Vec3, glam::Quat)> {
    let Ok(l) = aim.locate(stage, time) else {
        return None;
    };
    if l.location_flags
        .contains(xr::SpaceLocationFlags::POSITION_VALID)
        && l.location_flags
            .contains(xr::SpaceLocationFlags::ORIENTATION_VALID)
    {
        Some(openxr_pose_to_isometry(l.pose))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)] // OpenXR profile bindings need each Action handle.
pub(super) fn suggest_bindings(
    xr_instance: &xr::Instance,
    menu_action: &xr::Action<bool>,
    context_action: &xr::Action<bool>,
    select_action: &xr::Action<bool>,
    trigger_action: &xr::Action<f32>,
    grab_action: &xr::Action<f32>,
    aim_action: &xr::Action<xr::Posef>,
    thumbstick_action: &xr::Action<xr::Vector2f>,
) -> Result<()> {
    // simple_controller: Context and Grip Grab non-guaranteed (no second face button or /input/squeeze; #560).
    xr_instance.suggest_interaction_profile_bindings(
        xr_instance.string_to_path("/interaction_profiles/khr/simple_controller")?,
        &[
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/left/input/menu/click")?,
            ),
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/right/input/menu/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/left/input/select/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/right/input/select/click")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/left/input/aim/pose")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/right/input/aim/pose")?,
            ),
        ],
    )?;
    // Resonite-aligned: A = Dash, B/Y = Context, trigger = Primary (x00ce).
    let _ = xr_instance.suggest_interaction_profile_bindings(
        xr_instance.string_to_path("/interaction_profiles/oculus/touch_controller")?,
        &[
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/left/input/menu/click")?,
            ),
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/right/input/a/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/right/input/b/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/left/input/y/click")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/left/input/trigger/value")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/right/input/trigger/value")?,
            ),
            // Oculus Touch: physical analog grip button (0.0 at rest, 1.0 pressed).
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/left/input/squeeze/value")?,
            ),
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/right/input/squeeze/value")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/left/input/aim/pose")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/right/input/aim/pose")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/left/input/thumbstick")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/right/input/thumbstick")?,
            ),
        ],
    );
    let _ = xr_instance.suggest_interaction_profile_bindings(
        xr_instance.string_to_path("/interaction_profiles/valve/index_controller")?,
        &[
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/left/input/a/click")?,
            ),
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/right/input/a/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/left/input/b/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/right/input/b/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/left/input/trigger/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/right/input/trigger/click")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/left/input/trigger/value")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/right/input/trigger/value")?,
            ),
            // Valve Index: /squeeze/value is capacitive finger-touch (often >=0.7 simply
            // while holding the controller); use /squeeze/force for intentional grip (#560).
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/left/input/squeeze/force")?,
            ),
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/right/input/squeeze/force")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/left/input/aim/pose")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/right/input/aim/pose")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/left/input/thumbstick")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/right/input/thumbstick")?,
            ),
        ],
    );
    Ok(())
}
