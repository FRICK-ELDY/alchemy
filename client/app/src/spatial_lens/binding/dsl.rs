//! Structured `binding_id` encoders/decoders for Formula and Shader DSL code editor actions
//! (diagnostic jump, completion candidate pick, starter template insert · s-1061 / s-1062 / s-1063).

#![forbid(unsafe_code)]

use super::{
    decode_inspector_binding, encode_inspector_binding, InspectorSection,
    ACTION_FORMULA_COMPLETION_PICK, ACTION_FORMULA_DIAG_JUMP, ACTION_FORMULA_TEMPLATE_INSERT,
    ACTION_SHADER_COMPLETION_PICK, ACTION_SHADER_DIAG_JUMP, ACTION_SHADER_TEMPLATE_INSERT,
};

#[inline]
const fn encode_dsl_subslot(action_id: u16, index: usize) -> u32 {
    if index >= 16 {
        return 0;
    }
    encode_inspector_binding(InspectorSection::ChromeAction, 0, action_id, index as u8)
}

#[inline]
const fn decode_dsl_subslot(binding: u32, action_id: u16) -> Option<usize> {
    let Some(dec) = decode_inspector_binding(binding) else {
        return None;
    };
    if !matches!(dec.section, InspectorSection::ChromeAction)
        || dec.comp_slot != 0
        || dec.field_idx != action_id
    {
        return None;
    }
    Some(dec.sub_slot as usize)
}

/// Encode a clickable Formula diagnostic jump row (`diag_index` in `0..16` · s-1061).
#[inline]
pub const fn formula_diag_binding(diag_index: usize) -> u32 {
    encode_dsl_subslot(ACTION_FORMULA_DIAG_JUMP, diag_index)
}

/// Decode a clickable Formula diagnostic jump row binding -> diagnostic index `0..16` (s-1061).
#[inline]
pub const fn decode_formula_diag_index(binding: u32) -> Option<usize> {
    decode_dsl_subslot(binding, ACTION_FORMULA_DIAG_JUMP)
}

/// Encode a clickable Shader diagnostic jump row (`diag_index` in `0..16` · s-1051).
#[inline]
pub const fn shader_diag_binding(diag_index: usize) -> u32 {
    encode_dsl_subslot(ACTION_SHADER_DIAG_JUMP, diag_index)
}

/// Decode a clickable Shader diagnostic jump row binding -> diagnostic index `0..16` (s-1051).
#[inline]
pub const fn decode_shader_diag_index(binding: u32) -> Option<usize> {
    decode_dsl_subslot(binding, ACTION_SHADER_DIAG_JUMP)
}

/// Encode a clickable Formula completion candidate row (`index` in `0..16` · s-1062).
#[inline]
pub const fn formula_completion_binding(index: usize) -> u32 {
    encode_dsl_subslot(ACTION_FORMULA_COMPLETION_PICK, index)
}

/// Decode a clickable Formula completion candidate binding -> candidate index `0..16` (s-1062).
#[inline]
pub const fn decode_formula_completion_index(binding: u32) -> Option<usize> {
    decode_dsl_subslot(binding, ACTION_FORMULA_COMPLETION_PICK)
}

/// Encode a clickable Formula starter template button (`index` in `0..16` · s-1062).
#[inline]
pub const fn formula_template_binding(index: usize) -> u32 {
    encode_dsl_subslot(ACTION_FORMULA_TEMPLATE_INSERT, index)
}

/// Decode a clickable Formula starter template binding -> template index `0..16` (s-1062).
#[inline]
pub const fn decode_formula_template_index(binding: u32) -> Option<usize> {
    decode_dsl_subslot(binding, ACTION_FORMULA_TEMPLATE_INSERT)
}

/// Encode a clickable Shader completion candidate row (`index` in `0..16` · s-1063).
#[inline]
pub const fn shader_completion_binding(index: usize) -> u32 {
    encode_dsl_subslot(ACTION_SHADER_COMPLETION_PICK, index)
}

/// Decode a clickable Shader completion candidate binding -> candidate index `0..16` (s-1063).
#[inline]
pub const fn decode_shader_completion_index(binding: u32) -> Option<usize> {
    decode_dsl_subslot(binding, ACTION_SHADER_COMPLETION_PICK)
}

/// Encode a clickable Shader starter template button (`index` in `0..16` · s-1063).
#[inline]
pub const fn shader_template_binding(index: usize) -> u32 {
    encode_dsl_subslot(ACTION_SHADER_TEMPLATE_INSERT, index)
}

/// Decode a clickable Shader starter template binding -> template index `0..16` (s-1063).
#[inline]
pub const fn decode_shader_template_index(binding: u32) -> Option<usize> {
    decode_dsl_subslot(binding, ACTION_SHADER_TEMPLATE_INSERT)
}
