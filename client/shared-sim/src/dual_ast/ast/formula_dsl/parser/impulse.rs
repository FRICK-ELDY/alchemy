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
use super::super::error::{
    FormulaDslError, FormulaDslErrorKind, FormulaDslSpan, MAX_FORMULA_DSL_BLOCK_DEPTH,
};
use super::super::lexer::TokenKind;
use super::super::syntax::{
    ParsedCompRef, ParsedEntityRef, ParsedFieldSpec, ParsedImpulseStmt, ParsedItem, ParsedPulseArg,
    ParsedTrigger,
};
use super::items::Parser;

impl<'a> Parser<'a> {
    pub(super) fn parse_on_block(&mut self) -> Result<ParsedItem, FormulaDslError> {
        let span = self.expect(&TokenKind::On, "'on'")?;
        let (trig_name, trig_span) = self.expect_ident(
            "'button', 'pulse', 'timer', 'grab_start', 'grab_end', 'contact_enter', 'contact_exit', 'gaze_enter', or 'gaze_exit'",
        )?;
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
            "contact_enter" => ParsedTrigger::ContactEnter {
                target: self.parse_entity_ref()?,
            },
            "contact_exit" => ParsedTrigger::ContactExit {
                target: self.parse_entity_ref()?,
            },
            "gaze_enter" => ParsedTrigger::GazeEnter {
                target: self.parse_entity_ref()?,
            },
            "gaze_exit" => ParsedTrigger::GazeExit {
                target: self.parse_entity_ref()?,
            },
            _ => {
                return Err(FormulaDslError::new(
                    trig_span,
                    FormulaDslErrorKind::UnexpectedToken {
                        expected: "'button', 'pulse', 'timer', 'grab_start', 'grab_end', 'contact_enter', 'contact_exit', 'gaze_enter', or 'gaze_exit'",
                        found: format!("identifier '{trig_name}'"),
                    },
                ));
            }
        };
        self.expect(&TokenKind::RParen, "')'")?;
        let stmts = self.parse_braced_impulse_stmts()?;
        Ok(ParsedItem::OnBlock {
            span,
            trigger,
            stmts,
        })
    }

    fn enter_block_depth(&mut self, span: FormulaDslSpan) -> Result<(), FormulaDslError> {
        self.block_depth += 1;
        if self.block_depth > MAX_FORMULA_DSL_BLOCK_DEPTH {
            self.block_depth -= 1;
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::BlockDepthExceeded {
                    max: MAX_FORMULA_DSL_BLOCK_DEPTH,
                },
            ));
        }
        Ok(())
    }

    fn parse_braced_impulse_stmts(&mut self) -> Result<Vec<ParsedImpulseStmt>, FormulaDslError> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            stmts.push(self.parse_impulse_stmt()?);
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(stmts)
    }

    fn parse_if_stmt(&mut self) -> Result<ParsedImpulseStmt, FormulaDslError> {
        let span = self.expect(&TokenKind::If, "'if'")?;
        self.enter_block_depth(span)?;
        let res = (|| {
            self.expect(&TokenKind::LParen, "'('")?;
            let cond = self.parse_expr()?;
            self.expect(&TokenKind::RParen, "')'")?;
            let then_stmts = self.parse_braced_impulse_stmts()?;
            let else_stmts = if matches!(self.peek_kind(), TokenKind::Else) {
                self.advance();
                if matches!(self.peek_kind(), TokenKind::If) {
                    vec![self.parse_if_stmt()?]
                } else {
                    self.parse_braced_impulse_stmts()?
                }
            } else {
                Vec::new()
            };
            Ok(ParsedImpulseStmt::If {
                span,
                cond,
                then_stmts,
                else_stmts,
            })
        })();
        self.block_depth -= 1;
        res
    }

    fn parse_impulse_stmt(&mut self) -> Result<ParsedImpulseStmt, FormulaDslError> {
        match self.peek_kind() {
            TokenKind::If => return self.parse_if_stmt(),
            TokenKind::Delay => {
                let span = self.advance().span;
                self.enter_block_depth(span)?;
                let res = (|| {
                    self.expect(&TokenKind::LParen, "'('")?;
                    let duration = self.parse_expr()?;
                    self.expect(&TokenKind::RParen, "')'")?;
                    let stmts = self.parse_braced_impulse_stmts()?;
                    Ok(ParsedImpulseStmt::Delay {
                        span,
                        duration,
                        stmts,
                    })
                })();
                self.block_depth -= 1;
                return res;
            }
            TokenKind::Sequence => {
                let span = self.advance().span;
                self.enter_block_depth(span)?;
                let res = self
                    .parse_braced_impulse_stmts()
                    .map(|stmts| ParsedImpulseStmt::Sequence { span, stmts });
                self.block_depth -= 1;
                return res;
            }
            TokenKind::LBrace => {
                let span = self.peek().span;
                self.enter_block_depth(span)?;
                let res = self
                    .parse_braced_impulse_stmts()
                    .map(|stmts| ParsedImpulseStmt::Block { span, stmts });
                self.block_depth -= 1;
                return res;
            }
            _ => {}
        }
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

    pub(super) fn parse_field_and_channel(
        &mut self,
    ) -> Result<(ParsedFieldSpec, crate::dual_ast::FormulaFieldChannel), FormulaDslError> {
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
            super::super::fields::parse_channel_suffix(&ch_str).ok_or_else(|| {
                FormulaDslError::new(
                    ch_span,
                    FormulaDslErrorKind::UnexpectedToken {
                        expected: "channel ('x', 'y', 'z', 'w')",
                        found: format!("identifier '{ch_str}'"),
                    },
                )
            })?
        } else {
            crate::dual_ast::FormulaFieldChannel::Whole
        };
        Ok((field, channel))
    }
}

fn is_node_active_field(field: &ParsedFieldSpec) -> bool {
    match field {
        ParsedFieldSpec::Name(n, _) => n == "NODE_ACTIVE",
        ParsedFieldSpec::Numeric(id, _) => *id == edit_field_id::NODE_ACTIVE,
    }
}
