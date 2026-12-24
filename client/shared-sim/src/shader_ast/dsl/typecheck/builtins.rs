//! Built-in fragment input and scalar/vector math function lowering for Shader DSL (s-1048).
//!
//! Guarantees:
//! - Dispatches all built-in function calls and enforces strict arity and static port type rules
//!   matching [`super::super::super::typecheck`] 1:1.
//!
//! Non-guarantees:
//! - Vector constructors and standard lilToon/PBS blocks (see [`super::blocks`]).

#![forbid(unsafe_code)]

use super::super::super::types::{ShaderOp, ShaderValueType};
use super::super::error::{ShaderDslError, ShaderDslErrorKind, ShaderDslSpan};
use super::super::syntax::{ParsedExpr, ParsedProgram};
use super::expr::type_mismatch;
use super::lower::{DraftNode, LowerCtx};

impl LowerCtx {
    pub(super) fn lower_call(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        match name {
            // Built-in fragment inputs (0 args)
            "uv0" => self.lower_nullary(span, name, args, ShaderOp::Uv0, ShaderValueType::Vec2),
            "world_normal" => self.lower_nullary(
                span,
                name,
                args,
                ShaderOp::WorldNormal,
                ShaderValueType::Vec3,
            ),
            "view_dir" => {
                self.lower_nullary(span, name, args, ShaderOp::ViewDir, ShaderValueType::Vec3)
            }
            "world_pos" => {
                self.lower_nullary(span, name, args, ShaderOp::WorldPos, ShaderValueType::Vec3)
            }

            // Unary arithmetic math (1 arg, T -> T)
            "abs" => self.lower_unary_arith(span, name, args, ShaderOp::Abs, program),
            "sin" => self.lower_unary_arith(span, name, args, ShaderOp::Sin, program),
            "cos" => self.lower_unary_arith(span, name, args, ShaderOp::Cos, program),
            "sqrt" => self.lower_unary_arith(span, name, args, ShaderOp::Sqrt, program),
            "floor" => self.lower_unary_arith(span, name, args, ShaderOp::Floor, program),
            "ceil" => self.lower_unary_arith(span, name, args, ShaderOp::Ceil, program),
            "fract" => self.lower_unary_arith(span, name, args, ShaderOp::Fract, program),
            "saturate" => self.lower_unary_arith(span, name, args, ShaderOp::Saturate, program),
            "one_minus" => self.lower_unary_arith(span, name, args, ShaderOp::OneMinus, program),

            // Binary arithmetic math (2 args, (T, T) -> T)
            "min" => self.lower_binary_arith(span, name, args, ShaderOp::Min, program),
            "max" => self.lower_binary_arith(span, name, args, ShaderOp::Max, program),
            "pow" => self.lower_binary_arith(span, name, args, ShaderOp::Pow, program),
            "step" => self.lower_binary_arith(span, name, args, ShaderOp::Step, program),

            // Ternary arithmetic math
            "lerp" => self.lower_lerp(span, args, program),
            "clamp" => self.lower_clamp(span, args, program),
            "smoothstep" => self.lower_smoothstep(span, args, program),

            // Vector operations & constructors
            "dot" => self.lower_dot(span, args, program),
            "cross" => self.lower_vec3_bin(span, name, args, ShaderOp::Cross, program),
            "reflect" => self.lower_vec3_bin(span, name, args, ShaderOp::Reflect, program),
            "length" => self.lower_length(span, args, program),
            "normalize" => self.lower_normalize(span, args, program),
            "vec2" => self.lower_vec_ctor(
                span,
                name,
                args,
                2,
                ShaderOp::MakeVec2,
                ShaderValueType::Vec2,
                program,
            ),
            "vec3" => self.lower_vec_ctor(
                span,
                name,
                args,
                3,
                ShaderOp::MakeVec3,
                ShaderValueType::Vec3,
                program,
            ),
            "vec4" => self.lower_vec_ctor(
                span,
                name,
                args,
                4,
                ShaderOp::MakeVec4,
                ShaderValueType::Vec4,
                program,
            ),
            "color" => self.lower_vec_ctor(
                span,
                name,
                args,
                4,
                ShaderOp::MakeVec4,
                ShaderValueType::Color,
                program,
            ),

            // Texture sampling & standard lilToon / PBS blocks
            "sample_tex2d" | "toon_ramp" | "rim_light" | "matcap" | "pbr_lighting" => {
                self.lower_standard_block(span, name, args, program)
            }

            _ => Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::UnknownFunction {
                    name: name.to_owned(),
                },
            )),
        }
    }

    fn lower_nullary(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        op: ShaderOp,
        out_ty: ShaderValueType,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if !args.is_empty() {
            return Err(invalid_arity(span, name, "0", args.len()));
        }
        let n = DraftNode::blank(op, out_ty);
        Ok((self.push_node(n, span)?, out_ty))
    }

    fn lower_unary_arith(
        &mut self,
        span: ShaderDslSpan,
        name: &str,
        args: &[Option<ParsedExpr>],
        op: ShaderOp,
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 1 {
            return Err(invalid_arity(span, name, "1", args.len()));
        }
        let a_expr = expect_required_arg(span, name, args, 0, "1")?;
        let (a_idx, a_ty) = self.lower_expr(a_expr, program)?;
        if !a_ty.is_arithmetic() {
            return Err(type_mismatch(
                a_expr.span,
                "Float, Vec2, Vec3, Vec4, or Color",
                a_ty.as_str(),
            ));
        }
        let mut n = DraftNode::blank(op, a_ty);
        n.inputs[0] = Some(a_idx);
        Ok((self.push_node(n, span)?, a_ty))
    }

    fn lower_binary_arith(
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
        if !a_ty.is_arithmetic() {
            return Err(type_mismatch(
                a_expr.span,
                "Float, Vec2, Vec3, Vec4, or Color",
                a_ty.as_str(),
            ));
        }
        if b_ty != a_ty {
            return Err(type_mismatch(b_expr.span, a_ty.as_str(), b_ty.as_str()));
        }
        let mut n = DraftNode::blank(op, a_ty);
        n.inputs[0] = Some(a_idx);
        n.inputs[1] = Some(b_idx);
        Ok((self.push_node(n, span)?, a_ty))
    }

    fn lower_lerp(
        &mut self,
        span: ShaderDslSpan,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "lerp", "3", args.len()));
        }
        let a_expr = expect_required_arg(span, "lerp", args, 0, "3")?;
        let b_expr = expect_required_arg(span, "lerp", args, 1, "3")?;
        let t_expr = expect_required_arg(span, "lerp", args, 2, "3")?;
        let (a_idx, a_ty) = self.lower_expr(a_expr, program)?;
        let (b_idx, b_ty) = self.lower_expr(b_expr, program)?;
        let (t_idx, t_ty) = self.lower_expr(t_expr, program)?;
        if !a_ty.is_arithmetic() {
            return Err(type_mismatch(
                a_expr.span,
                "Float, Vec2, Vec3, Vec4, or Color",
                a_ty.as_str(),
            ));
        }
        if b_ty != a_ty {
            return Err(type_mismatch(b_expr.span, a_ty.as_str(), b_ty.as_str()));
        }
        if t_ty != a_ty && t_ty != ShaderValueType::Float {
            return Err(type_mismatch(
                t_expr.span,
                &format!("{} or Float", a_ty.as_str()),
                t_ty.as_str(),
            ));
        }
        let mut n = DraftNode::blank(ShaderOp::Lerp, a_ty);
        n.inputs[0] = Some(a_idx);
        n.inputs[1] = Some(b_idx);
        n.inputs[2] = Some(t_idx);
        Ok((self.push_node(n, span)?, a_ty))
    }

    fn lower_clamp(
        &mut self,
        span: ShaderDslSpan,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "clamp", "3", args.len()));
        }
        let x_expr = expect_required_arg(span, "clamp", args, 0, "3")?;
        let lo_expr = expect_required_arg(span, "clamp", args, 1, "3")?;
        let hi_expr = expect_required_arg(span, "clamp", args, 2, "3")?;
        let (x_idx, x_ty) = self.lower_expr(x_expr, program)?;
        let (lo_idx, lo_ty) = self.lower_expr(lo_expr, program)?;
        let (hi_idx, hi_ty) = self.lower_expr(hi_expr, program)?;
        if !x_ty.is_arithmetic() {
            return Err(type_mismatch(
                x_expr.span,
                "Float, Vec2, Vec3, Vec4, or Color",
                x_ty.as_str(),
            ));
        }
        if lo_ty != x_ty && lo_ty != ShaderValueType::Float {
            return Err(type_mismatch(
                lo_expr.span,
                &format!("{} or Float", x_ty.as_str()),
                lo_ty.as_str(),
            ));
        }
        if hi_ty != x_ty && hi_ty != ShaderValueType::Float {
            return Err(type_mismatch(
                hi_expr.span,
                &format!("{} or Float", x_ty.as_str()),
                hi_ty.as_str(),
            ));
        }
        let mut n = DraftNode::blank(ShaderOp::Clamp, x_ty);
        n.inputs[0] = Some(x_idx);
        n.inputs[1] = Some(lo_idx);
        n.inputs[2] = Some(hi_idx);
        Ok((self.push_node(n, span)?, x_ty))
    }

    fn lower_smoothstep(
        &mut self,
        span: ShaderDslSpan,
        args: &[Option<ParsedExpr>],
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
        if args.len() != 3 {
            return Err(invalid_arity(span, "smoothstep", "3", args.len()));
        }
        let e0_expr = expect_required_arg(span, "smoothstep", args, 0, "3")?;
        let e1_expr = expect_required_arg(span, "smoothstep", args, 1, "3")?;
        let x_expr = expect_required_arg(span, "smoothstep", args, 2, "3")?;
        let (e0_idx, e0_ty) = self.lower_expr(e0_expr, program)?;
        let (e1_idx, e1_ty) = self.lower_expr(e1_expr, program)?;
        let (x_idx, x_ty) = self.lower_expr(x_expr, program)?;
        if !x_ty.is_arithmetic() {
            return Err(type_mismatch(
                x_expr.span,
                "Float, Vec2, Vec3, Vec4, or Color",
                x_ty.as_str(),
            ));
        }
        if e0_ty != x_ty && e0_ty != ShaderValueType::Float {
            return Err(type_mismatch(
                e0_expr.span,
                &format!("{} or Float", x_ty.as_str()),
                e0_ty.as_str(),
            ));
        }
        if e1_ty != x_ty && e1_ty != ShaderValueType::Float {
            return Err(type_mismatch(
                e1_expr.span,
                &format!("{} or Float", x_ty.as_str()),
                e1_ty.as_str(),
            ));
        }
        let mut n = DraftNode::blank(ShaderOp::Smoothstep, x_ty);
        n.inputs[0] = Some(e0_idx);
        n.inputs[1] = Some(e1_idx);
        n.inputs[2] = Some(x_idx);
        Ok((self.push_node(n, span)?, x_ty))
    }
}

pub(super) fn expect_required_arg<'a>(
    span: ShaderDslSpan,
    func: &str,
    args: &'a [Option<ParsedExpr>],
    idx: usize,
    expected_arity: &'static str,
) -> Result<&'a ParsedExpr, ShaderDslError> {
    let Some(opt) = args.get(idx) else {
        return Err(invalid_arity(span, func, expected_arity, args.len()));
    };
    let Some(expr) = opt else {
        return Err(ShaderDslError::new(
            span,
            ShaderDslErrorKind::UnexpectedToken {
                expected: "expression",
                found: "'_'".to_owned(),
            },
        ));
    };
    Ok(expr)
}

pub(super) fn invalid_arity(
    span: ShaderDslSpan,
    func: &str,
    expected: &'static str,
    found: usize,
) -> ShaderDslError {
    ShaderDslError::new(
        span,
        ShaderDslErrorKind::InvalidArity {
            func: func.to_owned(),
            expected,
            found,
        },
    )
}
