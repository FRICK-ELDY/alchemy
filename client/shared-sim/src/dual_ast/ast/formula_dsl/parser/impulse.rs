//! Impulse `on` block and statement parsing for Formula DSL (s-911).
//!
//! Guarantees:
//! - Parses `on button`/`pulse`/`timer`/`grab_start`/`grab_end` blocks and `var = expr` /
//!   `set target.FIELD = expr` / `set entity.NODE_ACTIVE = expr` statements fail-closed.
//!
//! Non-guarantees:
//! - Static symbol/type checking of triggers and sinks (see [`super::super::typecheck`]).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;

use super::super::super::formula_types::FormulaFieldChannel;
use super::super::error::{FormulaDslError, FormulaDslErrorKind};
use super::super::lexer::TokenKind;
use super::super::syntax::{
    ParsedCompRef, ParsedEntityRef, ParsedFieldSpec, ParsedImpulseStmt, ParsedItem, ParsedPulseArg,
    ParsedTrigger,
};
use super::items::Parser;

impl<'a> Parser<'a> {
    pub(super) fn parse_on_block(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::On, "'on'")?;
        let (trig_name, trig_span) =
            self.expect_ident("'button', 'pulse', 'timer', 'grab_start', or 'grab_end'")?;
        self.expect(&TokenKind::LParen, "'('")?;
        let trigger = match trig_name.as_str() {
            "button" => ParsedTrigger::Button {
                target: self.parse_comp_ref()?,
            },
            "pulse" => {
                let arg = if matches!(self.peek_kind(), TokenKind::RParen) {
                    None
                } else if let TokenKind::Int(v) = self.peek_kind() {
                    let sp = self.peek().span;
                    let val = *v;
                    self.advance();
                    let u = u32::try_from(val).map_err(|_| {
                        FormulaDslError::new(
                            sp,
                            FormulaDslErrorKind::InvalidLiteral {
                                detail: "pulse counter exceeds u32 range",
                            },
                        )
                    })?;
                    Some(ParsedPulseArg::InitialCount(u))
                } else {
                    let (name, sp) = self.expect_ident("pulse bind identifier")?;
                    Some(ParsedPulseArg::Ident(name, sp))
                };
                ParsedTrigger::Pulse { arg }
            }
            "timer" => ParsedTrigger::Timer {
                period: self.parse_expr()?,
            },
            "grab_start" => ParsedTrigger::GrabStart {
                target: self.parse_entity_ref()?,
            },
            "grab_end" => ParsedTrigger::GrabEnd {
                target: self.parse_entity_ref()?,
            },
            _ => {
                return Err(FormulaDslError::new(
                    trig_span,
                    FormulaDslErrorKind::UnexpectedToken {
                        expected: "'button', 'pulse', 'timer', 'grab_start', or 'grab_end'",
                        found: format!("identifier '{trig_name}'"),
                    },
                ));
            }
        };
        self.expect(&TokenKind::RParen, "')'")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            stmts.push(self.parse_impulse_stmt()?);
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(ParsedItem::OnBlock {
            span,
            trigger,
            stmts,
        })
    }

    fn parse_impulse_stmt(&mut self) -> Result<ParsedImpulseStmt, FormulaDslError> {
        if matches!(self.peek_kind(), TokenKind::Set) {
            let span = self.advance().span;
            let (head, head_span) = self.expect_ident("target reference")?;
            if head == "entity" && matches!(self.peek_kind(), TokenKind::LParen) {
                self.advance();
                let eid = self.expect_nonzero_u32("non-zero entity id")?;
                self.expect(&TokenKind::RParen, "')'")?;
                self.expect(&TokenKind::Dot, "'.'")?;
                let (field, channel) = self.parse_field_and_channel()?;
                self.expect(&TokenKind::Eq, "'='")?;
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::Semi, "';'")?;
                if !is_node_active_field(&field) || channel != FormulaFieldChannel::Whole {
                    return Err(FormulaDslError::new(
                        span,
                        FormulaDslErrorKind::UnexpectedToken {
                            expected: "'NODE_ACTIVE' on entity target",
                            found: "other field or channel".to_owned(),
                        },
                    ));
                }
                return Ok(ParsedImpulseStmt::SetNodeActive {
                    span,
                    target: ParsedEntityRef::Literal(eid),
                    expr,
                });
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
            let (field, channel) = self.parse_field_and_channel()?;
            self.expect(&TokenKind::Eq, "'='")?;
            let expr = self.parse_expr()?;
            self.expect(&TokenKind::Semi, "';'")?;
            if is_node_active_field(&field) && channel == FormulaFieldChannel::Whole {
                if let ParsedCompRef::Ident(name, sp) = target_comp {
                    return Ok(ParsedImpulseStmt::SetNodeActive {
                        span,
                        target: ParsedEntityRef::Ident(name, sp),
                        expr,
                    });
                }
            }
            return Ok(ParsedImpulseStmt::SetField {
                span,
                target: target_comp,
                field,
                channel,
                expr,
            });
        }

        let (var_name, span) = self.expect_ident("variable assignment or 'set'")?;
        self.expect(&TokenKind::Eq, "'='")?;
        let expr = self.parse_expr()?;
        self.expect(&TokenKind::Semi, "';'")?;
        Ok(ParsedImpulseStmt::AssignVar {
            span,
            var_name,
            expr,
        })
    }

    fn parse_comp_ref(&mut self) -> Result<ParsedCompRef, FormulaDslError> {
        let (name, span) = self.expect_ident("component reference")?;
        if name == "comp" && matches!(self.peek_kind(), TokenKind::LParen) {
            self.advance();
            let cid = self.expect_nonzero_u64("non-zero component id")?;
            self.expect(&TokenKind::RParen, "')'")?;
            Ok(ParsedCompRef::Literal(cid))
        } else {
            Ok(ParsedCompRef::Ident(name, span))
        }
    }

    fn parse_entity_ref(&mut self) -> Result<ParsedEntityRef, FormulaDslError> {
        let (name, span) = self.expect_ident("entity reference")?;
        if name == "entity" && matches!(self.peek_kind(), TokenKind::LParen) {
            self.advance();
            let eid = self.expect_nonzero_u32("non-zero entity id")?;
            self.expect(&TokenKind::RParen, "')'")?;
            Ok(ParsedEntityRef::Literal(eid))
        } else {
            Ok(ParsedEntityRef::Ident(name, span))
        }
    }
}

fn is_node_active_field(field: &ParsedFieldSpec) -> bool {
    match field {
        ParsedFieldSpec::Name(n, _) => n == "NODE_ACTIVE",
        ParsedFieldSpec::Numeric(id, _) => *id == edit_field_id::NODE_ACTIVE,
    }
}
