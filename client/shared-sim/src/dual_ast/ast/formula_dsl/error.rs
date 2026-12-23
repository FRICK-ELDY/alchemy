//! Structured fail-closed error types and DoS limits for Formula text DSL (s-911).
//!
//! Guarantees:
//! - Every parse/typecheck failure carries a 1-based `(line, col)` [`FormulaDslSpan`] and a
//!   structured [`FormulaDslErrorKind`] implementing `std::error::Error + Send + Sync + 'static`.
//! - Defines [`MAX_FORMULA_DSL_EXPR_DEPTH`] to prevent stack overflow on deeply nested inputs.
//!
//! Non-guarantees:
//! - Error recovery or multi-error diagnostic collection (fails closed on first error).

#![forbid(unsafe_code)]

use std::fmt;

use super::super::formula_types::FormulaFieldChannel;

/// Hard ceiling on recursive expression nesting depth (parentheses, unary, calls, binary chains).
pub const MAX_FORMULA_DSL_EXPR_DEPTH: usize = 64;

/// Hard ceiling on nested Impulse control-flow block depth (`if` / `delay` / `sequence` / `{ ... }` · s-1062).
pub const MAX_FORMULA_DSL_BLOCK_DEPTH: usize = 16;

/// 1-based source location in Formula DSL text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FormulaDslSpan {
    pub line: usize,
    pub col: usize,
}

impl FormulaDslSpan {
    /// Start-of-input span `(1, 1)`.
    pub const START: Self = Self { line: 1, col: 1 };

    /// Construct a 1-based `(line, col)` span.
    #[inline]
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

impl fmt::Display for FormulaDslSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

/// Specific reason a Formula DSL input was rejected fail-closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormulaDslErrorKind {
    InputTooLarge {
        bytes: usize,
        max: usize,
    },
    TooManyNodes {
        count: usize,
        max: usize,
    },
    ExprDepthExceeded {
        max: usize,
    },
    BlockDepthExceeded {
        max: usize,
    },
    ControlCharacter {
        byte: u8,
    },
    UnexpectedChar {
        ch: char,
    },
    UnexpectedToken {
        expected: &'static str,
        found: String,
    },
    UnexpectedEof {
        expected: &'static str,
    },
    InvalidLiteral {
        detail: &'static str,
    },
    UnknownType {
        name: String,
    },
    UnknownField {
        name: String,
    },
    ForbiddenTargetField {
        field_id: u32,
    },
    InvalidChannel {
        field_id: u32,
        channel: FormulaFieldChannel,
    },
    DuplicateSymbol {
        name: String,
    },
    UndefinedSymbol {
        name: String,
    },
    TypeMismatch {
        expected: String,
        found: String,
    },
    DataflowCycle {
        symbols: Vec<String>,
    },
    InvalidArity {
        func: String,
        expected: &'static str,
        found: usize,
    },
    InvalidAssignmentTarget {
        name: String,
    },
}

/// Structured fail-closed error returned by [`super::parse_formula_dsl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormulaDslError {
    pub span: FormulaDslSpan,
    pub kind: FormulaDslErrorKind,
}

impl FormulaDslError {
    /// Construct a new error at `span` with `kind`.
    #[inline]
    pub const fn new(span: FormulaDslSpan, kind: FormulaDslErrorKind) -> Self {
        Self { span, kind }
    }
}

impl fmt::Display for FormulaDslError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "formula dsl error at {}: ", self.span)?;
        match &self.kind {
            FormulaDslErrorKind::InputTooLarge { bytes, max } => {
                write!(f, "input too large ({bytes} bytes > max {max})")
            }
            FormulaDslErrorKind::TooManyNodes { count, max } => {
                write!(f, "too many formula nodes ({count} > max {max})")
            }
            FormulaDslErrorKind::ExprDepthExceeded { max } => {
                write!(f, "expression nesting depth exceeded (max {max})")
            }
            FormulaDslErrorKind::BlockDepthExceeded { max } => {
                write!(f, "control-flow block nesting depth exceeded (max {max})")
            }
            FormulaDslErrorKind::ControlCharacter { byte } => {
                write!(f, "forbidden control character 0x{byte:02x}")
            }
            FormulaDslErrorKind::UnexpectedChar { ch } => {
                write!(f, "unexpected character '{ch}'")
            }
            FormulaDslErrorKind::UnexpectedToken { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            FormulaDslErrorKind::UnexpectedEof { expected } => {
                write!(f, "unexpected end of input, expected {expected}")
            }
            FormulaDslErrorKind::InvalidLiteral { detail } => {
                write!(f, "invalid literal: {detail}")
            }
            FormulaDslErrorKind::UnknownType { name } => {
                write!(f, "unknown type '{name}'")
            }
            FormulaDslErrorKind::UnknownField { name } => {
                write!(f, "unknown field '{name}'")
            }
            FormulaDslErrorKind::ForbiddenTargetField { field_id } => {
                write!(f, "field id {field_id} cannot be written by Formula DSL")
            }
            FormulaDslErrorKind::InvalidChannel { field_id, channel } => {
                write!(
                    f,
                    "invalid channel {} for field id {field_id}",
                    channel.as_str()
                )
            }
            FormulaDslErrorKind::DuplicateSymbol { name } => {
                write!(f, "duplicate symbol '{name}'")
            }
            FormulaDslErrorKind::UndefinedSymbol { name } => {
                write!(f, "undefined symbol '{name}'")
            }
            FormulaDslErrorKind::TypeMismatch { expected, found } => {
                write!(f, "type mismatch: expected {expected}, found {found}")
            }
            FormulaDslErrorKind::DataflowCycle { symbols } => {
                write!(
                    f,
                    "dataflow dependency cycle involving {}",
                    symbols.join(" -> ")
                )
            }
            FormulaDslErrorKind::InvalidArity {
                func,
                expected,
                found,
            } => {
                write!(
                    f,
                    "invalid argument count for '{func}': expected {expected}, found {found}"
                )
            }
            FormulaDslErrorKind::InvalidAssignmentTarget { name } => {
                write!(f, "cannot assign to non-var symbol '{name}'")
            }
        }
    }
}

impl std::error::Error for FormulaDslError {}
