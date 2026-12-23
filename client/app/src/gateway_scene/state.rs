//! Pure state types, visual cache key, and input priority gate for `gateway_scene` (s-982 / s-983).
//!
//! Guarantees:
//! - Encodes all discrete and continuous visual parameters (including crystal drag coordinates)
//!   into a deterministic `Eq` [`GardenVisualCacheKey`] so GPU uniform updates never miss a drag
//!   frame and stay zero-upload when idle.
//! - Prioritizes Dash menus, text inputs / IME, modals, and active warnings over garden input via
//!   [`GardenInputGate`].
//!
//! Non-guarantees:
//! - Pointer/keyboard transition logic (see `interaction.rs`) or 3D ray picking (`hit_test.rs`).

#![forbid(unsafe_code)]

/// Number of bridge scaffolds placed sequentially between the near and far islands (s-983).
pub const BRIDGE_SCAFFOLD_COUNT: u8 = 4;

/// Discrete progression phase of the client-local crystal-to-pedestal bridge experience (s-982 / s-983).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GardenTouchPhase {
    /// Initial state: crystal hovers at its resting spot on the near island; no scaffold yet.
    #[default]
    Idle,
    /// Crystal selected / touched once: the first scaffold appears and the pedestal invites placement.
    FirstScaffoldSpawned,
    /// Crystal placed on the pedestal: bridge scaffolds are appearing sequentially (`1..=BRIDGE_SCAFFOLD_COUNT`).
    BridgeBuilding { built_scaffolds: u8 },
    /// All bridge scaffolds are in place and the far island beacon is lit.
    BridgeComplete,
}

impl GardenTouchPhase {
    /// Number of bridge scaffolds currently visible (`0..=BRIDGE_SCAFFOLD_COUNT`).
    #[inline]
    pub const fn visible_scaffolds(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::FirstScaffoldSpawned => 1,
            Self::BridgeBuilding { built_scaffolds } => {
                if built_scaffolds > BRIDGE_SCAFFOLD_COUNT {
                    BRIDGE_SCAFFOLD_COUNT
                } else {
                    built_scaffolds
                }
            }
            Self::BridgeComplete => BRIDGE_SCAFFOLD_COUNT,
        }
    }

    /// True when the crystal is seated on the pedestal (`BridgeBuilding` or `BridgeComplete`).
    #[inline]
    pub const fn is_crystal_placed(self) -> bool {
        matches!(self, Self::BridgeBuilding { .. } | Self::BridgeComplete)
    }

    /// True when the bridge is completely built and the far beacon is lit.
    #[inline]
    pub const fn is_complete(self) -> bool {
        matches!(self, Self::BridgeComplete)
    }
}

/// Deterministic equality key for GPU uniform buffer cache invalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardenVisualCacheKey {
    flags: u16,
    drag_pos_bits: Option<[u32; 3]>,
}

/// Pure visual state snapshot passed from [`super::interaction::GardenInteractionState`] into
/// CPU scene layout and GPU uniform caching.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GardenVisualState {
    pub phase: GardenTouchPhase,
    pub hovered: bool,
    pub pedestal_hovered: bool,
    pub pressed: bool,
    pub dragging: bool,
    pub keyboard_focused: bool,
    pub reduced_motion: bool,
    /// World-space crystal position while actively dragged (`None` when not dragging).
    pub drag_world_pos: Option<[f32; 3]>,
}

impl GardenVisualState {
    /// Build a deterministic `Eq` key covering phase, highlight flags, and drag coordinates.
    #[inline]
    pub fn cache_key(self) -> GardenVisualCacheKey {
        let phase_code: u16 = match self.phase {
            GardenTouchPhase::Idle => 0,
            GardenTouchPhase::FirstScaffoldSpawned => 1,
            GardenTouchPhase::BridgeBuilding { built_scaffolds } => {
                2 + u16::from(built_scaffolds.min(BRIDGE_SCAFFOLD_COUNT))
            }
            GardenTouchPhase::BridgeComplete => 2 + u16::from(BRIDGE_SCAFFOLD_COUNT) + 1,
        };
        let flags = phase_code
            | ((self.hovered as u16) << 4)
            | ((self.pedestal_hovered as u16) << 5)
            | ((self.pressed as u16) << 6)
            | ((self.dragging as u16) << 7)
            | ((self.keyboard_focused as u16) << 8)
            | ((self.reduced_motion as u16) << 9);
        let drag_pos_bits = if self.dragging {
            self.drag_world_pos
                .map(|p| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()])
        } else {
            None
        };
        GardenVisualCacheKey {
            flags,
            drag_pos_bits,
        }
    }
}

/// Dedicated unobstructed viewport region where garden pointer interaction is permitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenInteractiveRegion {
    /// Full logical canvas width in dp.
    pub canvas_w: f32,
    /// Full logical canvas height in dp.
    pub canvas_h: f32,
    /// Dedicated garden sub-rectangle `[x, y, w, h]` in logical dp (top-left origin).
    pub rect: [f32; 4],
    /// Active garden camera specification matching `GardenFrameInput::camera`.
    pub camera: super::locomotion::GardenCameraSpec,
}

/// Priority gate ensuring menus, text inputs, modals, and warnings always win over garden input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardenInputGate {
    /// True when `should_render_garden` is true for the current frame.
    pub garden_visible: bool,
    /// True when `GatewaySceneRenderer` initialized its GPU pipelines (not in fallback mode).
    pub renderer_ready: bool,
    /// True when Desktop currently owns user input (`DesktopRole::owns_input`).
    pub owns_input: bool,
    /// True when Dash overlay is open.
    pub dash_open: bool,
    /// True when Dash is specifically showing the primary Welcome view (with dedicated garden rect).
    pub welcome_active: bool,
    /// True when any modal/popup is open (Report dialog, ToS re-consent, mic menu, session enter).
    pub modal_active: bool,
    /// True when any text input field or OS IME composition is active (Dash or Spatial Lens).
    pub text_input_active: bool,
    /// True when an actionable connection warning (`OperatorMismatch` / cleartext remote warning) is shown.
    pub warning_active: bool,
    /// True when Context Radial is open.
    pub context_radial_open: bool,
    /// True when Desktop mouse-look cursor capture is active.
    pub look_captured: bool,
}

impl GardenInputGate {
    /// Return `true` iff 2D pointer/keyboard garden interaction is allowed right now.
    #[inline]
    pub const fn allows_interaction(&self) -> bool {
        self.garden_visible
            && self.renderer_ready
            && self.owns_input
            && (!self.dash_open || self.welcome_active)
            && !self.modal_active
            && !self.text_input_active
            && !self.warning_active
            && !self.context_radial_open
            && !self.look_captured
    }

    /// Return `true` iff Desktop first-person 3D laser grab in the local garden is allowed (s-1034).
    #[inline]
    pub const fn allows_laser_grab(&self) -> bool {
        self.garden_visible
            && self.renderer_ready
            && self.owns_input
            && !self.dash_open
            && !self.modal_active
            && !self.text_input_active
            && !self.warning_active
            && !self.context_radial_open
            && self.look_captured
    }

    /// Return `true` when either 2D pointer/keyboard or first-person 3D laser interaction is allowed.
    #[inline]
    pub const fn allows_any_interaction(&self) -> bool {
        self.allows_interaction() || self.allows_laser_grab()
    }
}

/// Logical keyboard actions routed to the onboarding garden when allowed by [`GardenInputGate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenKey {
    /// `Tab` / `Shift+Tab`: toggle keyboard focus between Welcome primary CTA and garden.
    FocusToggle,
    /// `Enter` / `Space` while focused: select crystal -> place on pedestal -> reset.
    Activate,
    /// `R` / `Backspace` while focused: explicitly reset to `Idle` and release any drag.
    Reset,
}

/// Result of attempting to route a pointer click/release to the garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenPointerOutcome {
    /// Pointer event hit/belonged to the crystal, pedestal, or active drag and was consumed.
    Consumed { phase_changed: bool },
    /// Pointer event did not belong to the garden; caller continues normal handling.
    Ignored,
}

/// Result of attempting to route a keyboard key to the garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenKeyOutcome {
    /// Key was consumed by the garden (never leaks into connect / look-capture / shared edit).
    Consumed { phase_changed: bool },
    /// Key was not consumed by the garden; caller continues normal handling.
    Ignored,
}
