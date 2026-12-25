//! VRM / VRC BlendShape name binding, Expression / Modular Avatar toggle schemas, and
//! fail-closed weight sanitization (s-1152).

use alchemy_client_core::avatar_import::{
    AlchemyExpressionToggleSpec, AlchemyOverrideMode, MAX_AVATAR_MORPH_TARGETS,
};

use crate::mesh::BlendShapeTarget;

/// Number of VRM standard lip-sync visemes (`aa`, `ih`, `ou`, `ee`, `oh`).
pub const VISEME_COUNT: usize = 5;

/// Number of built-in VRM expression presets (`happy`, `angry`, `sad`, `relaxed`, `surprised`, `neutral`).
pub const EXPRESSION_PRESET_COUNT: usize = 6;

/// Maximum BlendShape bindings per single Expression preset or Modular Avatar toggle.
pub const MAX_BINDINGS_PER_EXPRESSION: usize = 8;

/// Maximum Submesh visibility toggles per single Modular Avatar toggle.
pub const MAX_SUBMESH_TOGGLES_PER_MA_ITEM: usize = 8;

/// Maximum Modular Avatar expression toggles tracked per avatar instance.
// 未結線 (s-1152): s-1154 / s-1156 MA トグル登録ポートから参照される上限値
#[allow(dead_code)]
pub const MAX_MA_TOGGLES_PER_AVATAR: usize = 32;

/// Maximum Submesh index controllable by a 64-bit visibility bitmask.
pub const MAX_TOGGLEABLE_SUBMESHES: usize = 64;

/// Fail-closed BlendShape weight normalization: maps finite values to `[0.0, 1.0]` and any
/// non-finite value (`NaN`, `±inf`) to `0.0`.
#[inline]
#[must_use]
pub fn sanitize_weight(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// VRM standard 5-vowel viseme channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum VisemeKind {
    Aa = 0,
    Ih = 1,
    Ou = 2,
    Ee = 3,
    Oh = 4,
}

impl VisemeKind {
    #[inline]
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// VRM standard emotion / expression presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum VrmExpressionPreset {
    Neutral = 0,
    Happy = 1,
    Angry = 2,
    Sad = 3,
    Relaxed = 4,
    Surprised = 5,
}

impl VrmExpressionPreset {
    #[inline]
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// VRM 1.0 `overrideBlink` / `overrideMouth` arbitration policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExpressionOverrideMode {
    /// Do not suppress lip-sync / auto-blink.
    #[default]
    None,
    /// Suppress lip-sync / auto-blink completely (`0.0`) whenever this preset weight > `0.0`.
    Block,
    /// Attenuate lip-sync / auto-blink linearly by `(1.0 - preset_weight)`.
    Blend,
}

/// Single `(morph_target_index, scale)` BlendShape contribution inside a preset or MA toggle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphWeightBinding {
    pub target_index: usize,
    pub weight: f32,
}

/// Submesh visibility override driven by a Modular Avatar toggle.
// 未結線 (s-1152): s-1154 / s-1156 MA Submesh 表示トグル構築から利用される列挙型
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmeshVisibility {
    Visible,
    Hidden,
}

/// Single `(submesh_index, visibility)` entry inside a Modular Avatar toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmeshToggleBinding {
    pub submesh_index: usize,
    pub visibility: SubmeshVisibility,
}

/// Definition of one VRM expression preset resolved to target indices on an avatar mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpressionPresetDef {
    pub preset: VrmExpressionPreset,
    pub morph_bindings: [Option<MorphWeightBinding>; MAX_BINDINGS_PER_EXPRESSION],
    pub morph_binding_len: usize,
    pub override_blink: ExpressionOverrideMode,
    pub override_mouth: ExpressionOverrideMode,
}

impl ExpressionPresetDef {
    /// Create an empty preset definition with the given override policies.
    #[must_use]
    pub const fn new(
        preset: VrmExpressionPreset,
        override_blink: ExpressionOverrideMode,
        override_mouth: ExpressionOverrideMode,
    ) -> Self {
        Self {
            preset,
            morph_bindings: [None; MAX_BINDINGS_PER_EXPRESSION],
            morph_binding_len: 0,
            override_blink,
            override_mouth,
        }
    }

    /// Append a BlendShape binding (ignored fail-closed when capacity is full or index is out of range).
    pub fn push_morph(&mut self, target_index: usize, weight: f32) {
        if self.morph_binding_len >= MAX_BINDINGS_PER_EXPRESSION
            || target_index >= MAX_AVATAR_MORPH_TARGETS
        {
            return;
        }
        self.morph_bindings[self.morph_binding_len] = Some(MorphWeightBinding {
            target_index,
            weight: sanitize_weight(weight),
        });
        self.morph_binding_len += 1;
    }
}

/// Modular Avatar / VRC Expression toggle (BlendShape + Submesh visibility + optional exclusive group).
#[derive(Clone, Debug, PartialEq)]
pub struct ModularAvatarToggleDef {
    /// Stable toggle identifier (local to the avatar).
    pub id: u32,
    /// Optional exclusive group ID: enabling this toggle disables other toggles in the same group.
    pub exclusive_group: Option<u8>,
    pub morph_bindings: [Option<MorphWeightBinding>; MAX_BINDINGS_PER_EXPRESSION],
    pub morph_binding_len: usize,
    pub submesh_bindings: [Option<SubmeshToggleBinding>; MAX_SUBMESH_TOGGLES_PER_MA_ITEM],
    pub submesh_binding_len: usize,
    pub override_blink: ExpressionOverrideMode,
    pub override_mouth: ExpressionOverrideMode,
}

// 未結線 (s-1152): s-1154 / s-1156 MA トグル構築ポートから利用されるビルダー
#[allow(dead_code)]
impl ModularAvatarToggleDef {
    /// Create a new toggle definition with no bindings yet.
    #[must_use]
    pub const fn new(id: u32, exclusive_group: Option<u8>) -> Self {
        Self {
            id,
            exclusive_group,
            morph_bindings: [None; MAX_BINDINGS_PER_EXPRESSION],
            morph_binding_len: 0,
            submesh_bindings: [None; MAX_SUBMESH_TOGGLES_PER_MA_ITEM],
            submesh_binding_len: 0,
            override_blink: ExpressionOverrideMode::None,
            override_mouth: ExpressionOverrideMode::None,
        }
    }

    /// Append a BlendShape weight binding to this toggle.
    pub fn push_morph(&mut self, target_index: usize, weight: f32) {
        if self.morph_binding_len >= MAX_BINDINGS_PER_EXPRESSION
            || target_index >= MAX_AVATAR_MORPH_TARGETS
        {
            return;
        }
        self.morph_bindings[self.morph_binding_len] = Some(MorphWeightBinding {
            target_index,
            weight: sanitize_weight(weight),
        });
        self.morph_binding_len += 1;
    }

    /// Append a Submesh visibility binding to this toggle.
    pub fn push_submesh(&mut self, submesh_index: usize, visibility: SubmeshVisibility) {
        if self.submesh_binding_len >= MAX_SUBMESH_TOGGLES_PER_MA_ITEM
            || submesh_index >= MAX_TOGGLEABLE_SUBMESHES
        {
            return;
        }
        self.submesh_bindings[self.submesh_binding_len] = Some(SubmeshToggleBinding {
            submesh_index,
            visibility,
        });
        self.submesh_binding_len += 1;
    }
}

/// Resolved BlendShape target indices for one decoded avatar mesh (zero-alloc per-frame lookup).
#[derive(Clone, Debug, PartialEq)]
pub struct AvatarExpressionBinding {
    pub viseme_indices: [Option<usize>; VISEME_COUNT],
    pub blink_index: Option<usize>,
    pub blink_left_index: Option<usize>,
    pub blink_right_index: Option<usize>,
    pub presets: [ExpressionPresetDef; EXPRESSION_PRESET_COUNT],
    pub morph_target_count: usize,
}

impl AvatarExpressionBinding {
    /// Resolve VRM 1.0 / VRM 0.x / VRChat BlendShape target names from decoded `blend_shapes`.
    #[must_use]
    pub fn from_blend_shapes(blend_shapes: &[BlendShapeTarget]) -> Self {
        let count = blend_shapes.len().min(MAX_AVATAR_MORPH_TARGETS);
        let mut viseme_indices = [None; VISEME_COUNT];
        let mut blink_index = None;
        let mut blink_left_index = None;
        let mut blink_right_index = None;

        // Default VRM 1.0 override policies: happy/surprised/angry/sad/relaxed blend or block
        // blink/mouth appropriately to avoid double-addition artifacts.
        let mut presets = [
            ExpressionPresetDef::new(
                VrmExpressionPreset::Neutral,
                ExpressionOverrideMode::None,
                ExpressionOverrideMode::None,
            ),
            ExpressionPresetDef::new(
                VrmExpressionPreset::Happy,
                ExpressionOverrideMode::Block,
                ExpressionOverrideMode::Blend,
            ),
            ExpressionPresetDef::new(
                VrmExpressionPreset::Angry,
                ExpressionOverrideMode::None,
                ExpressionOverrideMode::Blend,
            ),
            ExpressionPresetDef::new(
                VrmExpressionPreset::Sad,
                ExpressionOverrideMode::None,
                ExpressionOverrideMode::Blend,
            ),
            ExpressionPresetDef::new(
                VrmExpressionPreset::Relaxed,
                ExpressionOverrideMode::Block,
                ExpressionOverrideMode::None,
            ),
            ExpressionPresetDef::new(
                VrmExpressionPreset::Surprised,
                ExpressionOverrideMode::Block,
                ExpressionOverrideMode::Block,
            ),
        ];

        for (idx, target) in blend_shapes.iter().take(count).enumerate() {
            let Some(raw_name) = target.name.as_deref() else {
                continue;
            };
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(v) = match_viseme_name(trimmed) {
                if viseme_indices[v.index()].is_none() {
                    viseme_indices[v.index()] = Some(idx);
                }
                continue;
            }
            if blink_index.is_none() && is_blink_both_name(trimmed) {
                blink_index = Some(idx);
                continue;
            }
            if blink_left_index.is_none() && is_blink_left_name(trimmed) {
                blink_left_index = Some(idx);
                continue;
            }
            if blink_right_index.is_none() && is_blink_right_name(trimmed) {
                blink_right_index = Some(idx);
                continue;
            }
            if let Some(preset) = match_preset_name(trimmed) {
                presets[preset.index()].push_morph(idx, 1.0);
            }
        }

        Self {
            viseme_indices,
            blink_index,
            blink_left_index,
            blink_right_index,
            presets,
            morph_target_count: count,
        }
    }
}

fn match_viseme_name(name: &str) -> Option<VisemeKind> {
    if name.eq_ignore_ascii_case("aa")
        || name.eq_ignore_ascii_case("a")
        || name.eq_ignore_ascii_case("vrc.v_aa")
        || name.eq_ignore_ascii_case("fcl_mth_a")
    {
        return Some(VisemeKind::Aa);
    }
    if name.eq_ignore_ascii_case("ih")
        || name.eq_ignore_ascii_case("i")
        || name.eq_ignore_ascii_case("vrc.v_ih")
        || name.eq_ignore_ascii_case("fcl_mth_i")
    {
        return Some(VisemeKind::Ih);
    }
    if name.eq_ignore_ascii_case("ou")
        || name.eq_ignore_ascii_case("u")
        || name.eq_ignore_ascii_case("vrc.v_ou")
        || name.eq_ignore_ascii_case("fcl_mth_u")
    {
        return Some(VisemeKind::Ou);
    }
    if name.eq_ignore_ascii_case("ee")
        || name.eq_ignore_ascii_case("e")
        || name.eq_ignore_ascii_case("vrc.v_e")
        || name.eq_ignore_ascii_case("vrc.v_ee")
        || name.eq_ignore_ascii_case("fcl_mth_e")
    {
        return Some(VisemeKind::Ee);
    }
    if name.eq_ignore_ascii_case("oh")
        || name.eq_ignore_ascii_case("o")
        || name.eq_ignore_ascii_case("vrc.v_oh")
        || name.eq_ignore_ascii_case("fcl_mth_o")
    {
        return Some(VisemeKind::Oh);
    }
    None
}

fn is_blink_both_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("blink")
        || name.eq_ignore_ascii_case("fcl_eye_close")
        || name.eq_ignore_ascii_case("eye_close")
}

fn is_blink_left_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("blinkleft")
        || name.eq_ignore_ascii_case("blink_l")
        || name.eq_ignore_ascii_case("fcl_eye_close_l")
}

fn is_blink_right_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("blinkright")
        || name.eq_ignore_ascii_case("blink_r")
        || name.eq_ignore_ascii_case("fcl_eye_close_r")
}

fn match_preset_name(name: &str) -> Option<VrmExpressionPreset> {
    if name.eq_ignore_ascii_case("neutral") || name.eq_ignore_ascii_case("fcl_all_neutral") {
        return Some(VrmExpressionPreset::Neutral);
    }
    if name.eq_ignore_ascii_case("happy")
        || name.eq_ignore_ascii_case("joy")
        || name.eq_ignore_ascii_case("fcl_all_joy")
    {
        return Some(VrmExpressionPreset::Happy);
    }
    if name.eq_ignore_ascii_case("angry") || name.eq_ignore_ascii_case("fcl_all_angry") {
        return Some(VrmExpressionPreset::Angry);
    }
    if name.eq_ignore_ascii_case("sad")
        || name.eq_ignore_ascii_case("sorrow")
        || name.eq_ignore_ascii_case("fcl_all_sorrow")
    {
        return Some(VrmExpressionPreset::Sad);
    }
    if name.eq_ignore_ascii_case("relaxed")
        || name.eq_ignore_ascii_case("fun")
        || name.eq_ignore_ascii_case("fcl_all_fun")
    {
        return Some(VrmExpressionPreset::Relaxed);
    }
    if name.eq_ignore_ascii_case("surprised") || name.eq_ignore_ascii_case("fcl_all_surprised") {
        return Some(VrmExpressionPreset::Surprised);
    }
    None
}

/// Resolve `ALCHEMY_avatar` v1 Modular Avatar expression toggle specs against decoded
/// `blend_shapes` and `submesh_count`, returning `(ModularAvatarToggleDef, default_active)` pairs
/// bounded by [`MAX_MA_TOGGLES_PER_AVATAR`] fail-closed (s-1156).
#[must_use]
pub fn resolve_alchemy_ma_toggles(
    specs: &[AlchemyExpressionToggleSpec],
    blend_shapes: &[BlendShapeTarget],
    submesh_count: usize,
) -> Vec<(ModularAvatarToggleDef, bool)> {
    let mut out = Vec::with_capacity(specs.len().min(MAX_MA_TOGGLES_PER_AVATAR));
    for spec in specs.iter().take(MAX_MA_TOGGLES_PER_AVATAR) {
        let mut def = ModularAvatarToggleDef::new(spec.id, spec.exclusive_group);
        def.override_blink = match spec.override_blink {
            AlchemyOverrideMode::None => ExpressionOverrideMode::None,
            AlchemyOverrideMode::Block => ExpressionOverrideMode::Block,
            AlchemyOverrideMode::Blend => ExpressionOverrideMode::Blend,
        };
        def.override_mouth = match spec.override_mouth {
            AlchemyOverrideMode::None => ExpressionOverrideMode::None,
            AlchemyOverrideMode::Block => ExpressionOverrideMode::Block,
            AlchemyOverrideMode::Blend => ExpressionOverrideMode::Blend,
        };
        for mb in &spec.morph_bindings {
            if let Some(target_idx) =
                blend_shapes
                    .iter()
                    .take(MAX_AVATAR_MORPH_TARGETS)
                    .position(|t| {
                        t.name
                            .as_deref()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&mb.target_name))
                    })
            {
                def.push_morph(target_idx, mb.weight);
            }
        }
        for st in &spec.submesh_toggles {
            if st.submesh_index < submesh_count {
                let vis = if st.visible {
                    SubmeshVisibility::Visible
                } else {
                    SubmeshVisibility::Hidden
                };
                def.push_submesh(st.submesh_index, vis);
            }
        }
        out.push((def, spec.default_active));
    }
    out
}
