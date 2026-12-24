//! Parsed syntax tree types for Shader text DSL (s-1048).
//!
//! Guarantees:
//! - Every syntax node preserves its 1-based [`ShaderDslSpan`] for accurate typecheck diagnostics.
//!
//! Non-guarantees:
//! - Static type validity or DAG acyclicity (verified in [`super::typecheck`]).

#![forbid(unsafe_code)]

use crate::scene_store::ComponentId;

use super::super::types::ShaderValueType;
use super::error::ShaderDslSpan;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ParsedProgram {
    pub(super) items: Vec<ParsedItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum ParsedItem {
    Param {
        span: ShaderDslSpan,
        name: String,
        ty: ShaderValueType,
        default_expr: ParsedExpr,
        range: Option<[f32; 4]>,
    },
    Tex {
        span: ShaderDslSpan,
        name: String,
        default_texture_ref: ComponentId,
    },
    Let {
        span: ShaderDslSpan,
        name: String,
        ty: Option<ShaderValueType>,
        expr: ParsedExpr,
    },
    Surface {
        span: ShaderDslSpan,
        fields: Vec<ParsedSurfaceField>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ParsedSurfaceField {
    pub(super) span: ShaderDslSpan,
    pub(super) name: String,
    pub(super) expr: ParsedExpr,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ParsedExpr {
    pub(super) span: ShaderDslSpan,
    pub(super) kind: ParsedExprKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParsedBinaryOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum ParsedExprKind {
    FloatLit(f32),
    Ident(String),
    Neg(Box<ParsedExpr>),
    Binary {
        op: ParsedBinaryOp,
        lhs: Box<ParsedExpr>,
        rhs: Box<ParsedExpr>,
    },
    Channel {
        base: Box<ParsedExpr>,
        channel: String,
    },
    Call {
        name: String,
        args: Vec<Option<ParsedExpr>>,
    },
}
