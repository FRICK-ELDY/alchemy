//! Conversion from editable [`FieldSpec`] values to Inspector `PropertySchema` rows.
//!
//! Guarantees:
//! - Maps standard editable `FieldValueKind` variants (`F32Range`, `F32Positive`, `U32Enum`,
//!   `Bool`, `F32x3`, `F32x4`) into `PropertyDescriptor` / `PropertyValue` pairs without mutating state.
//!
//! Non-guarantees:
//! - Locked Driven field rendering (see `driven_field`) or Ref / UTF-8 / Pulse rows (see `component_field`).

use alchemy_shared_sim::{FieldSpec, FieldValueKind, PropValue};

use super::super::super::property_schema::{PropertyDescriptor, PropertyKind, PropertyValue};

/// Convert a standard editable [`FieldSpec`] value into a [`PropertyDescriptor`] / [`PropertyValue`] pair.
pub(super) fn field_spec_to_property_row(
    spec: &'static FieldSpec,
    binding_id: u32,
    value: &PropValue,
) -> Option<(PropertyDescriptor, PropertyValue)> {
    match spec.kind {
        FieldValueKind::F32Range { min, max } => {
            let v = match *value {
                PropValue::F32(f) => f as f64,
                _ => 0.0,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: min as f64,
                        max: max as f64,
                        decimals: 2,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::F32Positive => {
            let v = match *value {
                PropValue::F32(f) => f as f64,
                _ => 0.5,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: 0.5,
                        max: 100.0,
                        decimals: 2,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::U32Enum { labels } => {
            let idx = match *value {
                PropValue::U32(u) => u as usize,
                _ => 0,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Enum { variants: labels },
                    edit_field_ids: &[],
                },
                PropertyValue::Enum(idx),
            ))
        }
        FieldValueKind::U32Range { min, max } => {
            let v = match *value {
                PropValue::U32(u) => f64::from(u),
                _ => f64::from(min),
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: f64::from(min),
                        max: f64::from(max),
                        decimals: 0,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::Bool => {
            let b = match *value {
                PropValue::Bool(v) => v,
                _ => false,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Bool,
                    edit_field_ids: &[],
                },
                PropertyValue::Bool(b),
            ))
        }
        FieldValueKind::F32x3 => {
            let v = match *value {
                PropValue::F32x3(a) => [a[0] as f64, a[1] as f64, a[2] as f64],
                _ => [0.0; 3],
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Vec3 {
                        decimals: 2,
                        axis_labels: ["X", "Y", "Z"],
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Vec3(v),
            ))
        }
        FieldValueKind::F32x4 { labels, .. } => {
            let v = match *value {
                PropValue::F32x4(a) => [a[0] as f64, a[1] as f64, a[2] as f64, a[3] as f64],
                _ => [0.0; 4],
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Vec4 {
                        decimals: 2,
                        axis_labels: labels,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Vec4(v),
            ))
        }
        _ => None,
    }
}
