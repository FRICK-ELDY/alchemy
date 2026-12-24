//! Structured fail-closed error types and DoS limits for Shader text DSL (s-1048).
//!
//! Guarantees:
//! - Every lexical, syntactic, semantic, type, cycle, or resource-budget rejection carries a
//!   1-based `(line, col)` [`ShaderDslSpan`] and structured [`ShaderDslErrorKind`].
//! - [`ShaderDslError`] implements `std::error::Error + Display + Send + Sync + 'static`.
//! - Defines [`MAX_SHADER_DSL_BYTES`] and [`MAX_SHADER_DSL_EXPR_DEPTH`] to prevent DoS / stack overflow.
//!
//! Non-guarantees:
//! - Multi-error diagnostic recovery (fails closed on the first violation).

#![forbid(unsafe_code)]

use std::fmt;

/// Hard ceiling on Shader DSL UTF-8 input size in bytes (32 KiB).
pub const MAX_SHADER_DSL_BYTES: usize = 32 * 1024;

/// Hard ceiling on recursive expression nesting depth (parentheses, unary, calls, binary chains).
pub const MAX_SHADER_DSL_EXPR_DEPTH: usize = 64;

/// 1-based source location in Shader DSL text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShaderDslSpan {
    /// 1-based line number.
    pub line: usize,
    /// 1-based column number.
    pub col: usize,
}

impl ShaderDslSpan {
    /// Start-of-input span `(1, 1)`.
    pub const START: Self = Self { line: 1, col: 1 };

    /// Construct a 1-based `(line, col)` span.
    #[inline]
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

impl fmt::Display for ShaderDslSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

/// Specific reason a Shader DSL input was rejected fail-closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderDslErrorKind {
    /// Input exceeded [`MAX_SHADER_DSL_BYTES`].
    InputTooLarge { bytes: usize, max: usize },
    /// Expression recursion depth exceeded [`MAX_SHADER_DSL_EXPR_DEPTH`].
    ExprDepthExceeded { max: usize },
    /// Forbidden ASCII control character encountered in source or comment.
    ControlCharacter { byte: u8 },
    /// Unexpected character during lexing.
    UnexpectedChar { ch: char },
    /// Unexpected token during parsing.
    UnexpectedToken {
        expected: &'static str,
        found: String,
    },
    /// Unexpected end of input during parsing.
    UnexpectedEof { expected: &'static str },
    /// Malformed, non-finite, or out-of-range numeric literal.
    InvalidLiteral { detail: &'static str },
    /// Identifier exceeded `MAX_SHADER_NAME_BYTES` or used a reserved keyword.
    InvalidIdentifier { name: String, detail: &'static str },
    /// Unknown type annotation name.
    UnknownType { name: String },
    /// Duplicate top-level declaration symbol (`param` / `tex` / `let`).
    DuplicateSymbol { name: String },
    /// Reference to an undeclared identifier.
    UndefinedSymbol { name: String },
    /// Static type mismatch between expected and actual expression / port types.
    TypeMismatch { expected: String, found: String },
    /// Unknown built-in function name.
    UnknownFunction { name: String },
    /// Wrong number of arguments passed to a built-in function or constructor.
    InvalidArity {
        func: String,
        expected: &'static str,
        found: usize,
    },
    /// Invalid swizzle / channel selector for the operand type.
    InvalidChannel {
        channel: String,
        operand_type: String,
    },
    /// Invalid `param ... range(...)` specification.
    InvalidParamRange { detail: &'static str },
    /// Pure DAG dependency cycle detected among `let` declarations.
    CycleDetected { symbols: Vec<String> },
    /// Invalid `surface { ... }` block (missing `albedo`, duplicate/unknown field, or multiple blocks).
    InvalidSurface { detail: String },
    /// Total node count exceeded `MAX_SHADER_NODES`.
    NodeBudgetExceeded { count: usize, max: usize },
    /// Value parameter count exceeded `MAX_SHADER_PARAMS`.
    ParamBudgetExceeded { count: usize, max: usize },
    /// Texture slot count exceeded `MAX_SHADER_TEX_SLOTS`.
    TexSlotBudgetExceeded { count: usize, max: usize },
    /// Texture sample instruction count exceeded `MAX_SHADER_SAMPLES`.
    SampleBudgetExceeded { count: usize, max: usize },
    /// Internal IR graph validation failed after lowering (defense-in-depth).
    IrValidationFailed { detail: String },
}

/// Structured fail-closed error returned by [`super::parse_shader_dsl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderDslError {
    /// 1-based source location where the violation occurred.
    pub span: ShaderDslSpan,
    /// Structured violation cause.
    pub kind: ShaderDslErrorKind,
}

impl ShaderDslError {
    /// Construct a new error at `span` with `kind`.
    #[inline]
    pub const fn new(span: ShaderDslSpan, kind: ShaderDslErrorKind) -> Self {
        Self { span, kind }
    }
}

impl fmt::Display for ShaderDslError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "shader dsl error at {}: ", self.span)?;
        match &self.kind {
            ShaderDslErrorKind::InputTooLarge { bytes, max } => {
                write!(f, "input too large ({bytes} bytes > max {max})")
            }
            ShaderDslErrorKind::ExprDepthExceeded { max } => {
                write!(f, "expression nesting depth exceeded (max {max})")
            }
            ShaderDslErrorKind::ControlCharacter { byte } => {
                write!(f, "forbidden control character 0x{byte:02x}")
            }
            ShaderDslErrorKind::UnexpectedChar { ch } => {
                write!(f, "unexpected character '{ch}'")
            }
            ShaderDslErrorKind::UnexpectedToken { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            ShaderDslErrorKind::UnexpectedEof { expected } => {
                write!(f, "unexpected end of input, expected {expected}")
            }
            ShaderDslErrorKind::InvalidLiteral { detail } => {
                write!(f, "invalid literal: {detail}")
            }
            ShaderDslErrorKind::InvalidIdentifier { name, detail } => {
                write!(f, "invalid identifier '{name}': {detail}")
            }
            ShaderDslErrorKind::UnknownType { name } => {
                write!(f, "unknown type '{name}'")
            }
            ShaderDslErrorKind::DuplicateSymbol { name } => {
                write!(f, "duplicate symbol '{name}'")
            }
            ShaderDslErrorKind::UndefinedSymbol { name } => {
                write!(f, "undefined symbol '{name}'")
            }
            ShaderDslErrorKind::TypeMismatch { expected, found } => {
                write!(f, "type mismatch: expected {expected}, found {found}")
            }
            ShaderDslErrorKind::UnknownFunction { name } => {
                write!(f, "unknown function '{name}'")
            }
            ShaderDslErrorKind::InvalidArity {
                func,
                expected,
                found,
            } => {
                write!(
                    f,
                    "invalid argument count for '{func}': expected {expected}, found {found}"
                )
            }
            ShaderDslErrorKind::InvalidChannel {
                channel,
                operand_type,
            } => {
                write!(f, "invalid channel '.{channel}' for type {operand_type}")
            }
            ShaderDslErrorKind::InvalidParamRange { detail } => {
                write!(f, "invalid param range: {detail}")
            }
            ShaderDslErrorKind::CycleDetected { symbols } => {
                write!(
                    f,
                    "shader dependency cycle involving {}",
                    symbols.join(" -> ")
                )
            }
            ShaderDslErrorKind::InvalidSurface { detail } => {
                write!(f, "invalid surface block: {detail}")
            }
            ShaderDslErrorKind::NodeBudgetExceeded { count, max } => {
                write!(f, "shader node budget exceeded ({count} > max {max})")
            }
            ShaderDslErrorKind::ParamBudgetExceeded { count, max } => {
                write!(f, "shader parameter budget exceeded ({count} > max {max})")
            }
            ShaderDslErrorKind::TexSlotBudgetExceeded { count, max } => {
                write!(
                    f,
                    "shader texture slot budget exceeded ({count} > max {max})"
                )
            }
            ShaderDslErrorKind::SampleBudgetExceeded { count, max } => {
                write!(
                    f,
                    "shader texture sample budget exceeded ({count} > max {max})"
                )
            }
            ShaderDslErrorKind::IrValidationFailed { detail } => {
                write!(f, "shader ir validation failed: {detail}")
            }
        }
    }
}

impl std::error::Error for ShaderDslError {}
