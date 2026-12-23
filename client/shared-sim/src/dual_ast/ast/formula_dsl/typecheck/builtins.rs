//! Built-in function call typechecking and lowering for Formula DSL (s-911 / s-1056).
//!
//! Guarantees:
//! - Enforces argument arity and port type rules identical to `kernel::formula_eval` /
//!   `kernel::formula_math` fail-closed.
//! - Supports all math, vector, quaternion, and time built-ins with deterministic AST output.
//!
//! Non-guarantees:
//! - Runtime domain checks such as division by zero, negative `sqrt`, or zero-length `normalize`
//!   (handled fail-closed in `kernel::formula_math`).

#![forbid(unsafe_code)]

use super::super::super::formula_types::{FormulaOp, FormulaValue, FormulaValueType};
use super::super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};
use super::super::syntax::{ParsedExpr, ParsedExprKind, ParsedProgram};
use super::expr::{eval_const_quat, type_mismatch};
use super::lower::{DraftNode, LowerCtx};

impl LowerCtx {
    pub(super) fn lower_call(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        match name {
            "lerp" => self.lower_lerp(span, args, program),
            "clamp" => self.lower_clamp(span, args, program),
            "select" => self.lower_select(span, args, program),
            "vec3" => self.lower_vec3(span, args, program),
            "quat" => self.lower_quat(span, args, program),
            "sin" => self.lower_unary_f32(span, name, FormulaOp::Sin, args, program),
            "cos" => self.lower_unary_f32(span, name, FormulaOp::Cos, args, program),
            "sqrt" => self.lower_unary_f32(span, name, FormulaOp::Sqrt, args, program),
            "floor" => self.lower_unary_f32(span, name, FormulaOp::Floor, args, program),
            "ceil" => self.lower_unary_f32(span, name, FormulaOp::Ceil, args, program),
            "abs" => self.lower_abs(span, args, program),
            "min" => self.lower_min_max(span, name, FormulaOp::Min, args, program),
            "max" => self.lower_min_max(span, name, FormulaOp::Max, args, program),
            "pow" => self.lower_binary_f32(span, name, FormulaOp::Pow, args, program),
            "mod" => self.lower_mod(span, args, program),
            "smoothstep" => self.lower_smoothstep(span, args, program),
            "dot" => self.lower_binary_vec3(
                span,
                name,
                FormulaOp::Dot,
                FormulaValueType::F32,
                args,
                program,
            ),
            "cross" => self.lower_binary_vec3(
                span,
                name,
                FormulaOp::Cross,
                FormulaValueType::Vec3,
                args,
                program,
            ),
            "length" => self.lower_unary_vec3(
                span,
                name,
                FormulaOp::Length,
                FormulaValueType::F32,
                args,
                program,
            ),
            "normalize" => self.lower_unary_vec3(
                span,
                name,
                FormulaOp::Normalize,
                FormulaValueType::Vec3,
                args,
                program,
            ),
            "distance" => self.lower_binary_vec3(
                span,
                name,
                FormulaOp::Distance,
                FormulaValueType::F32,
                args,
                program,
            ),
            "elapsed_time" => self.lower_nullary_f32(span, name, FormulaOp::ElapsedTime, args),
            "delta_time" => self.lower_nullary_f32(span, name, FormulaOp::DeltaTime, args),
            _ => Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::UndefinedSymbol {
                    name: name.to_owned(),
                },
            )),
        }
    }

    fn lower_nullary_f32(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        op: FormulaOp,
        args: &[ParsedExpr],
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if !args.is_empty() {
            return Err(invalid_arity(span, name, "0", args.len()));
        }
        let n = DraftNode::blank(op, FormulaValueType::F32);
        Ok((self.push_node(n, span)?, FormulaValueType::F32))
    }

    fn lower_unary_f32(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        op: FormulaOp,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 1 {
            return Err(invalid_arity(span, name, "1", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        if ta != FormulaValueType::F32 {
            return Err(type_mismatch(args[0].span, "F32", ta.as_str()));
        }
        let mut n = DraftNode::blank(op, FormulaValueType::F32);
        n.in_a_node = Some(a);
        Ok((self.push_node(n, span)?, FormulaValueType::F32))
    }

    fn lower_binary_f32(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        op: FormulaOp,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 2 {
            return Err(invalid_arity(span, name, "2", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        let (b, tb) = self.lower_expr(&args[1], program)?;
        if ta != FormulaValueType::F32 {
            return Err(type_mismatch(args[0].span, "F32", ta.as_str()));
        }
        if tb != FormulaValueType::F32 {
            return Err(type_mismatch(args[1].span, "F32", tb.as_str()));
        }
        let mut n = DraftNode::blank(op, FormulaValueType::F32);
        n.in_a_node = Some(a);
        n.in_b_node = Some(b);
        Ok((self.push_node(n, span)?, FormulaValueType::F32))
    }

    fn lower_unary_vec3(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        op: FormulaOp,
        out_ty: FormulaValueType,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 1 {
            return Err(invalid_arity(span, name, "1", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        if ta != FormulaValueType::Vec3 {
            return Err(type_mismatch(args[0].span, "Vec3", ta.as_str()));
        }
        let mut n = DraftNode::blank(op, out_ty);
        n.in_a_node = Some(a);
        Ok((self.push_node(n, span)?, out_ty))
    }

    fn lower_binary_vec3(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        op: FormulaOp,
        out_ty: FormulaValueType,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 2 {
            return Err(invalid_arity(span, name, "2", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        let (b, tb) = self.lower_expr(&args[1], program)?;
        if ta != FormulaValueType::Vec3 {
            return Err(type_mismatch(args[0].span, "Vec3", ta.as_str()));
        }
        if tb != FormulaValueType::Vec3 {
            return Err(type_mismatch(args[1].span, "Vec3", tb.as_str()));
        }
        let mut n = DraftNode::blank(op, out_ty);
        n.in_a_node = Some(a);
        n.in_b_node = Some(b);
        Ok((self.push_node(n, span)?, out_ty))
    }

    fn lower_abs(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 1 {
            return Err(invalid_arity(span, "abs", "1", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        if !matches!(
            ta,
            FormulaValueType::F32 | FormulaValueType::I32 | FormulaValueType::Vec3
        ) {
            return Err(type_mismatch(
                args[0].span,
                "F32, I32, or Vec3",
                ta.as_str(),
            ));
        }
        let mut n = DraftNode::blank(FormulaOp::Abs, ta);
        n.in_a_node = Some(a);
        Ok((self.push_node(n, span)?, ta))
    }

    fn lower_min_max(
        &mut self,
        span: FormulaDslSpan,
        name: &str,
        op: FormulaOp,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 2 {
            return Err(invalid_arity(span, name, "2", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        let (b, tb) = self.lower_expr(&args[1], program)?;
        if ta != tb
            || !matches!(
                ta,
                FormulaValueType::F32 | FormulaValueType::I32 | FormulaValueType::Vec3
            )
        {
            return Err(type_mismatch(
                span,
                "matching F32, I32, or Vec3 operands",
                &format!("{}, {}", ta.as_str(), tb.as_str()),
            ));
        }
        let mut n = DraftNode::blank(op, ta);
        n.in_a_node = Some(a);
        n.in_b_node = Some(b);
        Ok((self.push_node(n, span)?, ta))
    }

    fn lower_mod(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 2 {
            return Err(invalid_arity(span, "mod", "2", args.len()));
        }
        let (a, ta) = self.lower_expr(&args[0], program)?;
        let (b, tb) = self.lower_expr(&args[1], program)?;
        if ta != tb || !matches!(ta, FormulaValueType::F32 | FormulaValueType::I32) {
            return Err(type_mismatch(
                span,
                "matching F32 or I32 operands",
                &format!("{}, {}", ta.as_str(), tb.as_str()),
            ));
        }
        let mut n = DraftNode::blank(FormulaOp::Mod, ta);
        n.in_a_node = Some(a);
        n.in_b_node = Some(b);
        Ok((self.push_node(n, span)?, ta))
    }

    fn lower_smoothstep(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "smoothstep", "3", args.len()));
        }
        let (e0, t0) = self.lower_expr(&args[0], program)?;
        let (e1, t1) = self.lower_expr(&args[1], program)?;
        let (x, tx) = self.lower_expr(&args[2], program)?;
        for (arg, ty) in [(&args[0], t0), (&args[1], t1), (&args[2], tx)] {
            if ty != FormulaValueType::F32 {
                return Err(type_mismatch(arg.span, "F32", ty.as_str()));
            }
        }
        let mut n = DraftNode::blank(FormulaOp::Smoothstep, FormulaValueType::F32);
        n.in_a_node = Some(e0);
        n.in_b_node = Some(e1);
        n.in_c_node = Some(x);
        Ok((self.push_node(n, span)?, FormulaValueType::F32))
    }

    fn lower_lerp(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "lerp", "3", args.len()));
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

    fn lower_clamp(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "clamp", "3", args.len()));
        }
        let (x, tx) = self.lower_expr(&args[0], program)?;
        let (lo, tlo) = self.lower_expr(&args[1], program)?;
        let (hi, thi) = self.lower_expr(&args[2], program)?;
        if tx != tlo || tx != thi || !matches!(tx, FormulaValueType::F32 | FormulaValueType::I32) {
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

    fn lower_select(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "select", "3", args.len()));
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

    fn lower_vec3(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "vec3", "3", args.len()));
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

    fn lower_quat(
        &mut self,
        span: FormulaDslSpan,
        args: &[ParsedExpr],
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        match args.len() {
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
            found => Err(invalid_arity(span, "quat", "2, 3, or 4", found)),
        }
    }
}

pub(super) fn invalid_arity(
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
