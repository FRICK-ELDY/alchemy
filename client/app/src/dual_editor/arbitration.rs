//! Desktop (LMB/RMB) and OpenXR (Trigger/Grip, Left/Right hand) input arbitration for
//! Unpacked `FormulaNode` spatial editing and `FluxTool` priority (s-914 / s-1058).
//!
//! Guarantees:
//! - When aiming at an Unpacked `FormulaNode` card or port (or actively dragging a node/wire),
//!   world physical Grab and World UI clicks are suppressed so spatial node editing never
//!   conflicts with Grab or UIX.
//! - While `CommonToolKind::FluxTool` is equipped, Unpacked node/port operations take strict
//!   priority over world Grab (and overlapping Inspector ref-grab on RMB / non-FluxTool opposite
//!   hand on XR Grip), and primary LMB/Trigger on a node body selects the node for `FluxTool`.
//! - Outside Unpacked nodes/ports (or when Packed / hidden / unequipped), normal world Grab and
//!   World UI run unhindered.
//! - OpenXR Left/Right hand arbitration tracks the owning hand independently for Grip node-move
//!   and Trigger wire-drag so the opposite hand cannot steal or corrupt an active gesture.
//!
//! Non-guarantees:
//! - Actual ray picking or EditProposal construction (see [`super::pick`] and [`super::interact`]).

#![forbid(unsafe_code)]

use crate::context_radial::HandSide;

/// Desktop RMB arbitration decision when the user presses RMB (s-914 / s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopRmbTarget {
    /// Start a Spatial Lens `HeldRefGrab` (highest priority when over an Inspector panel unless
    /// `FluxTool` is actively targeting an Unpacked node/port).
    InspectorRefGrab,
    /// Start moving an Unpacked `FormulaNode` card (suppresses world Grab).
    DualEditorNodeMove,
    /// Disconnect an existing wire on an Unpacked `FormulaNode` input port (suppresses world Grab).
    DualEditorDisconnectPort,
    /// Aiming at an Unpacked `FormulaNode` output port: suppress world Grab without starting move.
    DualEditorSuppressGrab,
    /// Fall through to normal world physical Grab.
    WorldGrab,
}

/// Desktop LMB arbitration decision when the user presses LMB (s-914 / s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopLmbTarget {
    /// Apply a Spatial Lens `HeldRefGrab` onto an Unpacked `FormulaNode` (Primary interact).
    DualEditorApplyHeldRef,
    /// Begin dragging a wire from an Unpacked `FormulaNode` output port.
    DualEditorWireDrag,
    /// Select an Unpacked `FormulaNode` with the equipped `FluxTool` (s-1058).
    FluxToolSelectNode,
    /// Fall through to Spatial Lens / Gizmo / World UI / normal LMB.
    PassThrough,
}

/// OpenXR per-hand Grip arbitration decision (s-914 / s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XrGripTarget {
    /// Start moving an Unpacked `FormulaNode` with this hand (suppresses world Grab).
    DualEditorNodeMove(HandSide),
    /// Aiming at an Unpacked `FormulaNode` port: suppress world Grab (input ports disconnect).
    DualEditorSuppressGrab(HandSide),
    /// Fall through to normal XR world physical Grab.
    WorldGrab,
    /// Blocked by higher-priority state (Dash, Context Radial, RefGrab, active DualEditor gesture).
    Blocked,
}

/// OpenXR per-hand Trigger arbitration decision (s-914 / s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XrTriggerTarget {
    /// Apply a held `s-905` `HeldRefGrab` onto an Unpacked `FormulaNode`.
    DualEditorApplyHeldRef(HandSide),
    /// Begin dragging a wire from an Unpacked `FormulaNode` output port with this hand.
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

/// Arbitrate a Desktop RMB press among Inspector `HeldRefGrab`, DualEditor node move / port
/// disconnect / output-port grab suppression, and normal world physical Grab (s-914 / s-1058).
///
/// When `flux_tool_equipped` is `true` and the ray hits an Unpacked node or port, spatial node
/// manipulation takes priority over both `InspectorRefGrab` and `WorldGrab`. Outside Unpacked
/// nodes/ports (or when unequipped), existing arbitration applies unchanged.
#[inline]
pub const fn arbitrate_desktop_rmb(
    flux_tool_equipped: bool,
    inspector_ref_grab_hit: bool,
    dual_hit_is_body: bool,
    dual_hit_is_input_port: bool,
    dual_hit_is_output_port: bool,
) -> DesktopRmbTarget {
    let dual_hit_any = dual_hit_is_body || dual_hit_is_input_port || dual_hit_is_output_port;
    if flux_tool_equipped && dual_hit_any {
        if dual_hit_is_input_port {
            return DesktopRmbTarget::DualEditorDisconnectPort;
        } else if dual_hit_is_body {
            return DesktopRmbTarget::DualEditorNodeMove;
        } else {
            return DesktopRmbTarget::DualEditorSuppressGrab;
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

/// Arbitrate a Desktop LMB press among `HeldRefGrab` apply on a `FormulaNode`, output-port
/// wire drag, `FluxTool` node selection, and normal pass-through (s-914 / s-1058).
#[inline]
pub const fn arbitrate_desktop_lmb(
    flux_tool_equipped: bool,
    lens_hit: bool,
    gizmo_captures: bool,
    holding_ref: bool,
    dual_hit_any: bool,
    dual_hit_is_output_port: bool,
) -> DesktopLmbTarget {
    if lens_hit || gizmo_captures {
        return DesktopLmbTarget::PassThrough;
    }
    if holding_ref && dual_hit_any {
        return DesktopLmbTarget::DualEditorApplyHeldRef;
    }
    if !holding_ref && dual_hit_is_output_port {
        return DesktopLmbTarget::DualEditorWireDrag;
    }
    if !holding_ref && flux_tool_equipped && dual_hit_any {
        return DesktopLmbTarget::FluxToolSelectNode;
    }
    DesktopLmbTarget::PassThrough
}

/// Arbitrate OpenXR Grip rising edges across Right and Left hands so DualEditor node-move and
/// port hits never conflict with world Grab (s-914 / s-1058).
///
/// Hands with `FluxTool` equipped are checked first (Right then Left) before unequipped hands
/// (Right then Left) so an equipped `FluxTool` hand takes priority for spatial node manipulation.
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
    if blocked_by_ui || active_dual_hand.is_some() {
        return XrGripTarget::Blocked;
    }
    // Pass 1: FluxTool-equipped hands targeting an Unpacked node/port take strict priority.
    if right_flux_equipped && right_rising && right_hits_dual_body {
        return XrGripTarget::DualEditorNodeMove(HandSide::Right);
    }
    if right_flux_equipped && right_rising && right_hits_dual_port {
        return XrGripTarget::DualEditorSuppressGrab(HandSide::Right);
    }
    if left_flux_equipped && left_rising && left_hits_dual_body {
        return XrGripTarget::DualEditorNodeMove(HandSide::Left);
    }
    if left_flux_equipped && left_rising && left_hits_dual_port {
        return XrGripTarget::DualEditorSuppressGrab(HandSide::Left);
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

/// Arbitrate OpenXR Trigger rising edge for `active_hand` between `HeldRefGrab` apply,
/// output-port wire drag, `FluxTool` node selection, and normal pass-through (s-914 / s-1058).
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
    let Some(hand) = active_hand else {
        return XrTriggerTarget::PassThrough;
    };
    if lens_hit || gizmo_captures {
        return XrTriggerTarget::PassThrough;
    }
    if holding_ref && dual_hit_any {
        return XrTriggerTarget::DualEditorApplyHeldRef(hand);
    }
    if !holding_ref && dual_hit_is_output_port {
        return XrTriggerTarget::DualEditorWireDrag(hand);
    }
    if !holding_ref && hand_flux_equipped && dual_hit_any {
        return XrTriggerTarget::FluxToolSelectNode(hand);
    }
    XrTriggerTarget::PassThrough
}
