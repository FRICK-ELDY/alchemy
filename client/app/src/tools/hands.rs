//! Per-hand Common Tools equip state container for XR sessions (s-936).
//!
//! Guarantees:
//! - Holds two strictly independent [`ToolEquipState`] instances indexed by [`HandSide`]
//!   (`Left` = 0, `Right` = 1) so equipping, unequipping, or tip-selecting with one hand never
//!   mutates or clears the opposite hand's state.
//! - Provides bulk `SceneStore` synchronization and room-leave reset across both hands.
//!
//! Non-guarantees:
//! - Input polling, Context Radial dispatch, or raycasting (owned by `surface/xr/core/frame/`).

use std::time::Instant;

use alchemy_shared_sim::SceneStore;

use super::state::ToolEquipState;
use crate::context_radial::HandSide;

/// Independent Left / Right hand [`ToolEquipState`] pair for XR sessions (s-936).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PerHandToolEquipState {
    hands: [ToolEquipState; 2],
}

impl PerHandToolEquipState {
    /// Create a new pair of unequipped Left / Right hand tool states.
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    const fn index(side: HandSide) -> usize {
        match side {
            HandSide::Left => 0,
            HandSide::Right => 1,
        }
    }

    /// Borrow the [`ToolEquipState`] for `side`.
    #[inline]
    pub fn hand(&self, side: HandSide) -> &ToolEquipState {
        &self.hands[Self::index(side)]
    }

    /// Mutably borrow the [`ToolEquipState`] for `side`.
    #[inline]
    pub fn hand_mut(&mut self, side: HandSide) -> &mut ToolEquipState {
        &mut self.hands[Self::index(side)]
    }

    /// Synchronize both hands against `scene` at `Instant::now()`.
    pub fn sync_from_scene(&mut self, scene: &SceneStore) {
        self.sync_from_scene_at(scene, Instant::now());
    }

    /// Synchronize both hands against `scene` at explicit `now` (deterministic tests).
    pub fn sync_from_scene_at(&mut self, scene: &SceneStore, now: Instant) {
        for state in &mut self.hands {
            state.sync_from_scene_at(scene, now);
        }
    }

    /// Reset both hands completely (equipped tool, selection, bound entity, pending spawn).
    pub fn reset_all(&mut self) {
        for state in &mut self.hands {
            state.reset();
        }
    }
}
