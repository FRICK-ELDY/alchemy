//! Vector ops, vector/color constructors, texture sampling, and standard lilToon/PBS blocks (s-1048).
//!
//! Guarantees:
//! - Constant-folds all-literal `vec2` / `vec3` / `vec4` / `color` calls into [`ShaderOp::Const`].
//! - Supports `_` omitted optional port placeholders on `sample_tex2d`, `toon_ramp`, `rim_light`,
//!   `matcap`, and `pbr_lighting` for lossless round-tripping of sparse graphs.
//!
//! Non-guarantees:
//! - Scalar/vector math dispatch (see [`super::builtins`]).

#![forbid(unsafe_code)]

use super::super::super::types::{ShaderOp, ShaderValueType};
use super::super::error::{ShaderDslError, ShaderDslErrorKind, ShaderDslSpan};
use super::super::syntax::{ParsedExpr, ParsedExprKind, ParsedProgram};
use super::builtins::{expect_required_arg, invalid_arity};
use super::expr::type_mismatch;
use super::lower::{DraftNode, LowerCtx};

impl LowerCtx {
    pub(super) fn lower_dot(
        &mut self,
        span: ShaderDslSpan,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 2 {
            return Err(invalid_arity(span, "dot", "2", args.len()));
        }
        let a_expr = expect_required_arg(span, "dot", args, 0, "2")?;
        let b_expr = expect_required_arg(span, "dot", args, 1, "2")?;
        let (a_idx, a_ty) = self.lower_expr(a_expr, program)?;
        let (b_idx, b_ty) = self.lower_expr(b_expr, program)?;
        if !a_ty.is_vector() {
            return Err(type_mismatch(
                a_expr.span,
                "Vec2, Vec3, or Vec4",
                a_ty.as_str(),
            ));
        }
        if b_ty != a_ty {
            return Err(type_mismatch(b_expr.span, a_ty.as_str(), b_ty.as_str()));
        }
        let mut n = DraftNode::blank(ShaderOp::Dot, ShaderValueType::Float);
        n.inputs[0] = Some(a_idx);
        n.inputs[1] = Some(b_idx);
        Ok((self.push_node(n, span)?, ShaderValueType::Float))
    }

    pub(super) fn lower_vec3_bin(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        op: ShaderOp,
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 2 {
            return Err(invalid_arity(span, name, "2", args.len()));
        }
        let a_expr = expect_required_arg(span, name, args, 0, "2")?;
        let b_expr = expect_required_arg(span, name, args, 1, "2")?;
        let (a_idx, a_ty) = self.lower_expr(a_expr, program)?;
        let (b_idx, b_ty) = self.lower_expr(b_expr, program)?;
        if a_ty != ShaderValueType::Vec3 {
            return Err(type_mismatch(a_expr.span, "Vec3", a_ty.as_str()));
        }
        if b_ty != ShaderValueType::Vec3 {
            return Err(type_mismatch(b_expr.span, "Vec3", b_ty.as_str()));
        }
        let mut n = DraftNode::blank(op, ShaderValueType::Vec3);
        n.inputs[0] = Some(a_idx);
        n.inputs[1] = Some(b_idx);
        Ok((self.push_node(n, span)?, ShaderValueType::Vec3))
    }

    pub(super) fn lower_length(
        &mut self,
        span: ShaderDslSpan,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 1 {
            return Err(invalid_arity(span, "length", "1", args.len()));
        }
        let a_expr = expect_required_arg(span, "length", args, 0, "1")?;
        let (a_idx, a_ty) = self.lower_expr(a_expr, program)?;
        if !a_ty.is_vector() {
            return Err(type_mismatch(
                a_expr.span,
                "Vec2, Vec3, or Vec4",
                a_ty.as_str(),
            ));
        }
        let mut n = DraftNode::blank(ShaderOp::Length, ShaderValueType::Float);
        n.inputs[0] = Some(a_idx);
        Ok((self.push_node(n, span)?, ShaderValueType::Float))
    }

    pub(super) fn lower_normalize(
        &mut self,
        span: ShaderDslSpan,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 1 {
            return Err(invalid_arity(span, "normalize", "1", args.len()));
        }
        let a_expr = expect_required_arg(span, "normalize", args, 0, "1")?;
        let (a_idx, a_ty) = self.lower_expr(a_expr, program)?;
        if !a_ty.is_vector() {
            return Err(type_mismatch(
                a_expr.span,
                "Vec2, Vec3, or Vec4",
                a_ty.as_str(),
            ));
        }
        let mut n = DraftNode::blank(ShaderOp::Normalize, a_ty);
        n.inputs[0] = Some(a_idx);
        Ok((self.push_node(n, span)?, a_ty))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_vec_ctor(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        arity: usize,
        op: ShaderOp,
        out_ty: ShaderValueType,
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        let arity_label = match arity {
            2 => "2",
            3 => "3",
            _ => "4",
        };
        if args.len() != arity {
            return Err(invalid_arity(span, name, arity_label, args.len()));
        }
        let mut const_vals = [0.0f32; 4];
        let mut all_const = true;
        for (i, arg) in args.iter().enumerate() {
            match arg {
                Some(ParsedExpr {
                    kind: ParsedExprKind::FloatLit(v),
                    ..
                }) => const_vals[i] = *v,
                Some(_) => {
                    all_const = false;
                    break;
                }
                None => {
                    return Err(ShaderDslError::new(
                        span,
                        ShaderDslErrorKind::UnexpectedToken {
                            expected: "expression",
                            found: "'_'".to_owned(),
                        },
                    ));
                }
            }
        }
        if all_const {
            let mut n = DraftNode::blank(ShaderOp::Const, out_ty);
            n.const_f32x4 = const_vals;
            return Ok((self.push_node(n, span)?, out_ty));
        }
        let mut n = DraftNode::blank(op, out_ty);
        for (i, slot) in n.inputs.iter_mut().enumerate().take(arity) {
            let arg_expr = expect_required_arg(span, name, args, i, arity_label)?;
            let (idx, ty) = self.lower_expr(arg_expr, program)?;
            if ty != ShaderValueType::Float {
                return Err(type_mismatch(arg_expr.span, "Float", ty.as_str()));
            }
            *slot = Some(idx);
        }
        Ok((self.push_node(n, span)?, out_ty))
    }

    pub(super) fn lower_standard_block(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        let (op, ports): (ShaderOp, &[(bool, ShaderValueType)]) = match name {
            "sample_tex2d" => (
                ShaderOp::SampleTex2D,
                &[
                    (true, ShaderValueType::Texture2D),
                    (false, ShaderValueType::Vec2),
                ],
            ),
            "toon_ramp" => (
                ShaderOp::ToonRamp,
                &[
                    (true, ShaderValueType::Color),
                    (true, ShaderValueType::Color),
                    (false, ShaderValueType::Float),
                    (false, ShaderValueType::Float),
                ],
            ),
            "rim_light" => (
                ShaderOp::RimLight,
                &[
                    (true, ShaderValueType::Color),
                    (false, ShaderValueType::Float),
                    (false, ShaderValueType::Float),
                    (false, ShaderValueType::Float),
                ],
            ),
            "matcap" => (
                ShaderOp::MatCap,
                &[
                    (true, ShaderValueType::Texture2D),
                    (false, ShaderValueType::Color),
                    (false, ShaderValueType::Float),
                    (false, ShaderValueType::Float),
                ],
            ),
            "pbr_lighting" => (
                ShaderOp::PbrLighting,
                &[
                    (true, ShaderValueType::Color),
                    (false, ShaderValueType::Float),
                    (false, ShaderValueType::Float),
                    (false, ShaderValueType::Vec3),
                ],
            ),
            _ => {
                return Err(ShaderDslError::new(
                    span,
                    ShaderDslErrorKind::UnknownFunction {
                        name: name.to_owned(),
                    },
                ));
            }
        };
        self.lower_optional_block(span, name, args, op, ShaderValueType::Color, ports, program)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_optional_block(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        op: ShaderOp,
        out_ty: ShaderValueType,
        ports: &[(bool, ShaderValueType)],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        let min_required = ports.iter().filter(|(req, _)| *req).count();
        let max_args = ports.len();
        if args.len() < min_required || args.len() > max_args {
            let label = match (min_required, max_args) {
                (1, 2) => "1..=2",
                (1, 4) => "1..=4",
                (2, 4) => "2..=4",
                _ => "valid argument count",
            };
            return Err(invalid_arity(span, name, label, args.len()));
        }
        let mut n = DraftNode::blank(op, out_ty);
        for (port_idx, &(required, expected_ty)) in ports.iter().enumerate() {
            match args.get(port_idx).and_then(|opt| opt.as_ref()) {
                Some(arg_expr) => {
                    let (idx, ty) = self.lower_expr(arg_expr, program)?;
                    if ty != expected_ty {
                        return Err(type_mismatch(
                            arg_expr.span,
                            expected_ty.as_str(),
                            ty.as_str(),
                        ));
                    }
                    n.inputs[port_idx] = Some(idx);
                }
                None if required => {
                    return Err(ShaderDslError::new(
                        span,
                        ShaderDslErrorKind::UnexpectedToken {
                            expected: expected_ty.as_str(),
                            found: "'_'".to_owned(),
                        },
                    ));
                }
                None => {}
            }
        }
        Ok((self.push_node(n, span)?, out_ty))
    }
}
