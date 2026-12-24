//! `ContentSizeFitter` component specification (`UI / Layout` category, band `4500..=4599` · s-1119).
//!
//! Guarantees:
//! - Defines independent horizontal and vertical content fit modes (`Unconstrained`, `MinSize`,
//!   `PreferredSize`) with fail-closed validation.
//!
//! Non-guarantees:
//! - Runtime measurement or child bounds fitting (see `client/app/src/world_ui/layout`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_u32_prop, encode_u32_prop, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Fit mode for one axis of [`ComponentKind::ContentSizeFitter`].
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContentFitMode {
    #[default]
    Unconstrained = 0,
    MinSize = 1,
    PreferredSize = 2,
}

impl ContentFitMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Unconstrained),
            1 => Some(Self::MinSize),
            2 => Some(Self::PreferredSize),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

static CONTENT_FIT_MODE_LABELS: &[&str] = &["Unconstrained", "MinSize", "PreferredSize"];

fn validate_fit_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(m) if ContentFitMode::from_u32(*m).is_some())
}

/// Sparse field specifications for [`ComponentKind::ContentSizeFitter`].
pub static CONTENT_SIZE_FITTER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL,
        label: "Horizontal Fit",
        kind: FieldValueKind::U32Enum {
            labels: CONTENT_FIT_MODE_LABELS,
        },
        default_value: || PropValue::U32(ContentFitMode::Unconstrained.as_u32()),
        validate: validate_fit_mode,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CONTENT_SIZE_FITTER_VERTICAL,
        label: "Vertical Fit",
        kind: FieldValueKind::U32Enum {
            labels: CONTENT_FIT_MODE_LABELS,
        },
        default_value: || PropValue::U32(ContentFitMode::Unconstrained.as_u32()),
        validate: validate_fit_mode,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::ContentSizeFitter`].
pub static CONTENT_SIZE_FITTER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ContentSizeFitter,
    title: "ContentSizeFitter",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Layout"],
    arena_summary_bit: None,
    fields: CONTENT_SIZE_FITTER_FIELD_SPECS,
};
