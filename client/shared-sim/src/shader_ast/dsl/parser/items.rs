//! Top-level item parsing (`param` / `tex` / `let` / `surface`) for Shader text DSL (s-1048).
//!
//! Guarantees:
//! - Validates `range(...)` bounds (`min <= max`, `step >= 0`, finite/bounded) fail-closed.
//! - Parses `surface { field: expr, ... }` with trailing comma tolerance and strict field delimiters.
//!
//! Non-guarantees:
//! - Typechecking or duplicate symbol detection (see [`super::super::typecheck`]).

#![forbid(unsafe_code)]

use super::super::error::{ShaderDslError, ShaderDslErrorKind, ShaderDslSpan};
use super::super::lexer::TokenKind;
use super::super::syntax::{ParsedItem, ParsedSurfaceField};
use super::Parser;

impl Parser<'_> {
    pub(super) fn parse_item(&mut self) -> Result<ParsedItem, ShaderDslError> {
        let tok = self.peek();
        match tok.kind {
            TokenKind::Param => self.parse_param(),
            TokenKind::Tex => self.parse_tex(),
            TokenKind::Let => self.parse_let(),
            TokenKind::Surface => self.parse_surface(),
            TokenKind::Eof => Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedEof {
                    expected: "'param', 'tex', 'let', or 'surface'",
                },
            )),
            _ => Err(ShaderDslError::new(
                tok.span,
                ShaderDslErrorKind::UnexpectedToken {
                    expected: "'param', 'tex', 'let', or 'surface'",
                    found: tok.kind.describe(),
                },
            )),
        }
    }

    fn parse_param(&mut self) -> Result<ParsedItem, ShaderDslError> {
        let span = self.expect(&TokenKind::Param, "'param'")?;
        let (name, _) = self.expect_decl_ident("parameter name")?;
        self.expect(&TokenKind::Colon, "':'")?;
        let (ty, _) = self.expect_type()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let default_expr = self.parse_expr()?;
        let range_span = self.peek().span;
        let range = if self.eat(&TokenKind::Range) {
            Some(self.parse_param_range(range_span)?)
        } else {
            None
        };
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::Param {
            span,
            name,
            ty,
            default_expr,
            range,
        })
    }

    fn parse_param_range(&mut self, range_span: ShaderDslSpan) -> Result<[f32; 4], ShaderDslError> {
        self.expect(&TokenKind::LParen, "'('")?;
        let (min, _) = self.expect_signed_f32()?;
        self.expect(&TokenKind::Comma, "','")?;
        let (max, _) = self.expect_signed_f32()?;
        let step = if self.eat(&TokenKind::Comma) {
            self.expect_signed_f32()?.0
        } else {
            0.0
        };
        let flags = if self.eat(&TokenKind::Comma) {
            self.expect_signed_f32()?.0
        } else {
            0.0
        };
        self.expect(&TokenKind::RParen, "')'")?;
        if min > max {
            return Err(ShaderDslError::new(
                range_span,
                ShaderDslErrorKind::InvalidParamRange {
                    detail: "range min must be <= max",
                },
            ));
        }
        if step < 0.0 {
            return Err(ShaderDslError::new(
                range_span,
                ShaderDslErrorKind::InvalidParamRange {
                    detail: "range step must be >= 0.0",
                },
            ));
        }
        Ok([min, max, step, flags])
    }

    fn parse_tex(&mut self) -> Result<ParsedItem, ShaderDslError> {
        let span = self.expect(&TokenKind::Tex, "'tex'")?;
        let (name, _) = self.expect_decl_ident("texture parameter name")?;
        let default_texture_ref = if self.eat(&TokenKind::Eq) {
            let (kw, kw_span) = self.expect_ident("'comp'")?;
            if kw != "comp" {
                return Err(ShaderDslError::new(
                    kw_span,
                    ShaderDslErrorKind::UnexpectedToken {
                        expected: "'comp'",
                        found: format!("identifier '{kw}'"),
                    },
                ));
            }
            self.expect(&TokenKind::LParen, "'('")?;
            let cid = self.expect_u64("component id")?;
            self.expect(&TokenKind::RParen, "')'")?;
            cid
        } else {
            0
        };
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::Tex {
            span,
            name,
            default_texture_ref,
        })
    }

    fn parse_let(&mut self) -> Result<ParsedItem, ShaderDslError> {
        let span = self.expect(&TokenKind::Let, "'let'")?;
        let (name, _) = self.expect_decl_ident("binding name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.expect_type()?.0)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        let expr = self.parse_expr()?;
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::Let {
            span,
            name,
            ty,
            expr,
        })
    }

    fn parse_surface(&mut self) -> Result<ParsedItem, ShaderDslError> {
        let span = self.expect(&TokenKind::Surface, "'surface'")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (name, fspan) = self.expect_ident("surface field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let expr = self.parse_expr()?;
            fields.push(ParsedSurfaceField {
                span: fspan,
                name,
                expr,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(ParsedItem::Surface { span, fields })
    }
}
