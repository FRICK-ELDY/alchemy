//! Expression typechecking and constant evaluation for Shader text DSL (s-1048).
//!
//! Guarantees:
//! - Enforces port type rules identical to [`super::super::super::typecheck`] fail-closed.
//! - Constant-folds literal `param` defaults and vector/color literals.
//!
//! Non-guarantees:
//! - Built-in function call lowering (see [`super::builtins`]).

#![forbid(unsafe_code)]

use super::super::super::types::{ShaderOp, ShaderValueType};
use super::super::error::{ShaderDslError, ShaderDslErrorKind, ShaderDslSpan};
use super::super::syntax::{ParsedBinaryOp, ParsedExpr, ParsedExprKind, ParsedProgram};
use super::lower::{DraftNode, LowerCtx, SymbolEntry};

impl LowerCtx {
    pub(super) fn lower_expr(
        &mut self,
        expr: &ParsedExpr,
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        self.enter_eval_depth(expr.span)?;
        let res = self.lower_expr_inner(expr, program);
        self.eval_depth -= 1;
        res
    }

    fn lower_expr_inner(
        &mut self,
        expr: &ParsedExpr,
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        let span = expr.span;
        match &expr.kind {
            ParsedExprKind::FloatLit(v) => {
                let mut n = DraftNode::blank(ShaderOp::Const, ShaderValueType::Float);
                n.const_f32x4 = [*v, 0.0, 0.0, 0.0];
                Ok((self.push_node(n, span)?, ShaderValueType::Float))
            }
            ParsedExprKind::Ident(name) => match self.symbols.get(name).cloned() {
                Some(SymbolEntry::Param {
                    node_idx,
                    value_type,
                })
                | Some(SymbolEntry::LetResolved {
                    node_idx,
                    value_type,
                }) => Ok((node_idx, value_type)),
                Some(SymbolEntry::Tex { node_idx }) => Ok((node_idx, ShaderValueType::Texture2D)),
                Some(SymbolEntry::LetPending { .. }) => self.resolve_let(name, span, program),
                None => Err(ShaderDslError::new(
                    span,
                    ShaderDslErrorKind::UndefinedSymbol { name: name.clone() },
                )),
            },
            ParsedExprKind::Neg(operand) => {
                let (a_idx, a_ty) = self.lower_expr(operand, program)?;
                if !a_ty.is_arithmetic() {
                    return Err(type_mismatch(
                        span,
                        "Float, Vec2, Vec3, Vec4, or Color",
                        a_ty.as_str(),
                    ));
                }
                let mut n = DraftNode::blank(ShaderOp::Neg, a_ty);
                n.inputs[0] = Some(a_idx);
                Ok((self.push_node(n, span)?, a_ty))
            }
            ParsedExprKind::Binary { op, lhs, rhs } => {
                let (a_idx, a_ty) = self.lower_expr(lhs, program)?;
                let (b_idx, b_ty) = self.lower_expr(rhs, program)?;
                let (sop, out_ty) = check_binary_op(span, *op, a_ty, b_ty)?;
                let mut n = DraftNode::blank(sop, out_ty);
                n.inputs[0] = Some(a_idx);
                n.inputs[1] = Some(b_idx);
                Ok((self.push_node(n, span)?, out_ty))
            }
            ParsedExprKind::Channel { base, channel } => {
                let (a_idx, a_ty) = self.lower_expr(base, program)?;
                let idx = parse_channel_index(span, channel, a_ty)?;
                let mut n = DraftNode::blank(ShaderOp::ExtractChannel, ShaderValueType::Float);
                n.inputs[0] = Some(a_idx);
                n.param_u32 = idx;
                Ok((self.push_node(n, span)?, ShaderValueType::Float))
            }
            ParsedExprKind::Call { name, args } => self.lower_call(span, name, args, program),
        }
    }
}

pub(super) fn eval_param_default(
    expr: &ParsedExpr,
    expected: ShaderValueType,
) -> Result<[f32; 4], ShaderDslError> {
    match expected {
        ShaderValueType::Float => match expr.kind {
            ParsedExprKind::FloatLit(v) => Ok([v, 0.0, 0.0, 0.0]),
            _ => Err(ShaderDslError::new(
                expr.span,
                ShaderDslErrorKind::InvalidLiteral {
                    detail: "float param default must be a constant float literal",
                },
            )),
        },
        ShaderValueType::Color => eval_const_4_ctor(expr, "color", "color(r, g, b, a)"),
        ShaderValueType::Vec4 => eval_const_4_ctor(expr, "vec4", "vec4(x, y, z, w)"),
        other => Err(type_mismatch(
            expr.span,
            "Float, Color, or Vec4",
            other.as_str(),
        )),
    }
}

fn eval_const_4_ctor(
    expr: &ParsedExpr,
    ctor: &'static str,
    hint: &'static str,
) -> Result<[f32; 4], ShaderDslError> {
    let ParsedExprKind::Call { name, args } = &expr.kind else {
        return Err(ShaderDslError::new(
            expr.span,
            ShaderDslErrorKind::InvalidLiteral { detail: hint },
        ));
    };
    if name != ctor {
        return Err(type_mismatch(expr.span, ctor, name));
    }
    if args.len() != 4 {
        return Err(ShaderDslError::new(
            expr.span,
            ShaderDslErrorKind::InvalidArity {
                func: ctor.to_owned(),
                expected: "4",
                found: args.len(),
            },
        ));
    }
    let mut vals = [0.0f32; 4];
    for (slot, arg) in vals.iter_mut().zip(args.iter()) {
        match arg {
            Some(ParsedExpr {
                kind: ParsedExprKind::FloatLit(v),
                ..
            }) => *slot = *v,
            Some(other) => {
                return Err(ShaderDslError::new(
                    other.span,
                    ShaderDslErrorKind::InvalidLiteral {
                        detail: "param default components must be constant float literals",
                    },
                ));
            }
            None => {
                return Err(ShaderDslError::new(
                    expr.span,
                    ShaderDslErrorKind::InvalidLiteral {
                        detail: "param default components must be constant float literals",
                    },
                ));
            }
        }
    }
    Ok(vals)
}

fn check_binary_op(
    span: ShaderDslSpan,
    op: ParsedBinaryOp,
    lhs: ShaderValueType,
    rhs: ShaderValueType,
) -> Result<(ShaderOp, ShaderValueType), ShaderDslError> {
    if !lhs.is_arithmetic() || !rhs.is_arithmetic() {
        return Err(type_mismatch(
            span,
            "arithmetic types (Float, Vec2, Vec3, Vec4, Color)",
            &format!("{}, {}", lhs.as_str(), rhs.as_str()),
        ));
    }
    match op {
        ParsedBinaryOp::Mul => {
            if lhs == rhs {
                Ok((ShaderOp::Mul, lhs))
            } else if lhs == ShaderValueType::Float {
                Ok((ShaderOp::Mul, rhs))
            } else if rhs == ShaderValueType::Float {
                Ok((ShaderOp::Mul, lhs))
            } else {
                Err(type_mismatch(
                    span,
                    "matching arithmetic types or scalar Float broadcast",
                    &format!("{}, {}", lhs.as_str(), rhs.as_str()),
                ))
            }
        }
        ParsedBinaryOp::Add | ParsedBinaryOp::Sub | ParsedBinaryOp::Div => {
            if lhs != rhs {
                return Err(type_mismatch(span, lhs.as_str(), rhs.as_str()));
            }
            let sop = match op {
                ParsedBinaryOp::Add => ShaderOp::Add,
                ParsedBinaryOp::Sub => ShaderOp::Sub,
                ParsedBinaryOp::Div => ShaderOp::Div,
                ParsedBinaryOp::Mul => ShaderOp::Mul,
            };
            Ok((sop, lhs))
        }
    }
}

fn parse_channel_index(
    span: ShaderDslSpan,
    channel: &str,
    operand_type: ShaderValueType,
) -> Result<u32, ShaderDslError> {
    let idx = match channel {
        "x" | "r" => 0u32,
        "y" | "g" => 1u32,
        "z" | "b" => 2u32,
        "w" | "a" => 3u32,
        _ => {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidChannel {
                    channel: channel.to_owned(),
                    operand_type: operand_type.as_str().to_owned(),
                },
            ));
        }
    };
    match operand_type.channel_count() {
        Some(lanes) if idx < lanes => Ok(idx),
        _ => Err(ShaderDslError::new(
            span,
            ShaderDslErrorKind::InvalidChannel {
                channel: channel.to_owned(),
                operand_type: operand_type.as_str().to_owned(),
            },
        )),
    }
}

pub(super) fn type_mismatch(span: ShaderDslSpan, expected: &str, found: &str) -> ShaderDslError {
    ShaderDslError::new(
        span,
        ShaderDslErrorKind::TypeMismatch {
            expected: expected.to_owned(),
            found: found.to_owned(),
        },
    )
}
