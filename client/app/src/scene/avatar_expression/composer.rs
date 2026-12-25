//! Expression preset, Modular Avatar toggle, lip-sync, and auto-blink composition with
//! VRM 1.0 `overrideBlink` / `overrideMouth` arbitration (s-1152).
//!
//! Priority contract:
//! 1. Active VRM Expression presets and Modular Avatar toggles (with `overrideBlink` /
//!    `overrideMouth` suppression factors).
//! 2. Voice lip-sync visemes attenuated by the resolved mouth override factor.
//! 3. Deterministic auto-blink attenuated by the resolved blink override factor.
//! 4. Every output BlendShape weight is normalized fail-closed to finite `[0.0, 1.0]`.

use alchemy_client_core::avatar_import::MAX_AVATAR_MORPH_TARGETS;

use super::binding::{
    sanitize_weight, AvatarExpressionBinding, ExpressionOverrideMode, ModularAvatarToggleDef,
    SubmeshVisibility, VrmExpressionPreset, EXPRESSION_PRESET_COUNT, MAX_MA_TOGGLES_PER_AVATAR,
    MAX_TOGGLEABLE_SUBMESHES, VISEME_COUNT,
};

/// Toggle activation state (avoids bare `bool` parameters in public APIs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToggleState {
    #[default]
    Inactive,
    Active,
}

#[derive(Clone, Debug)]
struct MaToggleSlot {
    def: ModularAvatarToggleDef,
    state: ToggleState,
}

/// Per-avatar expression composer holding preset weights and Modular Avatar toggles.
#[derive(Clone, Debug)]
pub struct ExpressionComposer {
    binding: AvatarExpressionBinding,
    preset_weights: [f32; EXPRESSION_PRESET_COUNT],
    ma_toggles: Vec<MaToggleSlot>,
}

impl ExpressionComposer {
    /// Construct a fresh composer bound to an avatar's decoded BlendShape layout.
    #[must_use]
    pub fn new(binding: AvatarExpressionBinding) -> Self {
        Self {
            binding,
            preset_weights: [0.0; EXPRESSION_PRESET_COUNT],
            ma_toggles: Vec::new(),
        }
    }

    /// Override a preset's `overrideBlink` / `overrideMouth` policy or bindings (e.g. from VRM JSON).
    // 未結線 (s-1152): s-1154 / s-1156 VRM Expression 定義ロードから呼び出されるポート
    #[allow(dead_code)]
    pub fn set_preset_def(&mut self, def: super::binding::ExpressionPresetDef) {
        let idx = def.preset.index();
        self.binding.presets[idx] = def;
    }

    /// Set the target weight for a VRM expression preset (fail-closed sanitized to `[0.0, 1.0]`).
    // 未結線 (s-1152): s-1154 / s-1156 表情プリセット操作 UI から呼び出されるポート
    #[allow(dead_code)]
    pub fn set_preset_weight(&mut self, preset: VrmExpressionPreset, weight: f32) {
        self.preset_weights[preset.index()] = sanitize_weight(weight);
    }

    /// Current sanitized weight of a VRM expression preset.
    #[cfg(test)]
    #[must_use]
    pub fn preset_weight(&self, preset: VrmExpressionPreset) -> f32 {
        self.preset_weights[preset.index()]
    }

    /// Clear all preset weights and deactivate all Modular Avatar toggles.
    #[cfg(test)]
    pub fn reset_active_states(&mut self) {
        self.preset_weights = [0.0; EXPRESSION_PRESET_COUNT];
        for slot in &mut self.ma_toggles {
            slot.state = ToggleState::Inactive;
        }
    }

    /// Register or replace Modular Avatar toggles for this avatar (bounded by
    /// [`MAX_MA_TOGGLES_PER_AVATAR`]).
    // 未結線 (s-1152): s-1154 / s-1156 MA トグル定義ロードから呼び出されるポート
    #[allow(dead_code)]
    pub fn register_ma_toggles(&mut self, toggles: &[ModularAvatarToggleDef]) {
        self.ma_toggles.clear();
        for def in toggles.iter().take(MAX_MA_TOGGLES_PER_AVATAR) {
            self.ma_toggles.push(MaToggleSlot {
                def: def.clone(),
                state: ToggleState::Inactive,
            });
        }
    }

    /// Activate or deactivate a Modular Avatar toggle by `toggle_id`.
    ///
    /// When activating a toggle that belongs to an `exclusive_group`, every other toggle in the
    /// same group is automatically deactivated to prevent mutually exclusive conflicts.
    /// Returns `true` if `toggle_id` was found.
    // 未結線 (s-1152): s-1154 / s-1156 MA トグル操作 UI から呼び出されるポート
    #[allow(dead_code)]
    pub fn set_ma_toggle_state(&mut self, toggle_id: u32, state: ToggleState) -> bool {
        let Some(pos) = self.ma_toggles.iter().position(|s| s.def.id == toggle_id) else {
            return false;
        };
        let group = self.ma_toggles[pos].def.exclusive_group;
        if state == ToggleState::Active {
            if let Some(g) = group {
                for (i, slot) in self.ma_toggles.iter_mut().enumerate() {
                    if i != pos && slot.def.exclusive_group == Some(g) {
                        slot.state = ToggleState::Inactive;
                    }
                }
            }
        }
        self.ma_toggles[pos].state = state;
        true
    }

    /// Read the current state of a Modular Avatar toggle by `toggle_id`.
    #[cfg(test)]
    #[must_use]
    pub fn ma_toggle_state(&self, toggle_id: u32) -> Option<ToggleState> {
        self.ma_toggles
            .iter()
            .find(|s| s.def.id == toggle_id)
            .map(|s| s.state)
    }

    /// Compose presets, active Modular Avatar toggles, lip-sync visemes, and auto-blink into
    /// `out_weights` with zero heap allocations.
    ///
    /// Returns the 64-bit `submesh_hidden_mask` where bit `i` = `1` means submesh `i` is hidden.
    pub fn evaluate_into(
        &self,
        viseme_weights: [f32; VISEME_COUNT],
        blink_weight: f32,
        out_weights: &mut [f32; MAX_AVATAR_MORPH_TARGETS],
    ) -> u64 {
        out_weights.fill(0.0);
        let limit = self
            .binding
            .morph_target_count
            .min(MAX_AVATAR_MORPH_TARGETS);

        let mut blink_scale = 1.0f32;
        let mut mouth_scale = 1.0f32;

        // 1. VRM Expression presets.
        for (preset_idx, &raw_w) in self.preset_weights.iter().enumerate() {
            let w = sanitize_weight(raw_w);
            if w <= 0.0 {
                continue;
            }
            let def = &self.binding.presets[preset_idx];
            blink_scale = apply_override_factor(blink_scale, def.override_blink, w);
            mouth_scale = apply_override_factor(mouth_scale, def.override_mouth, w);
            for b in def
                .morph_bindings
                .iter()
                .take(def.morph_binding_len)
                .flatten()
            {
                if b.target_index < limit {
                    out_weights[b.target_index] = sanitize_weight(
                        out_weights[b.target_index] + w * sanitize_weight(b.weight),
                    );
                }
            }
        }

        // 2. Modular Avatar toggles (BlendShape + Submesh visibility).
        let mut submesh_hidden_mask = 0u64;
        for slot in &self.ma_toggles {
            if slot.state != ToggleState::Active {
                continue;
            }
            blink_scale = apply_override_factor(blink_scale, slot.def.override_blink, 1.0);
            mouth_scale = apply_override_factor(mouth_scale, slot.def.override_mouth, 1.0);
            for b in slot
                .def
                .morph_bindings
                .iter()
                .take(slot.def.morph_binding_len)
                .flatten()
            {
                if b.target_index < limit {
                    out_weights[b.target_index] =
                        sanitize_weight(out_weights[b.target_index] + sanitize_weight(b.weight));
                }
            }
            for sb in slot
                .def
                .submesh_bindings
                .iter()
                .take(slot.def.submesh_binding_len)
                .flatten()
            {
                if sb.submesh_index < MAX_TOGGLEABLE_SUBMESHES {
                    let bit = 1u64 << sb.submesh_index;
                    match sb.visibility {
                        SubmeshVisibility::Hidden => submesh_hidden_mask |= bit,
                        SubmeshVisibility::Visible => submesh_hidden_mask &= !bit,
                    }
                }
            }
        }

        // 3. Lip-sync visemes attenuated by `overrideMouth`.
        let safe_mouth_scale = sanitize_weight(mouth_scale);
        if safe_mouth_scale > 0.0 {
            for (v_idx, &raw_v) in viseme_weights.iter().enumerate() {
                let Some(target_idx) = self.binding.viseme_indices[v_idx] else {
                    continue;
                };
                if target_idx < limit {
                    let contrib = sanitize_weight(raw_v) * safe_mouth_scale;
                    out_weights[target_idx] = sanitize_weight(out_weights[target_idx] + contrib);
                }
            }
        }

        // 4. Auto-blink attenuated by `overrideBlink`.
        let safe_blink = sanitize_weight(blink_weight) * sanitize_weight(blink_scale);
        if safe_blink > 0.0 {
            if let Some(idx) = self.binding.blink_index {
                if idx < limit {
                    out_weights[idx] = sanitize_weight(out_weights[idx] + safe_blink);
                }
            } else {
                if let Some(idx) = self.binding.blink_left_index {
                    if idx < limit {
                        out_weights[idx] = sanitize_weight(out_weights[idx] + safe_blink);
                    }
                }
                if let Some(idx) = self.binding.blink_right_index {
                    if idx < limit {
                        out_weights[idx] = sanitize_weight(out_weights[idx] + safe_blink);
                    }
                }
            }
        }

        submesh_hidden_mask
    }
}

#[inline]
fn apply_override_factor(current_scale: f32, mode: ExpressionOverrideMode, weight: f32) -> f32 {
    let w = sanitize_weight(weight);
    match mode {
        ExpressionOverrideMode::None => current_scale,
        ExpressionOverrideMode::Block => {
            if w > 0.0 {
                0.0
            } else {
                current_scale
            }
        }
        ExpressionOverrideMode::Blend => sanitize_weight(current_scale * (1.0 - w)),
    }
}
