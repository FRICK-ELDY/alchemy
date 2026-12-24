//! Core recursive-descent [`Parser`] state, token helpers, and reserved-identifier table (s-1048).
//!
//! Guarantees:
//! - Enforces [`MAX_SHADER_DSL_EXPR_DEPTH`] to prevent stack overflow on deeply nested inputs.
//! - Enforces [`MAX_SHADER_NAME_BYTES`] and reserved-identifier rejection fail-closed.
//! - Handles empty token slices without panicking.
//!
//! Non-guarantees:
//! - Item grammar (see [`super::items`]) or expression precedence (see [`super::expr`]).

#![forbid(unsafe_code)]

use super::super::super::budget::MAX_SHADER_NAME_BYTES;
use super::super::super::types::{ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};
use super::super::error::{
    ShaderDslError, ShaderDslErrorKind, ShaderDslSpan, MAX_SHADER_DSL_EXPR_DEPTH,
};
use super::super::lexer::{Token, TokenKind};
use super::super::syntax::ParsedProgram;

static EOF_TOKEN: Token = Token {
    kind: TokenKind::Eof,
    span: ShaderDslSpan::START,
};

/// Parse a tokenized Shader DSL stream into a [`ParsedProgram`].
pub(in super::super) fn parse_program(tokens: &[Token]) -> Result<ParsedProgram, ShaderDslError> {
    if tokens.is_empty() {
        return Ok(ParsedProgram { items: Vec::new() });
    }
    let mut parser = Parser {
        tokens,
        pos: 0,
        expr_depth: 0,
    };
    let mut out = Vec::new();
    while !parser.at_eof() {
        out.push(parser.parse_item()?);
    }
    Ok(ParsedProgram { items: out })
}

/// True if `name` is a Shader DSL keyword, built-in type name, or built-in function name.
pub(in super::super) fn is_reserved_identifier(name: &str) -> bool {
    matches!(
        name,
        "param"
            | "tex"
            | "let"
            | "surface"
            | "range"
            | "_"
            | "comp"
            | "float"
            | "f32"
            | "Float"
            | "vec2"
            | "Vec2"
            | "vec3"
            | "Vec3"
            | "vec4"
            | "Vec4"
            | "color"
            | "Color"
            | "tex2d"
            | "texture2d"
            | "Texture2D"
            | "SurfaceOutput"
            | "uv0"
            | "world_normal"
            | "view_dir"
            | "world_pos"
            | "abs"
            | "sin"
            | "cos"
            | "sqrt"
            | "floor"
            | "ceil"
            | "fract"
            | "saturate"
            | "one_minus"
            | "min"
            | "max"
            | "pow"
            | "step"
            | "lerp"
            | "clamp"
            | "smoothstep"
            | "dot"
            | "cross"
            | "length"
            | "normalize"
            | "reflect"
            | "sample_tex2d"
            | "toon_ramp"
            | "rim_light"
            | "matcap"
            | "pbr_lighting"
    )
}

pub(super) struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    expr_depth: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn peek(&self) -> &'a Token {
        self.tokens
            .get(self.pos)
            .or_else(|| self.tokens.last())
            .unwrap_or(&EOF_TOKEN)
    }

    pub(super) fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(super) fn advance(&mut self) -> &'a Token {
        let tok = self.peek();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn eat(&mut self, expected: &TokenKind) -> bool {
        if &self.peek().kind == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn expect(
        &mut self,
        expected: &TokenKind,
        label: &'static str,
    ) -> Result<ShaderDslSpan, ShaderDslError> {
        let tok = self.peek();
        if &tok.kind == expected {
            let span = tok.span;
            self.advance();
            Ok(span)
        } else if matches!(tok.kind, TokenKind::Eof) {
            Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedEof { expected: label },
            ))
        } else {
            Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedToken {
                    expected: label,
                    found: tok.kind.describe(),
                },
            ))
        }
    }

    pub(super) fn expect_ident(
        &mut self,
        label: &'static str,
    ) -> Result<(String, ShaderDslSpan), ShaderDslError> {
        let tok = self.peek();
        match &tok.kind {
            TokenKind::Ident(s) => {
                let name = s.clone();
                let span = tok.span;
                self.advance();
                Ok((name, span))
            }
            TokenKind::Eof => Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedEof { expected: label },
            )),
            _ => Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedToken {
                    expected: label,
                    found: tok.kind.describe(),
                },
            )),
        }
    }

    pub(super) fn expect_decl_ident(
        &mut self,
        label: &'static str,
    ) -> Result<(String, ShaderDslSpan), ShaderDslError> {
        let (name, span) = self.expect_ident(label)?;
        if name.len() > MAX_SHADER_NAME_BYTES {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidIdentifier {
                    name,
                    detail: "identifier exceeds maximum length (64 bytes)",
                },
            ));
        }
        if is_reserved_identifier(&name) {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidIdentifier {
                    name,
                    detail: "reserved keyword or built-in name cannot be used as identifier",
                },
            ));
        }
        Ok((name, span))
    }

    pub(super) fn expect_type(
        &mut self,
    ) -> Result<(ShaderValueType, ShaderDslSpan), ShaderDslError> {
        let (name, span) = self.expect_ident("type name")?;
        let Some(ty) = ShaderValueType::parse_str(&name) else {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::UnknownType { name },
            ));
        };
        if ty == ShaderValueType::SurfaceOutput {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::UnknownType { name },
            ));
        }
        Ok((ty, span))
    }

    pub(super) fn expect_u64(&mut self, label: &'static str) -> Result<u64, ShaderDslError> {
        let tok = self.peek();
        match tok.kind {
            TokenKind::Int(n) => {
                self.advance();
                Ok(n)
            }
            TokenKind::Eof => Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedEof { expected: label },
            )),
            _ => Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedToken {
                    expected: label,
                    found: tok.kind.describe(),
                },
            )),
        }
    }

    pub(super) fn expect_signed_f32(&mut self) -> Result<(f32, ShaderDslSpan), ShaderDslError> {
        let start_span = self.peek().span;
        let negative = self.eat(&TokenKind::Minus);
        let tok = self.peek();
        let raw = match tok.kind {
            TokenKind::Float(v) => {
                self.advance();
                v
            }
            TokenKind::Int(n) => {
                self.advance();
                n as f32
            }
            TokenKind::Eof => {
                return Err(ShaderDslError::new(
                    tok.span,
                    ShaderDslErrorKind::UnexpectedEof {
                        expected: "number literal",
                    },
                ));
            }
            _ => {
                return Err(ShaderDslError::new(
                    tok.span,
                    ShaderDslErrorKind::UnexpectedToken {
                        expected: "number literal",
                        found: tok.kind.describe(),
                    },
                ));
            }
        };
        let v = normalize_f32(if negative { -raw } else { raw });
        if !v.is_finite() || !(SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(&v) {
            return Err(ShaderDslError::new(
                start_span,
                ShaderDslErrorKind::InvalidLiteral {
                    detail: "numeric literal is non-finite or out of allowed range",
                },
            ));
        }
        Ok((v, start_span))
    }

    pub(super) fn enter_expr(&mut self, span: ShaderDslSpan) -> Result<(), ShaderDslError> {
        self.expr_depth += 1;
        if self.expr_depth > MAX_SHADER_DSL_EXPR_DEPTH {
            self.expr_depth -= 1;
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::ExprDepthExceeded {
                    max: MAX_SHADER_DSL_EXPR_DEPTH,
                },
            ));
        }
        Ok(())
    }

    pub(super) fn leave_expr(&mut self) {
        self.expr_depth = self.expr_depth.saturating_sub(1);
    }
}

#[inline]
pub(super) fn normalize_f32(v: f32) -> f32 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}
