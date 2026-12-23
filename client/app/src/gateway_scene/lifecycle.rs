//! Visibility and lifecycle rules for the client-local onboarding garden (s-981).
//!
//! Guarantees:
//! - Decides garden visibility purely from local session/enter flags, independent of shared-world
//!   `SceneGpu::empty_shell`.
//! - Guarantees 0 garden draw calls while Join / Host is in progress, room bind is pending, or a
//!   room session is joined.
//! - Automatically restores garden visibility when Join / Host fails or after Leave.
//!
//! Non-guarantees:
//! - Shared-world `empty_shell` remount lifecycle (owned by `scene/shared_state/remount.rs`).

#![forbid(unsafe_code)]

/// Pure input snapshot used to decide whether the local onboarding garden should render this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardenVisibilityInput {
    /// True while a Join / Host enter transition is in progress (`DashState::room.session_enter_active`).
    pub session_enter_active: bool,
    /// True while joined to a room (`DashState::room.worlds_in_room` or `AuthGate::is_joined`).
    pub in_room: bool,
    /// True while deferred room-bus binding is pending after Join / Host.
    pub pending_room_bind: bool,
}

/// Outcome of attempting to render the local onboarding garden for one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenRenderOutcome {
    /// Garden rendered (dawn sky + bundled simple shapes) with the reported draw call count.
    Drawn { draw_calls: usize },
    /// Garden hidden because Join / Host is active or the user is in a room (0 garden draws).
    SkippedHidden,
    /// Garden GPU initialization failed; caller falls back to lightweight clear + menu.
    FallbackBackground,
}

/// Per-frame parameters passed from the Desktop surface to [`crate::gateway_scene::GatewaySceneRenderer`].
#[derive(Clone, Copy, Debug)]
pub struct GardenFrameInput {
    pub phase: super::handoff::GardenLifecyclePhase,
    pub generation: super::handoff::GardenGeneration,
    pub visibility: GardenVisibilityInput,
    pub camera: super::locomotion::GardenCameraSpec,
    pub visual: super::state::GardenVisualState,
}

impl GardenVisibilityInput {
    /// True when room entry or a joined room session is active (garden must stay hidden).
    #[inline]
    pub const fn is_entering_or_in_room(self) -> bool {
        self.session_enter_active || self.in_room || self.pending_room_bind
    }
}

/// Return `true` iff the client-local garden should render behind the menu on this frame.
#[inline]
pub const fn should_render_garden(input: GardenVisibilityInput) -> bool {
    !input.is_entering_or_in_room()
}
