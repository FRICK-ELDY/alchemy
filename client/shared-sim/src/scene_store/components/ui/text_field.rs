//! `TextField` component specification (`UI / Interaction` category, band `4200..=4299` · s-1119).
//!
//! Guarantees:
//! - Defines single-line UTF-8 text input state (`Text`, `Placeholder`, `MaxChars`, `IsPassword`,
//!   `ReadOnly`, colors, and `FontSize`) with fail-closed validation.
//! - Provides [`sanitize_text_field_input`] to strip Unicode/ASCII control characters and enforce
//!   character-count ceilings deterministically without unsafe code or rendering dependencies.
//!
//! Non-guarantees:
//! - Multi-line rich-text editing, HTML rendering, or OS IME / virtual keyboard routing (handled
//!   in `client/app/src/world_ui`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32_prop, decode_f32x4_prop, decode_u32_prop, encode_bool_prop,
    encode_bytes_prop, encode_f32_prop, encode_f32x4_prop, encode_u32_prop, validate_any_bool,
    validate_color_rgba, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Maximum UTF-8 byte length accepted for `TEXT_FIELD_TEXT` on the wire.
pub const TEXT_FIELD_MAX_BYTES: usize = 1024;
/// Maximum UTF-8 byte length accepted for `TEXT_FIELD_PLACEHOLDER` on the wire.
pub const TEXT_FIELD_MAX_PLACEHOLDER_BYTES: usize = 256;
/// Minimum valid `MaxChars` setting.
pub const TEXT_FIELD_MIN_CHARS: u32 = 1;
/// Hard ceiling for `MaxChars`.
pub const TEXT_FIELD_MAX_CHARS_CEILING: u32 = 1024;
/// Default character count limit.
pub const TEXT_FIELD_DEFAULT_MAX_CHARS: u32 = 256;
/// Default foreground text RGBA.
pub const TEXT_FIELD_DEFAULT_TEXT_COLOR: [f32; 4] = [0.95, 0.96, 0.98, 1.0];
/// Default caret RGBA.
pub const TEXT_FIELD_DEFAULT_CARET_COLOR: [f32; 4] = [0.35, 0.85, 1.0, 1.0];
/// Default selection highlight RGBA.
pub const TEXT_FIELD_DEFAULT_SELECTION_COLOR: [f32; 4] = [0.22, 0.48, 0.82, 0.55];
/// Default font size in virtual pixels.
pub const TEXT_FIELD_DEFAULT_FONT_SIZE: f32 = 18.0;

/// Sanitize raw text input for a single-line [`ComponentKind::TextField`]:
/// strips all Unicode/ASCII control characters (`char::is_control`), enforces `max_chars`
/// (clamped to [`TEXT_FIELD_MAX_CHARS_CEILING`]), and enforces [`TEXT_FIELD_MAX_BYTES`].
pub fn sanitize_text_field_input(raw: &str, max_chars: usize) -> String {
    let char_cap = max_chars.min(TEXT_FIELD_MAX_CHARS_CEILING as usize);
    let mut out = String::with_capacity(raw.len().min(TEXT_FIELD_MAX_BYTES));
    let mut count = 0usize;
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if count >= char_cap {
            break;
        }
        if out.len() + ch.len_utf8() > TEXT_FIELD_MAX_BYTES {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

fn validate_text_field_bytes(bytes: &[u8], max_bytes: usize) -> bool {
    if bytes.len() > max_bytes {
        return false;
    }
    let Ok(s) = std::str::from_utf8(bytes) else {
        return false;
    };
    !s.chars().any(char::is_control)
}

fn validate_text_field_content(v: &PropValue) -> bool {
    matches!(v, PropValue::Bytes(b) if validate_text_field_bytes(b, TEXT_FIELD_MAX_BYTES))
}

fn decode_text_field_content(bytes: &[u8]) -> Option<PropValue> {
    validate_text_field_bytes(bytes, TEXT_FIELD_MAX_BYTES).then(|| PropValue::Bytes(bytes.to_vec()))
}

fn validate_text_field_placeholder(v: &PropValue) -> bool {
    matches!(v, PropValue::Bytes(b) if validate_text_field_bytes(b, TEXT_FIELD_MAX_PLACEHOLDER_BYTES))
}

fn decode_text_field_placeholder(bytes: &[u8]) -> Option<PropValue> {
    validate_text_field_bytes(bytes, TEXT_FIELD_MAX_PLACEHOLDER_BYTES)
        .then(|| PropValue::Bytes(bytes.to_vec()))
}

fn validate_max_chars(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::U32(n) if (TEXT_FIELD_MIN_CHARS..=TEXT_FIELD_MAX_CHARS_CEILING).contains(n)
    )
}

fn validate_font_size(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(s) if s.is_finite() && (8.0..=160.0).contains(s))
}

/// Sparse field specifications for [`ComponentKind::TextField`].
pub static TEXT_FIELD_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_TEXT,
        label: "Text",
        kind: FieldValueKind::Utf8Text,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_text_field_content,
        wire_encode: encode_bytes_prop,
        wire_decode: decode_text_field_content,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_PLACEHOLDER,
        label: "Placeholder",
        kind: FieldValueKind::Utf8Text,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_text_field_placeholder,
        wire_encode: encode_bytes_prop,
        wire_decode: decode_text_field_placeholder,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_MAX_CHARS,
        label: "Max Chars",
        kind: FieldValueKind::U32Range {
            min: TEXT_FIELD_MIN_CHARS,
            max: TEXT_FIELD_MAX_CHARS_CEILING,
        },
        default_value: || PropValue::U32(TEXT_FIELD_DEFAULT_MAX_CHARS),
        validate: validate_max_chars,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_IS_PASSWORD,
        label: "Is Password",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_READ_ONLY,
        label: "Read Only",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_TEXT_COLOR,
        label: "Text Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(TEXT_FIELD_DEFAULT_TEXT_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_CARET_COLOR,
        label: "Caret Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(TEXT_FIELD_DEFAULT_CARET_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_SELECTION_COLOR,
        label: "Selection Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(TEXT_FIELD_DEFAULT_SELECTION_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXT_FIELD_FONT_SIZE,
        label: "Font Size",
        kind: FieldValueKind::F32Range {
            min: 8.0,
            max: 160.0,
        },
        default_value: || PropValue::F32(TEXT_FIELD_DEFAULT_FONT_SIZE),
        validate: validate_font_size,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::TextField`].
pub static TEXT_FIELD_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::TextField,
    title: "TextField",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: TEXT_FIELD_FIELD_SPECS,
};
