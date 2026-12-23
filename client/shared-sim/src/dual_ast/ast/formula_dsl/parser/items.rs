//! Top-level item and Impulse statement parsing for Formula DSL (s-911).
//!
//! Guarantees:
//! - Rejects malformed syntax, reserved-keyword declarations, and zero `comp(0)`/`entity(0)`
//!   references fail-closed with 1-based `(line, col)` spans.
//!
//! Non-guarantees:
//! - Expression precedence parsing (see [`super::expr`]) or typechecking.

#![forbid(unsafe_code)]

use super::super::super::formula_types::{FormulaFieldChannel, FormulaValueType};
use super::super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};
use super::super::fields::parse_channel_suffix;
use super::super::lexer::{Token, TokenKind};
use super::super::syntax::{
    ParsedBindTarget, ParsedCompRef, ParsedEntityRef, ParsedFieldSpec, ParsedItem, ParsedProgram,
};

/// True iff `ident` is a reserved DSL keyword or built-in name that cannot be declared as a symbol.
pub(crate) fn is_reserved_identifier(ident: &str) -> bool {
    matches!(
        ident,
        "bind"
            | "var"
            | "let"
            | "drive"
            | "display"
            | "on"
            | "set"
            | "if"
            | "else"
            | "delay"
            | "sequence"
            | "true"
            | "false"
            | "comp"
            | "entity"
            | "field"
            | "bool"
            | "i32"
            | "f32"
            | "vec3"
            | "quat"
            | "Bool"
            | "I32"
            | "F32"
            | "Vec3"
            | "Quat"
            | "EntityRef"
            | "ComponentRef"
            | "lerp"
            | "clamp"
            | "select"
            | "sin"
            | "cos"
            | "abs"
            | "min"
            | "max"
            | "pow"
            | "sqrt"
            | "mod"
            | "floor"
            | "ceil"
            | "smoothstep"
            | "dot"
            | "cross"
            | "length"
            | "normalize"
            | "distance"
            | "elapsed_time"
            | "delta_time"
            | "button"
            | "pulse"
            | "timer"
            | "grab_start"
            | "grab_end"
            | "transform_delta"
    )
}

/// Parse a tokenized Formula DSL stream into a [`ParsedProgram`].
pub(in super::super) fn parse_program(tokens: &[Token]) -> Result<ParsedProgram, FormulaDslError> {
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
        block_depth: 0,
    };
    let mut items = Vec::new();
    while !parser.at_eof() {
        items.push(parser.parse_item()?);
    }
    Ok(ParsedProgram { items })
}

pub(super) struct Parser<'a> {
    pub(super) tokens: &'a [Token],
    pub(super) pos: usize,
    pub(super) depth: usize,
    pub(super) block_depth: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn peek(&self) -> &'a Token {
        self.tokens
            .get(self.pos)
            .unwrap_or(&self.tokens[self.tokens.len().saturating_sub(1)])
    }

    pub(super) fn peek_kind(&self) -> &'a TokenKind {
        &self.peek().kind
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    pub(super) fn advance(&mut self) -> &'a Token {
        let tok = self.peek();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn expect(
        &mut self,
        expected: &TokenKind,
        label: &'static str,
    ) -> Result<FormulaDslSpan, FormulaDslError> {
        let tok = self.peek();
        if &tok.kind == expected {
            let span = tok.span;
            self.advance();
            Ok(span)
        } else if matches!(tok.kind, TokenKind::Eof) {
            Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedEof { expected: label },
            ))
        } else {
            Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: label,
                    found: tok.kind.describe(),
                },
            ))
        }
    }

    pub(super) fn expect_ident(
        &mut self,
        label: &'static str,
    ) -> Result<(String, FormulaDslSpan), FormulaDslError> {
        let tok = self.peek();
        match &tok.kind {
            TokenKind::Ident(s) => {
                let span = tok.span;
                let name = s.clone();
                self.advance();
                Ok((name, span))
            }
            TokenKind::Eof => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedEof { expected: label },
            )),
            other => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: label,
                    found: other.describe(),
                },
            )),
        }
    }

    fn expect_decl_ident(&mut self) -> Result<(String, FormulaDslSpan), FormulaDslError> {
        let (name, span) = self.expect_ident("identifier")?;
        if is_reserved_identifier(&name) {
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: "non-reserved identifier",
                    found: format!("reserved name '{name}'"),
                },
            ));
        }
        Ok((name, span))
    }

    fn expect_type(&mut self) -> Result<FormulaValueType, FormulaDslError> {
        let (name, span) = self.expect_ident("type name")?;
        FormulaValueType::parse_str(&name)
            .ok_or_else(|| FormulaDslError::new(span, FormulaDslErrorKind::UnknownType { name }))
    }

    pub(super) fn expect_nonzero_u64(
        &mut self,
        detail: &'static str,
    ) -> Result<u64, FormulaDslError> {
        let tok = self.peek();
        match tok.kind {
            TokenKind::Int(v) if v != 0 => {
                self.advance();
                Ok(v)
            }
            TokenKind::Int(_) => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::InvalidLiteral { detail },
            )),
            TokenKind::Eof => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedEof { expected: detail },
            )),
            _ => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: detail,
                    found: tok.kind.describe(),
                },
            )),
        }
    }

    pub(super) fn expect_nonzero_u32(
        &mut self,
        detail: &'static str,
    ) -> Result<u32, FormulaDslError> {
        let span = self.peek().span;
        let v = self.expect_nonzero_u64(detail)?;
        u32::try_from(v)
            .map_err(|_| FormulaDslError::new(span, FormulaDslErrorKind::InvalidLiteral { detail }))
    }

    fn parse_item(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let tok = self.peek();
        match tok.kind {
            TokenKind::Bind => self.parse_bind(),
            TokenKind::Var => self.parse_var(),
            TokenKind::Let => self.parse_let(),
            TokenKind::Drive => self.parse_drive(),
            TokenKind::Display => self.parse_display(),
            TokenKind::On => self.parse_on_block(),
            _ => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: "'bind', 'var', 'let', 'drive', 'display', or 'on'",
                    found: tok.kind.describe(),
                },
            )),
        }
    }

    fn parse_display(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::Display, "'display'")?;
        self.expect(&TokenKind::LParen, "'('")?;
        let expr = self.parse_expr()?;
        self.expect(&TokenKind::RParen, "')'")?;
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::Display { span, expr })
    }

    fn parse_bind(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::Bind, "'bind'")?;
        let (name, _) = self.expect_decl_ident()?;
        let ty = if matches!(self.peek_kind(), TokenKind::Colon) {
            self.advance();
            Some(self.expect_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;

        let (kw, kw_span) = self.expect_ident("'comp' or 'entity'")?;
        let target = match kw.as_str() {
            "comp" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let cid = self.expect_nonzero_u64("non-zero component id")?;
                self.expect(&TokenKind::RParen, "')'")?;
                if matches!(self.peek_kind(), TokenKind::Dot) {
                    self.advance();
                    let (field, channel) = self.parse_field_and_channel()?;
                    ParsedBindTarget::CompField {
                        component_id: cid,
                        field,
                        channel,
                    }
                } else {
                    ParsedBindTarget::Comp(cid)
                }
            }
            "entity" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let eid = self.expect_nonzero_u32("non-zero entity id")?;
                self.expect(&TokenKind::RParen, "')'")?;
                ParsedBindTarget::Entity(eid)
            }
            _ => {
                return Err(FormulaDslError::new(
                    kw_span,
                    FormulaDslErrorKind::UnexpectedToken {
                        expected: "'comp' or 'entity'",
                        found: format!("identifier '{kw}'"),
                    },
                ));
            }
        };
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::Bind {
            span,
            name,
            ty,
            target,
        })
    }

    fn parse_var(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::Var, "'var'")?;
        let (name, _) = self.expect_decl_ident()?;
        self.expect(&TokenKind::Colon, "':'")?;
        let ty = self.expect_type()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let init = self.parse_expr()?;
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::Var {
            span,
            name,
            ty,
            init,
        })
    }

    fn parse_let(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::Let, "'let'")?;
        let (name, _) = self.expect_decl_ident()?;
        let ty = if matches!(self.peek_kind(), TokenKind::Colon) {
            self.advance();
            Some(self.expect_type()?)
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

    fn parse_drive(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::Drive, "'drive'")?;
        let (head, head_span) = self.expect_ident("target reference")?;
        if head == "entity" && matches!(self.peek_kind(), TokenKind::LParen) {
            self.advance();
            let eid = self.expect_nonzero_u32("non-zero entity id")?;
            self.expect(&TokenKind::RParen, "')'")?;
            self.expect(&TokenKind::Dot, "'.'")?;
            return self.parse_drive_transform_delta(span, ParsedEntityRef::Literal(eid));
        }
        let target_comp = if head == "comp" && matches!(self.peek_kind(), TokenKind::LParen) {
            self.advance();
            let cid = self.expect_nonzero_u64("non-zero component id")?;
            self.expect(&TokenKind::RParen, "')'")?;
            ParsedCompRef::Literal(cid)
        } else {
            ParsedCompRef::Ident(head, head_span)
        };
        self.expect(&TokenKind::Dot, "'.'")?;
        if matches!(self.peek_kind(), TokenKind::Ident(s) if s == "transform_delta") {
            let entity_ref = match target_comp {
                ParsedCompRef::Ident(name, sp) => ParsedEntityRef::Ident(name, sp),
                ParsedCompRef::Literal(_) => {
                    return Err(FormulaDslError::new(
                        head_span,
                        FormulaDslErrorKind::TypeMismatch {
                            expected: "EntityRef".to_owned(),
                            found: "ComponentRef".to_owned(),
                        },
                    ));
                }
            };
            return self.parse_drive_transform_delta(span, entity_ref);
        }
        let (field, channel) = self.parse_field_and_channel()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let expr = self.parse_expr()?;
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedItem::DriveField {
            span,
            target: target_comp,
            field,
            channel,
            expr,
        })
    }

    fn parse_drive_transform_delta(
        &mut self,
        span: FormulaDslSpan,
        target: ParsedEntityRef,
    ) -> Result<ParsedItem, FormulaDslError> {
        let (kw, kw_span) = self.expect_ident("'transform_delta'")?;
        if kw != "transform_delta" {
            return Err(FormulaDslError::new(
                kw_span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: "'transform_delta'",
                    found: format!("identifier '{kw}'"),
                },
            ));
        }
        self.expect(&TokenKind::LParen, "'('")?;
        let mut delta_pos_y = None;
        let mut delta_yaw = None;
        if !matches!(self.peek_kind(), TokenKind::RParen) {
            loop {
                let (arg_name, arg_span) = self.expect_ident("'y' or 'yaw'")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let expr = self.parse_expr()?;
                match arg_name.as_str() {
                    "y" if delta_pos_y.is_none() => delta_pos_y = Some(expr),
                    "yaw" if delta_yaw.is_none() => delta_yaw = Some(expr),
                    "y" | "yaw" => {
                        return Err(FormulaDslError::new(
                            arg_span,
                            FormulaDslErrorKind::DuplicateSymbol { name: arg_name },
                        ));
                    }
                    _ => {
                        return Err(FormulaDslError::new(
                            arg_span,
                            FormulaDslErrorKind::UnexpectedToken {
                                expected: "'y' or 'yaw'",
                                found: format!("identifier '{arg_name}'"),
                            },
                        ));
                    }
                }
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        self.expect(&TokenKind::Semi, "';'")?;
        if delta_pos_y.is_none() && delta_yaw.is_none() {
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::InvalidArity {
                    func: "transform_delta".to_owned(),
                    expected: "at least one of y or yaw",
                    found: 0,
                },
            ));
        }
        Ok(ParsedItem::DriveTransformDelta {
            span,
            target,
            delta_pos_y,
            delta_yaw,
        })
    }

    pub(super) fn parse_field_and_channel(
        &mut self,
    ) -> Result<(ParsedFieldSpec, FormulaFieldChannel), FormulaDslError> {
        let (name, span) = self.expect_ident("field name or 'field(id)'")?;
        let field = if name == "field" && matches!(self.peek_kind(), TokenKind::LParen) {
            self.advance();
            let id = self.expect_nonzero_u32("non-zero field id")?;
            self.expect(&TokenKind::RParen, "')'")?;
            ParsedFieldSpec::Numeric(id, span)
        } else {
            ParsedFieldSpec::Name(name, span)
        };
        let channel = if matches!(self.peek_kind(), TokenKind::Dot) {
            self.advance();
            let (ch_str, ch_span) = self.expect_ident("channel ('x', 'y', 'z', 'w')")?;
            parse_channel_suffix(&ch_str).ok_or_else(|| {
                FormulaDslError::new(
                    ch_span,
                    FormulaDslErrorKind::UnexpectedToken {
                        expected: "channel ('x', 'y', 'z', 'w')",
                        found: format!("identifier '{ch_str}'"),
                    },
                )
            })?
        } else {
            FormulaFieldChannel::Whole
        };
        Ok((field, channel))
    }
}
