//! Static port type compatibility checker for [`super::ShaderOp`] nodes (s-1047).
//!
//! Guarantees:
//! - Fail-closed validation of declared output types and connected upstream input port types.
//! - Rejects missing required inputs, type mismatches, and out-of-range channel indices.
//!
//! Non-guarantees:
//! - DAG cycle detection or resource budget enforcement (see [`super::graph`]).

#![forbid(unsafe_code)]

use crate::scene_store::ComponentId;

use super::budget::ShaderValidationError;
use super::types::{ShaderOp, ShaderValueType};

/// Validate output type and connected input port types for one [`ShaderOp`] node (fail-closed).
pub(crate) fn validate_node_types(
    node_id: ComponentId,
    op: ShaderOp,
    out_ty: ShaderValueType,
    param_u32: u32,
    input_types: [Option<ShaderValueType>; 4],
    errors: &mut Vec<ShaderValidationError>,
) {
    if !op.accepts_output_type(out_ty) {
        errors.push(ShaderValidationError::InvalidOutputType {
            node_id,
            op,
            actual: out_ty,
        });
        return;
    }

    match op {
        ShaderOp::ParamFloat
        | ShaderOp::ParamColor
        | ShaderOp::ParamVec4
        | ShaderOp::ParamTexture
        | ShaderOp::Const
        | ShaderOp::Uv0
        | ShaderOp::WorldNormal
        | ShaderOp::ViewDir
        | ShaderOp::WorldPos => {}

        ShaderOp::Neg
        | ShaderOp::Abs
        | ShaderOp::Sin
        | ShaderOp::Cos
        | ShaderOp::Sqrt
        | ShaderOp::Floor
        | ShaderOp::Ceil
        | ShaderOp::Fract
        | ShaderOp::Saturate
        | ShaderOp::OneMinus
        | ShaderOp::Normalize => {
            expect_required(node_id, 0, input_types[0], out_ty, errors);
        }

        ShaderOp::Add
        | ShaderOp::Sub
        | ShaderOp::Div
        | ShaderOp::Min
        | ShaderOp::Max
        | ShaderOp::Pow
        | ShaderOp::Step => {
            expect_required(node_id, 0, input_types[0], out_ty, errors);
            expect_required(node_id, 1, input_types[1], out_ty, errors);
        }

        ShaderOp::Mul => {
            expect_same_or_float(node_id, 0, input_types[0], out_ty, errors);
            expect_same_or_float(node_id, 1, input_types[1], out_ty, errors);
            if matches!(
                (input_types[0], input_types[1]),
                (Some(ShaderValueType::Float), Some(ShaderValueType::Float))
            ) && out_ty != ShaderValueType::Float
            {
                errors.push(ShaderValidationError::TypeMismatch {
                    node_id,
                    port: 0,
                    expected: out_ty.as_str(),
                    actual: ShaderValueType::Float,
                });
            }
        }

        ShaderOp::Lerp => {
            expect_required(node_id, 0, input_types[0], out_ty, errors);
            expect_required(node_id, 1, input_types[1], out_ty, errors);
            expect_same_or_float(node_id, 2, input_types[2], out_ty, errors);
        }

        ShaderOp::Clamp => {
            expect_required(node_id, 0, input_types[0], out_ty, errors);
            expect_same_or_float(node_id, 1, input_types[1], out_ty, errors);
            expect_same_or_float(node_id, 2, input_types[2], out_ty, errors);
        }

        ShaderOp::Smoothstep => {
            expect_same_or_float(node_id, 0, input_types[0], out_ty, errors);
            expect_same_or_float(node_id, 1, input_types[1], out_ty, errors);
            expect_required(node_id, 2, input_types[2], out_ty, errors);
        }

        ShaderOp::Dot => match (input_types[0], input_types[1]) {
            (Some(a), Some(b)) if a.is_vector() && a == b => {}
            (None, _) => {
                errors.push(ShaderValidationError::MissingRequiredInput { node_id, port: 0 })
            }
            (_, None) => {
                errors.push(ShaderValidationError::MissingRequiredInput { node_id, port: 1 })
            }
            (Some(a), _) if !a.is_vector() => errors.push(ShaderValidationError::TypeMismatch {
                node_id,
                port: 0,
                expected: "Vec2|Vec3|Vec4",
                actual: a,
            }),
            (Some(a), Some(b)) => errors.push(ShaderValidationError::TypeMismatch {
                node_id,
                port: 1,
                expected: a.as_str(),
                actual: b,
            }),
        },

        ShaderOp::Cross | ShaderOp::Reflect => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Vec3, errors);
            expect_required(node_id, 1, input_types[1], ShaderValueType::Vec3, errors);
        }

        ShaderOp::Length => match input_types[0] {
            Some(a) if a.is_vector() => {}
            Some(a) => errors.push(ShaderValidationError::TypeMismatch {
                node_id,
                port: 0,
                expected: "Vec2|Vec3|Vec4",
                actual: a,
            }),
            None => errors.push(ShaderValidationError::MissingRequiredInput { node_id, port: 0 }),
        },

        ShaderOp::MakeVec2 => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Float, errors);
            expect_required(node_id, 1, input_types[1], ShaderValueType::Float, errors);
        }

        ShaderOp::MakeVec3 => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Float, errors);
            expect_required(node_id, 1, input_types[1], ShaderValueType::Float, errors);
            expect_required(node_id, 2, input_types[2], ShaderValueType::Float, errors);
        }

        ShaderOp::MakeVec4 => {
            for port in 0..4u8 {
                expect_required(
                    node_id,
                    port,
                    input_types[port as usize],
                    ShaderValueType::Float,
                    errors,
                );
            }
        }

        ShaderOp::ExtractChannel => match input_types[0] {
            Some(src) => match src.channel_count() {
                Some(lanes) if param_u32 < lanes => {}
                Some(_) => errors.push(ShaderValidationError::MalformedNode {
                    component_id: node_id,
                }),
                None => errors.push(ShaderValidationError::TypeMismatch {
                    node_id,
                    port: 0,
                    expected: "Vec2|Vec3|Vec4|Color",
                    actual: src,
                }),
            },
            None => errors.push(ShaderValidationError::MissingRequiredInput { node_id, port: 0 }),
        },

        ShaderOp::SampleTex2D => {
            expect_required(
                node_id,
                0,
                input_types[0],
                ShaderValueType::Texture2D,
                errors,
            );
            expect_optional(node_id, 1, input_types[1], ShaderValueType::Vec2, errors);
        }

        ShaderOp::ToonRamp => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Color, errors);
            expect_required(node_id, 1, input_types[1], ShaderValueType::Color, errors);
            expect_optional(node_id, 2, input_types[2], ShaderValueType::Float, errors);
            expect_optional(node_id, 3, input_types[3], ShaderValueType::Float, errors);
        }

        ShaderOp::RimLight => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Color, errors);
            expect_optional(node_id, 1, input_types[1], ShaderValueType::Float, errors);
            expect_optional(node_id, 2, input_types[2], ShaderValueType::Float, errors);
            expect_optional(node_id, 3, input_types[3], ShaderValueType::Float, errors);
        }

        ShaderOp::MatCap => {
            expect_required(
                node_id,
                0,
                input_types[0],
                ShaderValueType::Texture2D,
                errors,
            );
            expect_optional(node_id, 1, input_types[1], ShaderValueType::Color, errors);
            expect_optional(node_id, 2, input_types[2], ShaderValueType::Float, errors);
            expect_optional(node_id, 3, input_types[3], ShaderValueType::Float, errors);
        }

        ShaderOp::PbrLighting => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Color, errors);
            expect_optional(node_id, 1, input_types[1], ShaderValueType::Float, errors);
            expect_optional(node_id, 2, input_types[2], ShaderValueType::Float, errors);
            expect_optional(node_id, 3, input_types[3], ShaderValueType::Vec3, errors);
        }

        ShaderOp::SurfaceOut => {
            expect_required(node_id, 0, input_types[0], ShaderValueType::Color, errors);
            expect_optional(node_id, 1, input_types[1], ShaderValueType::Color, errors);
            expect_optional(node_id, 2, input_types[2], ShaderValueType::Float, errors);
            expect_optional(node_id, 3, input_types[3], ShaderValueType::Vec3, errors);
        }
    }
}

fn expect_required(
    node_id: ComponentId,
    port: u8,
    actual: Option<ShaderValueType>,
    expected: ShaderValueType,
    errors: &mut Vec<ShaderValidationError>,
) {
    match actual {
        Some(ty) if ty == expected => {}
        Some(ty) => errors.push(ShaderValidationError::TypeMismatch {
            node_id,
            port,
            expected: expected.as_str(),
            actual: ty,
        }),
        None => errors.push(ShaderValidationError::MissingRequiredInput { node_id, port }),
    }
}

fn expect_optional(
    node_id: ComponentId,
    port: u8,
    actual: Option<ShaderValueType>,
    expected: ShaderValueType,
    errors: &mut Vec<ShaderValidationError>,
) {
    if let Some(ty) = actual {
        if ty != expected {
            errors.push(ShaderValidationError::TypeMismatch {
                node_id,
                port,
                expected: expected.as_str(),
                actual: ty,
            });
        }
    }
}

fn expect_same_or_float(
    node_id: ComponentId,
    port: u8,
    actual: Option<ShaderValueType>,
    expected: ShaderValueType,
    errors: &mut Vec<ShaderValidationError>,
) {
    match actual {
        Some(ty) if ty == expected || ty == ShaderValueType::Float => {}
        Some(ty) => errors.push(ShaderValidationError::TypeMismatch {
            node_id,
            port,
            expected: expected.as_str(),
            actual: ty,
        }),
        None => errors.push(ShaderValidationError::MissingRequiredInput { node_id, port }),
    }
}
