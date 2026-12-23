//! Desktop (LMB/RMB) and OpenXR (Trigger/Grip, Left/Right hand) input arbitration for
//! Unpacked `FormulaNode` spatial editing and `FluxTool` priority (s-914 / s-1058 / s-1060).
//!
//! Guarantees:
//! - When aiming at an Unpacked `FormulaNode` card, port, or 3D Bezier wire (or actively dragging
//!   a node/wire), world physical Grab and World UI clicks are suppressed so spatial node editing
//!   never conflicts with Grab or UIX.
//! - While `CommonToolKind::FluxTool` is equipped, Unpacked node/port/wire operations take strict
//!   priority over world Grab (and overlapping Inspector ref-grab on RMB / non-FluxTool opposite
//!   hand on XR Grip), primary LMB/Trigger on a `DataIn` port starts a pull-wire drag, primary
//!   LMB/Trigger on a node body selects the node, and RMB / Alt+LMB / XR Grip on a 3D Bezier wire
//!   executes one-action wire cutting.
//! - Outside Unpacked nodes/ports/wires (or when Packed / hidden / unequipped), normal world Grab
//!   and World UI run unhindered.
//! - OpenXR Left/Right hand arbitration tracks the owning hand independently for Grip node-move
//!   and Trigger wire-drag so the opposite hand cannot steal or corrupt an active gesture.
//!
//! Non-guarantees:
//! - Actual ray picking or EditProposal construction (see [`super::pick`] and [`super::interact`]).

#![forbid(unsafe_code)]

use crate::context_radial::HandSide;

/// Desktop RMB arbitration decision when the user presses RMB (s-914 / s-1058 / s-1060).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopRmbTarget {
    /// Start a Spatial Lens `HeldRefGrab` (highest priority when over an Inspector panel unless
    /// `FluxTool` is actively targeting an Unpacked node/port/wire).
    InspectorRefGrab,
    /// Start moving an Unpacked `FormulaNode` card (suppresses world Grab).
    DualEditorNodeMove,
    /// Disconnect an existing wire on an Unpacked `FormulaNode` input port (suppresses world Grab).
    DualEditorDisconnectPort,
    /// Cut an Unpacked 3D Bezier wire directly with `FluxTool` (s-1060; suppresses world Grab).
    DualEditorCutWire,
    /// Aiming at an Unpacked `FormulaNode` output port: suppress world Grab without starting move.
    DualEditorSuppressGrab,
    /// Fall through to normal world physical Grab.
    WorldGrab,
}

/// Desktop LMB arbitration decision when the user presses LMB (s-914 / s-1058 / s-1060).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopLmbTarget {
    /// Apply a Spatial Lens `HeldRefGrab` onto an Unpacked `FormulaNode` (Primary interact).
    DualEditorApplyHeldRef,
    /// Cut an Unpacked 3D Bezier wire via `FluxTool` + modifier (`Alt+LMB`; s-1060).
    DualEditorCutWire,
    /// Begin dragging a wire from an output port (or `DataIn` port when `FluxTool` is equipped).
    DualEditorWireDrag,
    /// Select an Unpacked `FormulaNode` with the equipped `FluxTool` (s-1058).
    FluxToolSelectNode,
    /// Fall through to Spatial Lens / Gizmo / World UI / normal LMB.
    PassThrough,
}

/// OpenXR per-hand Grip arbitration decision (s-914 / s-1058 / s-1060).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XrGripTarget {
    /// Start moving an Unpacked `FormulaNode` with this hand (suppresses world Grab).
    DualEditorNodeMove(HandSide),
    /// Aiming at an Unpacked `FormulaNode` port: suppress world Grab (input ports disconnect).
    DualEditorSuppressGrab(HandSide),
    /// Cut an Unpacked 3D Bezier wire directly with a `FluxTool`-equipped hand (s-1060).
    DualEditorCutWire(HandSide),
    /// Fall through to normal XR world physical Grab.
    WorldGrab,
    /// Blocked by higher-priority state (Dash, Context Radial, RefGrab, active DualEditor gesture).
    Blocked,
}

/// OpenXR per-hand Trigger arbitration decision (s-914 / s-1058 / s-1060).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XrTriggerTarget {
    /// Apply a held `s-905` `HeldRefGrab` onto an Unpacked `FormulaNode`.
    DualEditorApplyHeldRef(HandSide),
    /// Begin dragging a wire from an output port (or `DataIn` port when `FluxTool` is equipped).
    DualEditorWireDrag(HandSide),
    /// Select an Unpacked `FormulaNode` with the hand's equipped `FluxTool` (s-1058).
    FluxToolSelectNode(HandSide),
    /// Fall through to Spatial Lens / World UI / normal Trigger.
    PassThrough,
}

/// True when an active DualEditor gesture or hover hit must suppress world physical Grab.
#[cfg(test)]
#[inline]
pub const fn dual_editor_suppresses_world_grab(
    dual_editor_hit: bool,
    dual_editor_active: bool,
) -> bool {
    dual_editor_hit || dual_editor_active
}

/// Arbitrate a Desktop RMB press (legacy 5-arg wrapper delegating to [`arbitrate_desktop_rmb_with_wire`]).
#[cfg(test)]
#[inline]
pub const fn arbitrate_desktop_rmb(
    flux_tool_equipped: bool,
    inspector_ref_grab_hit: bool,
    dual_hit_is_body: bool,
    dual_hit_is_input_port: bool,
    dual_hit_is_output_port: bool,
) -> DesktopRmbTarget {
    arbitrate_desktop_rmb_with_wire(
        flux_tool_equipped,
        inspector_ref_grab_hit,
        dual_hit_is_body,
        dual_hit_is_input_port,
        dual_hit_is_output_port,
        false,
    )
}

/// Arbitrate a Desktop RMB press among Inspector `HeldRefGrab`, DualEditor node move / port
/// disconnect / 3D Bezier wire cut (`FluxTool` only) / output-port grab suppression, and normal
/// world physical Grab (s-914 / s-1058 / s-1060).
#[inline]
pub const fn arbitrate_desktop_rmb_with_wire(
    flux_tool_equipped: bool,
    inspector_ref_grab_hit: bool,
    dual_hit_is_body: bool,
    dual_hit_is_input_port: bool,
    dual_hit_is_output_port: bool,
    dual_hit_is_wire: bool,
) -> DesktopRmbTarget {
    let dual_hit_node_or_port =
        dual_hit_is_body || dual_hit_is_input_port || dual_hit_is_output_port;
    if flux_tool_equipped && (dual_hit_node_or_port || dual_hit_is_wire) {
        if dual_hit_is_input_port {
            return DesktopRmbTarget::DualEditorDisconnectPort;
        } else if dual_hit_is_body {
            return DesktopRmbTarget::DualEditorNodeMove;
        } else if dual_hit_is_output_port {
            return DesktopRmbTarget::DualEditorSuppressGrab;
        } else {
            return DesktopRmbTarget::DualEditorCutWire;
        }
    }
    if inspector_ref_grab_hit {
        DesktopRmbTarget::InspectorRefGrab
    } else if dual_hit_is_input_port {
        DesktopRmbTarget::DualEditorDisconnectPort
    } else if dual_hit_is_body {
        DesktopRmbTarget::DualEditorNodeMove
    } else if dual_hit_is_output_port {
        DesktopRmbTarget::DualEditorSuppressGrab
    } else {
        DesktopRmbTarget::WorldGrab
    }
}

/// Arbitrate a Desktop LMB press (legacy 6-arg wrapper delegating to [`arbitrate_desktop_lmb_with_flux`]).
#[cfg(test)]
#[inline]
pub const fn arbitrate_desktop_lmb(
    flux_tool_equipped: bool,
    lens_hit: bool,
    gizmo_captures: bool,
    holding_ref: bool,
    dual_hit_any: bool,
    dual_hit_is_output_port: bool,
) -> DesktopLmbTarget {
    arbitrate_desktop_lmb_with_flux(
        flux_tool_equipped,
        lens_hit,
        gizmo_captures,
        holding_ref,
        dual_hit_any,
        dual_hit_is_output_port,
        false,
        false,
        false,
    )
}

/// Arbitrate a Desktop LMB press among `HeldRefGrab` apply, `Alt+LMB` wire cut (`FluxTool`),
/// output/input-port wire drag (`DataIn` pull-drag requires `FluxTool`), `FluxTool` node
/// selection, and normal pass-through (s-914 / s-1058 / s-1060).
#[allow(clippy::too_many_arguments)]
#[inline]
pub const fn arbitrate_desktop_lmb_with_flux(
    flux_tool_equipped: bool,
    lens_hit: bool,
    gizmo_captures: bool,
    holding_ref: bool,
    dual_hit_any: bool,
    dual_hit_is_output_port: bool,
    dual_hit_is_data_input_port: bool,
    dual_hit_is_wire: bool,
    alt_modifier: bool,
) -> DesktopLmbTarget {
    if lens_hit || gizmo_captures {
        return DesktopLmbTarget::PassThrough;
    }
    if holding_ref && dual_hit_any {
        return DesktopLmbTarget::DualEditorApplyHeldRef;
    }
    if !holding_ref && flux_tool_equipped && alt_modifier && dual_hit_is_wire && !dual_hit_any {
        return DesktopLmbTarget::DualEditorCutWire;
    }
    if !holding_ref
        && (dual_hit_is_output_port || (flux_tool_equipped && dual_hit_is_data_input_port))
    {
        return DesktopLmbTarget::DualEditorWireDrag;
    }
    if !holding_ref && flux_tool_equipped && dual_hit_any {
        return DesktopLmbTarget::FluxToolSelectNode;
    }
    DesktopLmbTarget::PassThrough
}

/// Arbitrate OpenXR Grip rising edges (legacy 10-arg wrapper delegating to [`arbitrate_xr_grip_with_wire`]).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
#[inline]
pub const fn arbitrate_xr_grip(
    blocked_by_ui: bool,
    active_dual_hand: Option<HandSide>,
    right_flux_equipped: bool,
    right_rising: bool,
    right_hits_dual_body: bool,
    right_hits_dual_port: bool,
    left_flux_equipped: bool,
    left_rising: bool,
    left_hits_dual_body: bool,
    left_hits_dual_port: bool,
) -> XrGripTarget {
    arbitrate_xr_grip_with_wire(
        blocked_by_ui,
        active_dual_hand,
        right_flux_equipped,
        right_rising,
        right_hits_dual_body,
        right_hits_dual_port,
        false,
        left_flux_equipped,
        left_rising,
        left_hits_dual_body,
        left_hits_dual_port,
        false,
    )
}

/// Arbitrate OpenXR Grip rising edges across Right and Left hands including `FluxTool` 3D Bezier
/// wire cutting (s-914 / s-1058 / s-1060).
#[allow(clippy::too_many_arguments)]
#[inline]
pub const fn arbitrate_xr_grip_with_wire(
    blocked_by_ui: bool,
    active_dual_hand: Option<HandSide>,
    right_flux_equipped: bool,
    right_rising: bool,
    right_hits_dual_body: bool,
    right_hits_dual_port: bool,
    right_hits_dual_wire: bool,
    left_flux_equipped: bool,
    left_rising: bool,
    left_hits_dual_body: bool,
    left_hits_dual_port: bool,
    left_hits_dual_wire: bool,
) -> XrGripTarget {
    if blocked_by_ui || active_dual_hand.is_some() {
        return XrGripTarget::Blocked;
    }
    // Pass 1: FluxTool-equipped hands targeting an Unpacked node/port/wire take strict priority.
    if right_flux_equipped && right_rising && right_hits_dual_body {
        return XrGripTarget::DualEditorNodeMove(HandSide::Right);
    }
    if right_flux_equipped && right_rising && right_hits_dual_port {
        return XrGripTarget::DualEditorSuppressGrab(HandSide::Right);
    }
    if right_flux_equipped && right_rising && right_hits_dual_wire {
        return XrGripTarget::DualEditorCutWire(HandSide::Right);
    }
    if left_flux_equipped && left_rising && left_hits_dual_body {
        return XrGripTarget::DualEditorNodeMove(HandSide::Left);
    }
    if left_flux_equipped && left_rising && left_hits_dual_port {
        return XrGripTarget::DualEditorSuppressGrab(HandSide::Left);
    }
    if left_flux_equipped && left_rising && left_hits_dual_wire {
        return XrGripTarget::DualEditorCutWire(HandSide::Left);
    }
    // Pass 2: Unequipped hands targeting an Unpacked node/port (Right then Left).
    if right_rising && right_hits_dual_body {
        return XrGripTarget::DualEditorNodeMove(HandSide::Right);
    }
    if right_rising && right_hits_dual_port {
        return XrGripTarget::DualEditorSuppressGrab(HandSide::Right);
    }
    if left_rising && left_hits_dual_body {
        return XrGripTarget::DualEditorNodeMove(HandSide::Left);
    }
    if left_rising && left_hits_dual_port {
        return XrGripTarget::DualEditorSuppressGrab(HandSide::Left);
    }
    XrGripTarget::WorldGrab
}

/// Arbitrate OpenXR Trigger rising edge (legacy 7-arg wrapper delegating to [`arbitrate_xr_trigger_with_flux`]).
#[cfg(test)]
#[inline]
pub const fn arbitrate_xr_trigger(
    active_hand: Option<HandSide>,
    hand_flux_equipped: bool,
    lens_hit: bool,
    gizmo_captures: bool,
    holding_ref: bool,
    dual_hit_any: bool,
    dual_hit_is_output_port: bool,
) -> XrTriggerTarget {
    arbitrate_xr_trigger_with_flux(
        active_hand,
        hand_flux_equipped,
        lens_hit,
        gizmo_captures,
        holding_ref,
        dual_hit_any,
        dual_hit_is_output_port,
        false,
    )
}

/// Arbitrate OpenXR Trigger rising edge for `active_hand` between `HeldRefGrab` apply,
/// output/input-port wire drag (`DataIn` pull-drag requires `FluxTool`), `FluxTool` node
/// selection, and normal pass-through (s-914 / s-1058 / s-1060).
#[allow(clippy::too_many_arguments)]
#[inline]
pub const fn arbitrate_xr_trigger_with_flux(
    active_hand: Option<HandSide>,
    hand_flux_equipped: bool,
    lens_hit: bool,
    gizmo_captures: bool,
    holding_ref: bool,
    dual_hit_any: bool,
    dual_hit_is_output_port: bool,
    dual_hit_is_data_input_port: bool,
) -> XrTriggerTarget {
    let Some(hand) = active_hand else {
        return XrTriggerTarget::PassThrough;
    };
    if lens_hit || gizmo_captures {
        return XrTriggerTarget::PassThrough;
    }
    if holding_ref && dual_hit_any {
        return XrTriggerTarget::DualEditorApplyHeldRef(hand);
    }
    if !holding_ref
        && (dual_hit_is_output_port || (hand_flux_equipped && dual_hit_is_data_input_port))
    {
        return XrTriggerTarget::DualEditorWireDrag(hand);
    }
    if !holding_ref && hand_flux_equipped && dual_hit_any {
        return XrTriggerTarget::FluxToolSelectNode(hand);
    }
    XrTriggerTarget::PassThrough
}
