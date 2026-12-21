//! Expression & built-in function typechecking and constant evaluation for Formula DSL (s-911).
//!
//! Guarantees:
//! - Enforces port type rules identical to `kernel::formula_eval` fail-closed.
//! - Constant-folds literal `vec3`/`quat` initializers and rejects non-constant `var` initializers.
//!
//! Non-guarantees:
//! - Runtime division-by-zero or axis-length checks (handled fail-closed in `formula_eval`).

#![forbid(unsafe_code)]

use super::super::super::formula_types::{
    FormulaFieldChannel, FormulaOp, FormulaValue, FormulaValueType,
};
use super::super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};
use super::super::syntax::{
    ParsedBinaryOp, ParsedExpr, ParsedExprKind, ParsedProgram, ParsedUnaryOp,
};
use super::lower::{DraftNode, LowerCtx, SymbolEntry};

impl LowerCtx {
    pub(super) fn lower_expr(
        &mut self,
        expr: &ParsedExpr,
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        self.enter_eval_depth(expr.span)?;
        let res = self.lower_expr_inner(expr, program);
        self.eval_depth -= 1;
        res
    }

    fn lower_expr_inner(
        &mut self,
        expr: &ParsedExpr,
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        let span = expr.span;
        match &expr.kind {
            ParsedExprKind::BoolLit(b) => {
                let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::Bool);
                n.const_value = FormulaValue::Bool(*b);
                Ok((self.push_node(n, span)?, FormulaValueType::Bool))
            }
            ParsedExprKind::IntLit(i) => {
                let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::I32);
                n.const_value = FormulaValue::I32(*i);
                Ok((self.push_node(n, span)?, FormulaValueType::I32))
            }
            ParsedExprKind::FloatLit(f) => {
                let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::F32);
                n.const_value = FormulaValue::F32(*f);
                Ok((self.push_node(n, span)?, FormulaValueType::F32))
            }
            ParsedExprKind::EntityLit(eid) => {
                let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::EntityRef);
                n.source_entity = *eid;
                n.const_value = FormulaValue::EntityRef(*eid);
                Ok((self.push_node(n, span)?, FormulaValueType::EntityRef))
            }
            ParsedExprKind::CompLit(cid) => {
                let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::ComponentRef);
                n.target_ext_comp = *cid;
                n.const_value = FormulaValue::ComponentRef(*cid);
                Ok((self.push_node(n, span)?, FormulaValueType::ComponentRef))
            }
            ParsedExprKind::Ident(name) => match self.symbols.get(name).cloned() {
                Some(SymbolEntry::BindCompField {
                    node_idx,
                    value_type,
                    ..
                })
                | Some(SymbolEntry::StateVar {
                    node_idx,
                    value_type,
                })
                | Some(SymbolEntry::LetResolved {
                    node_idx,
                    value_type,
                }) => Ok((node_idx, value_type)),
                Some(SymbolEntry::LetPending { .. }) => self.resolve_let(name, span, program),
                Some(SymbolEntry::BindComp { component_id }) => {
                    let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::ComponentRef);
                    n.target_ext_comp = component_id;
                    n.const_value = FormulaValue::ComponentRef(component_id);
                    Ok((self.push_node(n, span)?, FormulaValueType::ComponentRef))
                }
                Some(SymbolEntry::BindEntity { entity_id }) => {
                    let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::EntityRef);
                    n.source_entity = entity_id;
                    n.const_value = FormulaValue::EntityRef(entity_id);
                    Ok((self.push_node(n, span)?, FormulaValueType::EntityRef))
                }
                None => Err(FormulaDslError::new(
                    span,
                    FormulaDslErrorKind::UndefinedSymbol { name: name.clone() },
                )),
            },
            ParsedExprKind::Unary { op, operand } => {
                let (a_idx, a_ty) = self.lower_expr(operand, program)?;
                match op {
                    ParsedUnaryOp::Not => {
                        if a_ty != FormulaValueType::Bool {
                            return Err(type_mismatch(span, "Bool", a_ty.as_str()));
                        }
                        let mut n = DraftNode::blank(FormulaOp::Not, FormulaValueType::Bool);
                        n.in_a_node = Some(a_idx);
                        Ok((self.push_node(n, span)?, FormulaValueType::Bool))
                    }
                    ParsedUnaryOp::Neg => {
                        if !matches!(
                            a_ty,
                            FormulaValueType::F32 | FormulaValueType::I32 | FormulaValueType::Vec3
                        ) {
                            return Err(type_mismatch(span, "F32, I32, or Vec3", a_ty.as_str()));
                        }
                        let mut n = DraftNode::blank(FormulaOp::Neg, a_ty);
                        n.in_a_node = Some(a_idx);
                        Ok((self.push_node(n, span)?, a_ty))
                    }
                }
            }
            ParsedExprKind::Binary { op, lhs, rhs } => {
                let (a_idx, a_ty) = self.lower_expr(lhs, program)?;
                let (b_idx, b_ty) = self.lower_expr(rhs, program)?;
                let (fop, out_ty) = check_binary_op(span, *op, a_ty, b_ty)?;
                let mut n = DraftNode::blank(fop, out_ty);
                n.in_a_node = Some(a_idx);
                n.in_b_node = Some(b_idx);
                Ok((self.push_node(n, span)?, out_ty))
            }
            ParsedExprKind::Channel { base, channel } => {
                let (a_idx, a_ty) = self.lower_expr(base, program)?;
                let valid = matches!(
                    (a_ty, channel),
                    (
                        FormulaValueType::Vec3,
                        FormulaFieldChannel::X | FormulaFieldChannel::Y | FormulaFieldChannel::Z
                    ) | (
                        FormulaValueType::Quat,
                        FormulaFieldChannel::X
                            | FormulaFieldChannel::Y
                            | FormulaFieldChannel::Z
                            | FormulaFieldChannel::W
                    )
                );
                if !valid {
                    return Err(type_mismatch(
                        span,
                        "Vec3 (.x/.y/.z) or Quat (.x/.y/.z/.w)",
                        a_ty.as_str(),
                    ));
                }
                let mut n = DraftNode::blank(FormulaOp::ExtractChannel, FormulaValueType::F32);
                n.in_a_node = Some(a_idx);
                n.field_channel = *channel;
                Ok((self.push_node(n, span)?, FormulaValueType::F32))
            }
            ParsedExprKind::Call { name, args } => self.lower_call(span, name, args, program),
        }
    }

    fn lower_call(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        match name {
            "lerp" => {
                if args.len() != 3 {
                    return Err(invalid_arity(span, name, "3", args.len()));
                }
                let (a, ta) = self.lower_expr(&args[0], program)?;
                let (b, tb) = self.lower_expr(&args[1], program)?;
                let (t, tt) = self.lower_expr(&args[2], program)?;
                if tt != FormulaValueType::F32 {
                    return Err(type_mismatch(args[2].span, "F32", tt.as_str()));
                }
                if ta != tb || !matches!(ta, FormulaValueType::F32 | FormulaValueType::Vec3) {
                    return Err(type_mismatch(
                        span,
                        "matching F32 or Vec3 operands",
                        &format!("{}, {}", ta.as_str(), tb.as_str()),
                    ));
                }
                let mut n = DraftNode::blank(FormulaOp::Lerp, ta);
                n.in_a_node = Some(a);
                n.in_b_node = Some(b);
                n.in_c_node = Some(t);
                Ok((self.push_node(n, span)?, ta))
            }
            "clamp" => {
                if args.len() != 3 {
                    return Err(invalid_arity(span, name, "3", args.len()));
                }
                let (x, tx) = self.lower_expr(&args[0], program)?;
                let (lo, tlo) = self.lower_expr(&args[1], program)?;
                let (hi, thi) = self.lower_expr(&args[2], program)?;
                if tx != tlo
                    || tx != thi
                    || !matches!(tx, FormulaValueType::F32 | FormulaValueType::I32)
                {
                    return Err(type_mismatch(
                        span,
                        "matching F32 or I32 operands",
                        &format!("{}, {}, {}", tx.as_str(), tlo.as_str(), thi.as_str()),
                    ));
                }
                let mut n = DraftNode::blank(FormulaOp::Clamp, tx);
                n.in_a_node = Some(x);
                n.in_b_node = Some(lo);
                n.in_c_node = Some(hi);
                Ok((self.push_node(n, span)?, tx))
            }
            "select" => {
                if args.len() != 3 {
                    return Err(invalid_arity(span, name, "3", args.len()));
                }
                let (c, tc) = self.lower_expr(&args[0], program)?;
                let (a, ta) = self.lower_expr(&args[1], program)?;
                let (b, tb) = self.lower_expr(&args[2], program)?;
                if tc != FormulaValueType::Bool {
                    return Err(type_mismatch(args[0].span, "Bool", tc.as_str()));
                }
                if ta != tb {
                    return Err(type_mismatch(args[2].span, ta.as_str(), tb.as_str()));
                }
                let mut n = DraftNode::blank(FormulaOp::Select, ta);
                n.in_a_node = Some(c);
                n.in_b_node = Some(a);
                n.in_c_node = Some(b);
                Ok((self.push_node(n, span)?, ta))
            }
            "vec3" => {
                if args.len() != 3 {
                    return Err(invalid_arity(span, name, "3", args.len()));
                }
                if let (
                    ParsedExprKind::FloatLit(x),
                    ParsedExprKind::FloatLit(y),
                    ParsedExprKind::FloatLit(z),
                ) = (&args[0].kind, &args[1].kind, &args[2].kind)
                {
                    let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::Vec3);
                    n.const_value = FormulaValue::Vec3([*x, *y, *z]);
                    return Ok((self.push_node(n, span)?, FormulaValueType::Vec3));
                }
                let (x, tx) = self.lower_expr(&args[0], program)?;
                let (y, ty) = self.lower_expr(&args[1], program)?;
                let (z, tz) = self.lower_expr(&args[2], program)?;
                for (a, t) in [(&args[0], tx), (&args[1], ty), (&args[2], tz)] {
                    if t != FormulaValueType::F32 {
                        return Err(type_mismatch(a.span, "F32", t.as_str()));
                    }
                }
                let mut n = DraftNode::blank(FormulaOp::MakeVec3, FormulaValueType::Vec3);
                n.in_a_node = Some(x);
                n.in_b_node = Some(y);
                n.in_c_node = Some(z);
                Ok((self.push_node(n, span)?, FormulaValueType::Vec3))
            }
            "quat" => match args.len() {
                4 => {
                    let q = eval_const_quat(args, span)?;
                    let mut n = DraftNode::blank(FormulaOp::Const, FormulaValueType::Quat);
                    n.const_value = q;
                    Ok((self.push_node(n, span)?, FormulaValueType::Quat))
                }
                2 => {
                    let (axis, ta) = self.lower_expr(&args[0], program)?;
                    let (ang, tb) = self.lower_expr(&args[1], program)?;
                    if ta != FormulaValueType::Vec3 {
                        return Err(type_mismatch(args[0].span, "Vec3", ta.as_str()));
                    }
                    if tb != FormulaValueType::F32 {
                        return Err(type_mismatch(args[1].span, "F32", tb.as_str()));
                    }
                    let mut n = DraftNode::blank(FormulaOp::MakeQuat, FormulaValueType::Quat);
                    n.in_a_node = Some(axis);
                    n.in_b_node = Some(ang);
                    Ok((self.push_node(n, span)?, FormulaValueType::Quat))
                }
                3 => {
                    let (rx, tx) = self.lower_expr(&args[0], program)?;
                    let (ry, ty) = self.lower_expr(&args[1], program)?;
                    let (rz, tz) = self.lower_expr(&args[2], program)?;
                    for (a, t) in [(&args[0], tx), (&args[1], ty), (&args[2], tz)] {
                        if t != FormulaValueType::F32 {
                            return Err(type_mismatch(a.span, "F32", t.as_str()));
                        }
                    }
                    let mut n = DraftNode::blank(FormulaOp::MakeQuat, FormulaValueType::Quat);
                    n.in_a_node = Some(rx);
                    n.in_b_node = Some(ry);
                    n.in_c_node = Some(rz);
                    Ok((self.push_node(n, span)?, FormulaValueType::Quat))
                }
                found => Err(invalid_arity(span, name, "2, 3, or 4", found)),
            },
            _ => Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::UndefinedSymbol {
                    name: name.to_owned(),
                },
            )),
        }
    }
}

pub(super) fn eval_const_expr(
    expr: &ParsedExpr,
    expected: FormulaValueType,
) -> Result<FormulaValue, FormulaDslError> {
    let val = match &expr.kind {
        ParsedExprKind::BoolLit(b) => FormulaValue::Bool(*b),
        ParsedExprKind::IntLit(i) => FormulaValue::I32(*i),
        ParsedExprKind::FloatLit(f) => FormulaValue::F32(*f),
        ParsedExprKind::EntityLit(eid) => FormulaValue::EntityRef(*eid),
        ParsedExprKind::CompLit(cid) => FormulaValue::ComponentRef(*cid),
        ParsedExprKind::Call { name, args } if name == "vec3" && args.len() == 3 => {
            let x = expect_const_f32(&args[0])?;
            let y = expect_const_f32(&args[1])?;
            let z = expect_const_f32(&args[2])?;
            FormulaValue::Vec3([x, y, z])
        }
        ParsedExprKind::Call { name, args } if name == "quat" && args.len() == 4 => {
            eval_const_quat(args, expr.span)?
        }
        _ => {
            return Err(FormulaDslError::new(
                expr.span,
                FormulaDslErrorKind::InvalidLiteral {
                    detail: "var initializer must be a constant literal",
                },
            ));
        }
    };
    if val.value_type() != expected {
        return Err(type_mismatch(
            expr.span,
            expected.as_str(),
            val.value_type().as_str(),
        ));
    }
    Ok(val)
}

fn expect_const_f32(expr: &ParsedExpr) -> Result<f32, FormulaDslError> {
    match expr.kind {
        ParsedExprKind::FloatLit(f) => Ok(f),
        _ => Err(FormulaDslError::new(
            expr.span,
            FormulaDslErrorKind::InvalidLiteral {
                detail: "expected f32 constant literal",
            },
        )),
    }
}

fn eval_const_quat(
    args: &[ParsedExpr],
    span: FormulaDslSpan,
) -> Result<FormulaValue, FormulaDslError> {
    if args.len() != 4 {
        return Err(invalid_arity(span, "quat", "4", args.len()));
    }
    let x = expect_const_f32(&args[0])?;
    let y = expect_const_f32(&args[1])?;
    let z = expect_const_f32(&args[2])?;
    let w = expect_const_f32(&args[3])?;
    Ok(FormulaValue::Quat([x, y, z, w]))
}

fn check_binary_op(
    span: FormulaDslSpan,
    op: ParsedBinaryOp,
    lhs: FormulaValueType,
    rhs: FormulaValueType,
) -> Result<(FormulaOp, FormulaValueType), FormulaDslError> {
    match op {
        ParsedBinaryOp::Add | ParsedBinaryOp::Sub | ParsedBinaryOp::Mul | ParsedBinaryOp::Div => {
            if lhs != rhs
                || !matches!(
                    lhs,
                    FormulaValueType::F32 | FormulaValueType::I32 | FormulaValueType::Vec3
                )
            {
                return Err(type_mismatch(
                    span,
                    "matching F32, I32, or Vec3 operands",
                    &format!("{}, {}", lhs.as_str(), rhs.as_str()),
                ));
            }
            let fop = match op {
                ParsedBinaryOp::Add => FormulaOp::Add,
                ParsedBinaryOp::Sub => FormulaOp::Sub,
                ParsedBinaryOp::Mul => FormulaOp::Mul,
                ParsedBinaryOp::Div => FormulaOp::Div,
                _ => FormulaOp::Add,
            };
            Ok((fop, lhs))
        }
        ParsedBinaryOp::Eq | ParsedBinaryOp::Ne => {
            if lhs != rhs {
                return Err(type_mismatch(span, lhs.as_str(), rhs.as_str()));
            }
            let fop = if op == ParsedBinaryOp::Eq {
                FormulaOp::Eq
            } else {
                FormulaOp::Ne
            };
            Ok((fop, FormulaValueType::Bool))
        }
        ParsedBinaryOp::Lt | ParsedBinaryOp::Le | ParsedBinaryOp::Gt | ParsedBinaryOp::Ge => {
            if lhs != rhs || !matches!(lhs, FormulaValueType::F32 | FormulaValueType::I32) {
                return Err(type_mismatch(
                    span,
                    "matching F32 or I32 operands",
                    &format!("{}, {}", lhs.as_str(), rhs.as_str()),
                ));
            }
            let fop = match op {
                ParsedBinaryOp::Lt => FormulaOp::Lt,
                ParsedBinaryOp::Le => FormulaOp::Le,
                ParsedBinaryOp::Gt => FormulaOp::Gt,
                ParsedBinaryOp::Ge => FormulaOp::Ge,
                _ => FormulaOp::Lt,
            };
            Ok((fop, FormulaValueType::Bool))
        }
        ParsedBinaryOp::And | ParsedBinaryOp::Or => {
            if lhs != FormulaValueType::Bool || rhs != FormulaValueType::Bool {
                return Err(type_mismatch(
                    span,
                    "Bool, Bool",
                    &format!("{}, {}", lhs.as_str(), rhs.as_str()),
                ));
            }
            let fop = if op == ParsedBinaryOp::And {
                FormulaOp::And
            } else {
                FormulaOp::Or
            };
            Ok((fop, FormulaValueType::Bool))
        }
    }
}

pub(super) fn type_mismatch(span: FormulaDslSpan, expected: &str, found: &str) -> FormulaDslError {
    FormulaDslError::new(
        span,
        FormulaDslErrorKind::TypeMismatch {
            expected: expected.to_owned(),
            found: found.to_owned(),
        },
    )
}

fn invalid_arity(
    span: FormulaDslSpan,
    func: &str,
    expected: &'static str,
    found: usize,
) -> FormulaDslError {
    FormulaDslError::new(
        span,
        FormulaDslErrorKind::InvalidArity {
            func: func.to_owned(),
            expected,
            found,
        },
    )
}
