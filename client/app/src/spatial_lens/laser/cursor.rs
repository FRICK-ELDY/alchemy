//! Context-sensitive 3D laser tip cursor kind, color, and distance-scaled radius.
//!
//! Guarantees: finite positive tip radius for any distance input (including NaN/negative).
//! Non-guarantees: mesh generation or GPU submission.

/// Base radius of the 3D laser tip cursor at reference distance (meters · #556).
const BASE_LASER_CURSOR_RADIUS: f32 = 0.010;
const CURSOR_REF_DISTANCE_M: f32 = 1.5;

/// Context-sensitive hover category for the laser tip cursor (#556).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaserCursorKind {
    /// Open-air / non-interactive surface.
    #[default]
    Default,
    /// Hovering or holding a grabbable world object.
    Grab,
    /// Hovering an interactive UI button, tab, row, or radial item.
    Interaction,
    /// Hovering a text input field, virtual keyboard, or IME candidate strip.
    Text,
    /// Hovering or dragging a scrollbar / slider control.
    Slider,
    /// Pointing at an entity or Inspector control currently soft-leased by another peer (S10).
    PeerLocked,
    /// Holding a grabbed `EntityRef` / `ComponentRef` token ready for Primary interact apply (s-905).
    RefGrab,
}

impl LaserCursorKind {
    /// Relative size multiplier applied to the tip cursor mesh (#556).
    #[must_use]
    pub const fn size_multiplier(self) -> f32 {
        match self {
            Self::Default => 1.0,
            Self::Interaction => 1.35,
            Self::Grab => 1.75,
            Self::Text => 0.75,
            Self::Slider => 1.5,
            Self::PeerLocked => 1.6,
            Self::RefGrab => 1.55,
        }
    }

    /// RGBA color for the tip cursor mesh so hover state is immediately readable.
    #[must_use]
    pub const fn color(self) -> [f32; 4] {
        match self {
            Self::Default => [0.15, 0.95, 1.0, 1.0],
            Self::Grab => [1.0, 0.68, 0.18, 1.0],
            Self::Interaction => [0.75, 1.0, 1.0, 1.0],
            Self::Text => [0.45, 1.0, 0.72, 1.0],
            Self::Slider => [1.0, 0.92, 0.35, 1.0],
            Self::PeerLocked => [1.0, 0.35, 0.12, 1.0],
            Self::RefGrab => [0.35, 0.95, 0.65, 1.0],
        }
    }

    /// World-space cursor radius at `distance_m` from muzzle to tip.
    #[must_use]
    pub fn tip_radius(self, distance_m: f32) -> f32 {
        let dist_scale = if distance_m.is_finite() && distance_m > 0.0 {
            (distance_m / CURSOR_REF_DISTANCE_M).clamp(0.6, 4.0)
        } else {
            1.0
        };
        BASE_LASER_CURSOR_RADIUS * dist_scale * self.size_multiplier()
    }
}
