//! Bounded client-local pool of per-avatar lip-sync, auto-blink, and Expression runtimes
//! (s-1152).
//!
//! Guarantees:
//! - Enforces [`MAX_ACTIVE_AVATAR_RIGS`] fail-closed so unbounded entities cannot grow memory.
//! - Resets lip-sync, auto-blink, preset weights, and Modular Avatar toggles immediately on
//!   avatar registration/replacement, single removal, or room Leave (`clear`).
//! - Performs zero steady-state heap allocations inside [`AvatarExpressionPool::step_and_write`].

use std::collections::HashMap;

use alchemy_client_core::avatar_import::MAX_AVATAR_MORPH_TARGETS;

use crate::mesh::BlendShapeTarget;
use crate::scene::avatar_rig::MAX_ACTIVE_AVATAR_RIGS;
use crate::voice::control::AudioLevelSnapshot;

use super::binding::{
    AvatarExpressionBinding, ExpressionPresetDef, ModularAvatarToggleDef, VrmExpressionPreset,
};
use super::blink::AutoBlinkState;
use super::composer::{ExpressionComposer, ToggleState};
use super::lip_sync::LipSyncState;

struct AvatarExpressionEntry {
    lip_sync: LipSyncState,
    blink: AutoBlinkState,
    composer: ExpressionComposer,
}

/// Client-local pool managing per-avatar lip-sync, auto-blink, and Expression / MA toggles.
pub struct AvatarExpressionPool {
    entries: HashMap<u32, AvatarExpressionEntry>,
    max_avatars: usize,
}

impl Default for AvatarExpressionPool {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarExpressionPool {
    /// Create a pool capped at [`MAX_ACTIVE_AVATAR_RIGS`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(MAX_ACTIVE_AVATAR_RIGS)
    }

    /// Create a pool with an explicit active-avatar ceiling (clamped to [`MAX_ACTIVE_AVATAR_RIGS`]).
    #[must_use]
    pub fn with_capacity(max_avatars: usize) -> Self {
        let cap = max_avatars.min(MAX_ACTIVE_AVATAR_RIGS);
        Self {
            entries: HashMap::with_capacity(cap),
            max_avatars: cap,
        }
    }

    /// Number of currently registered avatar expression runtimes.
    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no avatar expression runtimes are active.
    #[cfg(test)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Register or replace an avatar's BlendShape binding, immediately resetting all prior
    /// lip-sync, blink, preset, and Modular Avatar toggle state for `entity_id`.
    ///
    /// Returns `false` fail-closed when the pool is already at capacity for a new `entity_id`.
    #[must_use]
    pub fn register_avatar(&mut self, entity_id: u32, blend_shapes: &[BlendShapeTarget]) -> bool {
        if !self.entries.contains_key(&entity_id) && self.entries.len() >= self.max_avatars {
            return false;
        }
        let binding = AvatarExpressionBinding::from_blend_shapes(blend_shapes);
        self.entries.insert(
            entity_id,
            AvatarExpressionEntry {
                lip_sync: LipSyncState::new(),
                blink: AutoBlinkState::seeded(entity_id),
                composer: ExpressionComposer::new(binding),
            },
        );
        true
    }

    /// Release one avatar's expression state immediately (unequip / peer departure).
    pub fn remove_avatar(&mut self, entity_id: u32) {
        self.entries.remove(&entity_id);
    }

    /// Release all avatar expression states immediately (room Leave / endpoint switch / empty shell).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Set a VRM expression preset weight for `entity_id` (sanitized fail-closed to `[0.0, 1.0]`).
    // 未結線 (s-1152): s-1154 / s-1156 表情プリセット操作 UI から呼び出されるポート
    #[allow(dead_code)]
    pub fn set_preset_weight(&mut self, entity_id: u32, preset: VrmExpressionPreset, weight: f32) {
        if let Some(entry) = self.entries.get_mut(&entity_id) {
            entry.composer.set_preset_weight(preset, weight);
        }
    }

    /// Override a preset definition (bindings and `overrideBlink`/`overrideMouth`) for `entity_id`.
    // 未結線 (s-1152): s-1154 / s-1156 VRM Expression 定義ロードから呼び出されるポート
    #[allow(dead_code)]
    pub fn set_preset_def(&mut self, entity_id: u32, def: ExpressionPresetDef) {
        if let Some(entry) = self.entries.get_mut(&entity_id) {
            entry.composer.set_preset_def(def);
        }
    }

    /// Register Modular Avatar toggles for `entity_id` (replaces any previous toggle list).
    pub fn register_ma_toggles(&mut self, entity_id: u32, toggles: &[ModularAvatarToggleDef]) {
        if let Some(entry) = self.entries.get_mut(&entity_id) {
            entry.composer.register_ma_toggles(toggles);
        }
    }

    /// Register `entity_id` with its BlendShapes and optional `ALCHEMY_avatar` v1 MA toggles (s-1156).
    pub fn register_avatar_with_ma_toggles(
        &mut self,
        entity_id: u32,
        blend_shapes: &[BlendShapeTarget],
        specs: &[alchemy_client_core::avatar_import::AlchemyExpressionToggleSpec],
        submesh_count: usize,
    ) -> bool {
        if !self.register_avatar(entity_id, blend_shapes) {
            return false;
        }
        self.register_alchemy_ma_toggles(entity_id, specs, blend_shapes, submesh_count);
        true
    }

    /// Resolve and register `ALCHEMY_avatar` v1 Modular Avatar toggles (including `default_active`
    /// initial state) for `entity_id` (s-1156).
    pub fn register_alchemy_ma_toggles(
        &mut self,
        entity_id: u32,
        specs: &[alchemy_client_core::avatar_import::AlchemyExpressionToggleSpec],
        blend_shapes: &[BlendShapeTarget],
        submesh_count: usize,
    ) {
        if specs.is_empty() {
            return;
        }
        let resolved =
            super::binding::resolve_alchemy_ma_toggles(specs, blend_shapes, submesh_count);
        let defs: Vec<_> = resolved.iter().map(|(def, _)| def.clone()).collect();
        self.register_ma_toggles(entity_id, &defs);
        for (def, default_active) in &resolved {
            if *default_active {
                self.set_ma_toggle_state(entity_id, def.id, ToggleState::Active);
            }
        }
    }

    /// Activate or deactivate a Modular Avatar toggle for `entity_id`.
    pub fn set_ma_toggle_state(
        &mut self,
        entity_id: u32,
        toggle_id: u32,
        state: ToggleState,
    ) -> bool {
        self.entries
            .get_mut(&entity_id)
            .is_some_and(|entry| entry.composer.set_ma_toggle_state(toggle_id, state))
    }

    /// Advance lip-sync and auto-blink for `entity_id` by `dt` seconds and write the composed
    /// BlendShape weights into `out_weights` with zero steady-state allocations.
    ///
    /// Returns the 64-bit `submesh_hidden_mask` (`0` if `entity_id` is not registered, and
    /// `out_weights` is zeroed fail-closed).
    pub fn step_and_write(
        &mut self,
        entity_id: u32,
        audio_level: AudioLevelSnapshot,
        dt: f32,
        out_weights: &mut [f32; MAX_AVATAR_MORPH_TARGETS],
    ) -> u64 {
        let Some(entry) = self.entries.get_mut(&entity_id) else {
            out_weights.fill(0.0);
            return 0;
        };
        let visemes = entry.lip_sync.step(audio_level, dt);
        let blink = entry.blink.step(dt);
        entry.composer.evaluate_into(visemes, blink, out_weights)
    }

    #[cfg(test)]
    pub(super) fn entry_lip_sync_weights(
        &self,
        entity_id: u32,
    ) -> Option<[f32; super::VISEME_COUNT]> {
        self.entries.get(&entity_id).map(|e| e.lip_sync.weights())
    }

    #[cfg(test)]
    pub(super) fn entry_preset_weight(
        &self,
        entity_id: u32,
        preset: VrmExpressionPreset,
    ) -> Option<f32> {
        self.entries
            .get(&entity_id)
            .map(|e| e.composer.preset_weight(preset))
    }

    #[cfg(test)]
    pub(super) fn entry_ma_toggle_state(
        &self,
        entity_id: u32,
        toggle_id: u32,
    ) -> Option<ToggleState> {
        self.entries
            .get(&entity_id)
            .and_then(|e| e.composer.ma_toggle_state(toggle_id))
    }
}
