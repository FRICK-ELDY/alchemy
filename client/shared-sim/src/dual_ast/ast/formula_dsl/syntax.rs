//! Parsed syntax tree types for Formula text DSL prior to typechecking and lowering (s-911).
//!
//! Guarantees:
//! - Every syntax node carries its 1-based [`FormulaDslSpan`] for accurate typecheck diagnostics.
//! - Pure data structures with no evaluation or `SceneStore` side effects.
//!
//! Non-guarantees:
//! - Type soundness or acyclicity (enforced in [`super::typecheck`]).

#![forbid(unsafe_code)]

use super::super::formula_types::{FormulaFieldChannel, FormulaValueType};
use super::error::FormulaDslSpan;
use crate::scene_store::{ComponentId, EntityId};

#[derive(Clone, Debug)]
pub(super) struct ParsedProgram {
    pub items: Vec<ParsedItem>,
}

#[derive(Clone, Debug)]
pub(super) enum ParsedItem {
    Bind {
        span: FormulaDslSpan,
        name: String,
        ty: Option<FormulaValueType>,
        target: ParsedBindTarget,
    },
    Var {
        span: FormulaDslSpan,
        name: String,
        ty: FormulaValueType,
        init: ParsedExpr,
    },
    Let {
        span: FormulaDslSpan,
        name: String,
        ty: Option<FormulaValueType>,
        expr: ParsedExpr,
    },
    DriveField {
        span: FormulaDslSpan,
        target: ParsedCompRef,
        field: ParsedFieldSpec,
        channel: FormulaFieldChannel,
        expr: ParsedExpr,
    },
    DriveTransformDelta {
        span: FormulaDslSpan,
        target: ParsedEntityRef,
        delta_pos_y: Option<ParsedExpr>,
        delta_yaw: Option<ParsedExpr>,
    },
    Display {
        span: FormulaDslSpan,
        expr: ParsedExpr,
    },
    OnBlock {
        span: FormulaDslSpan,
        trigger: ParsedTrigger,
        stmts: Vec<ParsedImpulseStmt>,
    },
}

#[derive(Clone, Debug)]
pub(super) enum ParsedBindTarget {
    Comp(ComponentId),
    CompField {
        component_id: ComponentId,
        field: ParsedFieldSpec,
        channel: FormulaFieldChannel,
    },
    Entity(EntityId),
}

#[derive(Clone, Debug)]
pub(super) enum ParsedCompRef {
    Literal(ComponentId),
    Ident(String, FormulaDslSpan),
}

#[derive(Clone, Debug)]
pub(super) enum ParsedEntityRef {
    Literal(EntityId),
    Ident(String, FormulaDslSpan),
}

#[derive(Clone, Debug)]
pub(super) enum ParsedFieldSpec {
    Name(String, FormulaDslSpan),
    Numeric(u32, FormulaDslSpan),
}

#[derive(Clone, Debug)]
pub(super) enum ParsedTrigger {
    Button {
        target: ParsedCompRef,
    },
    Pulse {
        /// Optional `bind` identifier (if bound to `UI_BUTTON_PULSE`, lowers to `OnButtonPress`).
        arg: Option<ParsedPulseArg>,
    },
    Timer {
        period: ParsedExpr,
    },
    GrabStart {
        target: ParsedEntityRef,
    },
    GrabEnd {
        target: ParsedEntityRef,
    },
    ContactEnter {
        target: ParsedEntityRef,
    },
    ContactExit {
        target: ParsedEntityRef,
    },
    GazeEnter {
        target: ParsedEntityRef,
    },
    GazeExit {
        target: ParsedEntityRef,
    },
}

#[derive(Clone, Debug)]
pub(super) enum ParsedPulseArg {
    Ident(String, FormulaDslSpan),
    InitialCount(u32),
}

#[derive(Clone, Debug)]
pub(super) enum ParsedImpulseStmt {
    AssignVar {
        span: FormulaDslSpan,
        var_name: String,
        expr: ParsedExpr,
    },
    SetField {
        span: FormulaDslSpan,
        target: ParsedCompRef,
        field: ParsedFieldSpec,
        channel: FormulaFieldChannel,
        expr: ParsedExpr,
    },
    SetNodeActive {
        span: FormulaDslSpan,
        target: ParsedEntityRef,
        expr: ParsedExpr,
    },
    If {
        span: FormulaDslSpan,
        cond: ParsedExpr,
        then_stmts: Vec<ParsedImpulseStmt>,
        else_stmts: Vec<ParsedImpulseStmt>,
    },
    Delay {
        span: FormulaDslSpan,
        duration: ParsedExpr,
        stmts: Vec<ParsedImpulseStmt>,
    },
    Sequence {
        span: FormulaDslSpan,
        stmts: Vec<ParsedImpulseStmt>,
    },
    Block {
        span: FormulaDslSpan,
        stmts: Vec<ParsedImpulseStmt>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParsedUnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParsedBinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Debug)]
pub(super) struct ParsedExpr {
    pub span: FormulaDslSpan,
    pub kind: ParsedExprKind,
}

#[derive(Clone, Debug)]
pub(super) enum ParsedExprKind {
    BoolLit(bool),
    IntLit(i32),
    FloatLit(f32),
    EntityLit(EntityId),
    CompLit(ComponentId),
    Ident(String),
    Unary {
        op: ParsedUnaryOp,
        operand: Box<ParsedExpr>,
    },
    Binary {
        op: ParsedBinaryOp,
        lhs: Box<ParsedExpr>,
        rhs: Box<ParsedExpr>,
    },
    Call {
        name: String,
        args: Vec<ParsedExpr>,
    },
    Channel {
        base: Box<ParsedExpr>,
        channel: FormulaFieldChannel,
    },
}
