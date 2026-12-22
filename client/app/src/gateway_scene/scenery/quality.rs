//! Quality policy, progressive stage order, and transfer/residency ceilings for optional garden
//! scenery (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Fixes the progressive enhancement order strictly to `SkyGradient -> DistantScenery -> Particles`.
//! - Collapses immediately to [`GardenSceneryMode::MinimalStatic`] whenever `lightweight_display`
//!   or `reduced_motion` is enabled, or when performance budget enforcement downgrades scenery.
//! - Declares compile-time ceilings for per-frame GPU upload bytes and resident scenery memory.
//!
//! Non-guarantees:
//! - Real-time backdrop blur or external network asset streaming.

#![forbid(unsafe_code)]

/// Maximum number of optional distant scenery objects (pre-bounded for fixed GPU/CPU residency).
pub const MAX_DISTANT_OBJECTS: usize = 16;

/// Maximum number of optional dawn particles (rendered in a single instanced draw call).
pub const MAX_PARTICLES: usize = 48;

/// Maximum GPU upload bytes permitted for optional scenery per frame (chunked staging ceiling).
pub const MAX_SCENERY_UPLOAD_BYTES_PER_FRAME: usize = 1024;

/// Maximum resident bytes permitted for optional scenery CPU/GPU staging combined (16 KiB).
pub const MAX_SCENERY_RESIDENT_BYTES: usize = 16 * 1024;

/// Stable staged resource IDs registered with `GardenHandoffController::try_commit_staged_resource`.
pub const SCENERY_SKY_RESOURCE_ID: u64 = 1;
pub const SCENERY_DISTANT_RESOURCE_ID: u64 = 2;
pub const SCENERY_PARTICLES_RESOURCE_ID: u64 = 3;

/// User display preferences relevant to optional garden scenery (from `DashState` / `OnboardingPrefs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct GardenQualityPrefs {
    /// Pre-auth / Settings lightweight display toggle (`s-987`).
    pub lightweight_display: bool,
    /// Pre-auth / Settings / env reduced-motion toggle (`s-983` / `s-987`).
    pub reduced_motion: bool,
}

impl GardenQualityPrefs {
    /// Resolve the active scenery mode from display preferences and budget downgrade status.
    #[inline]
    pub const fn resolve_mode(self, budget_downgraded: bool) -> GardenSceneryMode {
        if self.lightweight_display || self.reduced_motion || budget_downgraded {
            GardenSceneryMode::MinimalStatic
        } else {
            GardenSceneryMode::Enhanced
        }
    }
}

/// Active rendering mode for optional garden scenery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GardenSceneryMode {
    /// Minimal static garden only: base dawn sky + interactive crystal/islands/bridge, 0 optional scenery.
    #[default]
    MinimalStatic,
    /// Progressive enhancement enabled: sky gradient -> distant scenery -> particles.
    Enhanced,
}

/// Strict progressive enhancement stages for optional garden scenery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SceneryStage {
    /// Stage 1: richer multi-band dawn sky gradient parameters.
    SkyGradient = 0,
    /// Stage 2: distant floating silhouettes and horizon spires.
    DistantScenery = 1,
    /// Stage 3: gently drifting dawn light particles (1 instanced draw call).
    Particles = 2,
}

impl SceneryStage {
    /// Ordered sequence in which optional scenery stages are prepared and applied.
    pub const ORDERED: [Self; 3] = [Self::SkyGradient, Self::DistantScenery, Self::Particles];

    /// Stable resource identifier for `GardenHandoffController` bounded slot tracking.
    #[inline]
    pub const fn resource_id(self) -> u64 {
        match self {
            Self::SkyGradient => SCENERY_SKY_RESOURCE_ID,
            Self::DistantScenery => SCENERY_DISTANT_RESOURCE_ID,
            Self::Particles => SCENERY_PARTICLES_RESOURCE_ID,
        }
    }
}
