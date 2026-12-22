//! Unified lifecycle and handoff controller for the client-local onboarding garden (s-984).
//!
//! Guarantees:
//! - Unifies garden input, rendering, and transient resource switching across async boot restore
//!   completion, room entry waiting, cancellation, failure, Live, Leave, Rejoin, Logout, operator
//!   endpoint switch, and application shutdown under a single state machine ([`GardenLifecyclePhase`])
//!   and monotonic [`GardenGeneration`].
//! - Releases any in-progress crystal grab/hover/focus immediately on [`GardenHandoffEvent::BootRestoreSucceeded`]
//!   before Home (`MainHub`) becomes active, and stops all garden input the instant room entry begins.
//! - Rejects late-arriving garden staged resources or stale input tagged with a prior
//!   [`GardenGeneration`] (or while non-`Active`), so stale garden assets or inputs never leak into
//!   a shared room or a subsequent pre-room session.
//! - Bounds transient staged resource slots (`MAX_GARDEN_STAGED_RESOURCES`) and clears them on every
//!   handoff boundary so repeated enter/leave/logout cycles never grow memory or resource counts.
//! - Keeps garden lifecycle completely isolated from shared `SceneStore`, `UndoStack`, room Save,
//!   and shared-world `remount_generation`.
//!
//! Non-guarantees:
//! - Modifying auth, Manifest verification, Live detection, or shared Save/Undo contracts.
//! - XR hotswitch garden handoff (s-995).

#![forbid(unsafe_code)]

use super::interaction::GardenInteractionState;
use super::lifecycle::{should_render_garden, GardenVisibilityInput};

/// Maximum number of client-local staged garden resources tracked per active generation.
///
/// Pre-bounded so repeated pre-room/in-room cycles never cause unbounded resource growth
/// (prepares a fixed ceiling for optional scenery staging in s-985).
pub const MAX_GARDEN_STAGED_RESOURCES: usize = 16;

/// Monotonic generation counter identifying one continuous pre-room garden lifetime.
///
/// Any staged garden asset or deferred input carrying a generation other than the controller's
/// current active generation is rejected fail-closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GardenGeneration(pub u64);

impl GardenGeneration {
    /// Initial generation at application startup.
    pub const INITIAL: Self = Self(1);

    /// Return the next strictly greater generation (saturates at `u64::MAX` only after 2^64 cycles).
    #[inline]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Single authoritative lifecycle phase for the client-local onboarding garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GardenLifecyclePhase {
    /// Pre-room: garden rendering and gated input are permitted.
    #[default]
    Active,
    /// Room entry (Join / Host / Rejoin / deferred room-bus bind) is in progress:
    /// garden input is stopped, 0 draws, transient resources cleared.
    Entering,
    /// Joined to a shared room (Waiting or Live): garden input is stopped, 0 draws,
    /// transient resources released.
    InRoom,
    /// Application is shutting down: sticky terminal state rejecting all future draws,
    /// inputs, and late staged resources.
    ShuttingDown,
}

/// Explicit handoff events routed from Desktop session/auth/exit flows into [`GardenHandoffController`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenHandoffEvent {
    /// Async boot Remember Me restore succeeded (`Welcome -> MainHub`):
    /// releases any crystal drag/hover/focus before Home becomes active.
    BootRestoreSucceeded,
    /// Room entry started (Create / Join / Host / Rescue / Takeover / Rejoin):
    /// stops garden input immediately, resets crystal/bridge state, releases transient resources,
    /// and advances generation.
    EnterStarted,
    /// Room entry was cancelled or failed before entering Live:
    /// returns to `Active` on a new generation with clean `Idle` crystal state.
    EnterCancelledOrFailed,
    /// Room session became joined / Live:
    /// transitions to `InRoom`, stops garden input/draws, resets state, releases transient resources.
    RoomLive,
    /// Left a joined room (`WorldsLeave`):
    /// returns to `Active` on a new generation with clean `Idle` crystal state.
    RoomLeft,
    /// Signed out or switched operator endpoints (`AuthLogout` / `ResetOperatorMismatch` /
    /// `ApplyOperatorEndpoints`): resets garden state, clears transient resources, advances generation.
    LoggedOutOrSwitched,
    /// Application exit (`CloseRequested` / Dash Exit / `exiting`):
    /// permanently enters `ShuttingDown`, resets state, releases GPU and transient resources.
    Shutdown,
}

/// GPU / caller side effects requested by a handoff transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardenHandoffEffect {
    /// Lifecycle phase after applying the event or visibility sync.
    pub phase: GardenLifecyclePhase,
    /// Generation after applying the event or visibility sync.
    pub generation: GardenGeneration,
    /// True when the caller should clear GPU transient staging/cache (`release_transient_resources`).
    pub release_gpu_transient: bool,
    /// True when the caller should tear down the garden GPU renderer (`shutdown`).
    pub shutdown_gpu: bool,
}

/// Single-owner lifecycle controller governing garden input, rendering, and transient resources.
#[derive(Clone, Debug)]
pub struct GardenHandoffController {
    phase: GardenLifecyclePhase,
    generation: GardenGeneration,
    /// Bounded set of local staged resource IDs belonging strictly to `self.generation`.
    staged_resources: Vec<u64>,
}

impl Default for GardenHandoffController {
    fn default() -> Self {
        Self::new()
    }
}

impl GardenHandoffController {
    /// Create a fresh pre-room controller at [`GardenLifecyclePhase::Active`] / [`GardenGeneration::INITIAL`].
    pub fn new() -> Self {
        Self {
            phase: GardenLifecyclePhase::Active,
            generation: GardenGeneration::INITIAL,
            staged_resources: Vec::with_capacity(MAX_GARDEN_STAGED_RESOURCES),
        }
    }

    /// Current lifecycle phase.
    #[inline]
    pub const fn phase(&self) -> GardenLifecyclePhase {
        self.phase
    }

    /// Current monotonic generation.
    #[inline]
    pub const fn generation(&self) -> GardenGeneration {
        self.generation
    }

    /// Active generation iff currently in [`GardenLifecyclePhase::Active`]; `None` while entering,
    /// in a room, or shutting down. Prepared for async scenery staging (s-985).
    // 未結線 (s-985): 非同期景観ステージングの世代取得フック
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn active_generation(&self) -> Option<GardenGeneration> {
        if matches!(self.phase, GardenLifecyclePhase::Active) {
            Some(self.generation)
        } else {
            None
        }
    }

    /// Number of currently live staged resources for the active generation (s-985 hook).
    // 未結線 (s-985): ステージ済み一時資源数の監視フック
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn staged_resource_count(&self) -> usize {
        self.staged_resources.len()
    }

    /// Allocated capacity of the staged resource slot table (never exceeds `MAX_GARDEN_STAGED_RESOURCES`).
    #[cfg(test)]
    #[inline]
    pub fn staged_resource_capacity(&self) -> usize {
        self.staged_resources.capacity()
    }

    /// Single gate deciding whether garden rendering is permitted for this frame.
    #[inline]
    pub const fn allows_render(&self, visibility: GardenVisibilityInput) -> bool {
        matches!(self.phase, GardenLifecyclePhase::Active) && should_render_garden(visibility)
    }

    /// Single gate deciding whether garden input is permitted right now.
    ///
    /// Shares the exact same condition as [`Self::allows_render`] so input and rendering can
    /// never disagree across handoff boundaries.
    #[inline]
    pub const fn allows_input(&self, visibility: GardenVisibilityInput) -> bool {
        self.allows_render(visibility)
    }

    /// Gate for deferred/async garden input tagged with the generation in which it originated.
    // 未結線 (s-985): 遅着入力の世代照合フック
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn accept_late_input(
        &self,
        input_generation: GardenGeneration,
        visibility: GardenVisibilityInput,
    ) -> bool {
        self.allows_input(visibility) && self.generation.0 == input_generation.0
    }

    /// Gate for late-arriving async garden staged resources (e.g. optional scenery in s-985).
    ///
    /// Accepts `resource_id` only when the garden is [`GardenLifecyclePhase::Active`],
    /// `asset_generation` matches the current generation, and the bounded slot ceiling is respected.
    /// Re-committing an already registered `resource_id` in the same generation is idempotent.
    // 未結線 (s-985): 非同期景観素材の遅着拒否・有界コミットゲート
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn try_commit_staged_resource(
        &mut self,
        asset_generation: GardenGeneration,
        resource_id: u64,
    ) -> bool {
        if !matches!(self.phase, GardenLifecyclePhase::Active)
            || self.generation != asset_generation
        {
            return false;
        }
        if self.staged_resources.contains(&resource_id) {
            return true;
        }
        if self.staged_resources.len() >= MAX_GARDEN_STAGED_RESOURCES {
            return false;
        }
        self.staged_resources.push(resource_id);
        true
    }

    /// Apply an explicit handoff event and update `interaction` atomically.
    pub fn apply_event(
        &mut self,
        event: GardenHandoffEvent,
        interaction: &mut GardenInteractionState,
    ) -> GardenHandoffEffect {
        // Shutdown is sticky: once exiting starts, no late event can re-activate the garden.
        if self.phase == GardenLifecyclePhase::ShuttingDown {
            interaction.reset_all();
            self.staged_resources.clear();
            return GardenHandoffEffect {
                phase: self.phase,
                generation: self.generation,
                release_gpu_transient: false,
                shutdown_gpu: event == GardenHandoffEvent::Shutdown,
            };
        }

        match event {
            GardenHandoffEvent::BootRestoreSucceeded => {
                // Release any crystal drag/hover/focus before moving to Home (`MainHub`).
                interaction.clear_transient();
                GardenHandoffEffect {
                    phase: self.phase,
                    generation: self.generation,
                    release_gpu_transient: false,
                    shutdown_gpu: false,
                }
            }
            GardenHandoffEvent::EnterStarted => {
                self.phase = GardenLifecyclePhase::Entering;
                self.bump_generation_and_clear(interaction);
                GardenHandoffEffect {
                    phase: self.phase,
                    generation: self.generation,
                    release_gpu_transient: true,
                    shutdown_gpu: false,
                }
            }
            GardenHandoffEvent::EnterCancelledOrFailed | GardenHandoffEvent::RoomLeft => {
                self.phase = GardenLifecyclePhase::Active;
                self.bump_generation_and_clear(interaction);
                GardenHandoffEffect {
                    phase: self.phase,
                    generation: self.generation,
                    release_gpu_transient: true,
                    shutdown_gpu: false,
                }
            }
            GardenHandoffEvent::RoomLive => {
                let changed = self.phase != GardenLifecyclePhase::InRoom;
                self.phase = GardenLifecyclePhase::InRoom;
                if changed {
                    self.bump_generation_and_clear(interaction);
                } else {
                    interaction.reset_all();
                    self.staged_resources.clear();
                }
                GardenHandoffEffect {
                    phase: self.phase,
                    generation: self.generation,
                    release_gpu_transient: changed,
                    shutdown_gpu: false,
                }
            }
            GardenHandoffEvent::LoggedOutOrSwitched => {
                self.phase = GardenLifecyclePhase::Active;
                self.bump_generation_and_clear(interaction);
                GardenHandoffEffect {
                    phase: self.phase,
                    generation: self.generation,
                    release_gpu_transient: true,
                    shutdown_gpu: false,
                }
            }
            GardenHandoffEvent::Shutdown => {
                self.phase = GardenLifecyclePhase::ShuttingDown;
                self.bump_generation_and_clear(interaction);
                GardenHandoffEffect {
                    phase: self.phase,
                    generation: self.generation,
                    release_gpu_transient: true,
                    shutdown_gpu: true,
                }
            }
        }
    }

    /// Reconcile controller phase with the live [`GardenVisibilityInput`] snapshot.
    ///
    /// Acts as the single safety net for any indirect transition (e.g. deferred room-bus bind
    /// completion/failure, auth worker disconnect, or XR companion-triggered Leave/Logout).
    pub fn sync_from_visibility(
        &mut self,
        visibility: GardenVisibilityInput,
        interaction: &mut GardenInteractionState,
    ) -> GardenHandoffEffect {
        if self.phase == GardenLifecyclePhase::ShuttingDown {
            interaction.reset_all();
            self.staged_resources.clear();
            return GardenHandoffEffect {
                phase: self.phase,
                generation: self.generation,
                release_gpu_transient: false,
                shutdown_gpu: false,
            };
        }

        let target = if visibility.in_room {
            GardenLifecyclePhase::InRoom
        } else if visibility.session_enter_active || visibility.pending_room_bind {
            GardenLifecyclePhase::Entering
        } else {
            GardenLifecyclePhase::Active
        };

        if target == self.phase {
            if !matches!(self.phase, GardenLifecyclePhase::Active) {
                interaction.reset_all();
                self.staged_resources.clear();
            }
            return GardenHandoffEffect {
                phase: self.phase,
                generation: self.generation,
                release_gpu_transient: false,
                shutdown_gpu: false,
            };
        }

        self.phase = target;
        self.bump_generation_and_clear(interaction);
        GardenHandoffEffect {
            phase: self.phase,
            generation: self.generation,
            release_gpu_transient: true,
            shutdown_gpu: false,
        }
    }

    fn bump_generation_and_clear(&mut self, interaction: &mut GardenInteractionState) {
        self.generation = self.generation.next();
        self.staged_resources.clear();
        interaction.reset_all();
    }
}
