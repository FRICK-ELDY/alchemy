//! Expression precedence parser with strict recursion depth guard for Formula DSL (s-911).
//!
//! Guarantees:
//! - Enforces [`MAX_FORMULA_DSL_EXPR_DEPTH`] across parentheses, unary ops, calls, binary chains,
//!   and postfix channel chains.
//! - Folds signed numeric literals (`-1.5`, `i32::MIN`) and rejects out-of-range constants fail-closed.
//!
//! Non-guarantees:
//! - Static typechecking (see [`super::super::typecheck`]).

#![forbid(unsafe_code)]

use super::super::error::{
    FormulaDslError, FormulaDslErrorKind, FormulaDslSpan, MAX_FORMULA_DSL_EXPR_DEPTH,
};
use super::super::fields::parse_channel_suffix;
use super::super::lexer::TokenKind;
use super::super::syntax::{ParsedBinaryOp, ParsedExpr, ParsedExprKind, ParsedUnaryOp};
use super::items::Parser;
use crate::scene_store::{FORMULA_NODE_CONST_MAX, FORMULA_NODE_CONST_MIN};

impl<'a> Parser<'a> {
    pub(super) fn parse_expr(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        self.enter_depth(self.peek().span)?;
        let res = self.parse_or();
        self.depth -= 1;
        res
    }

    fn enter_depth(&mut self, span: FormulaDslSpan) -> Result<(), FormulaDslError> {
        self.depth += 1;
        if self.depth > MAX_FORMULA_DSL_EXPR_DEPTH {
            self.depth -= 1;
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::ExprDepthExceeded {
                    max: MAX_FORMULA_DSL_EXPR_DEPTH,
                },
            ));
        }
        Ok(())
    }

    fn parse_or(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut lhs = self.parse_and()?;
        let mut steps = 0usize;
        while matches!(self.peek_kind(), TokenKind::PipePipe) {
            let span = self.advance().span;
            if let Err(e) = self.enter_depth(span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let rhs = match self.parse_and() {
                Ok(r) => r,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op: ParsedBinaryOp::Or,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        self.depth -= steps;
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut lhs = self.parse_equality()?;
        let mut steps = 0usize;
        while matches!(self.peek_kind(), TokenKind::AmpAmp) {
            let span = self.advance().span;
            if let Err(e) = self.enter_depth(span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let rhs = match self.parse_equality() {
                Ok(r) => r,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op: ParsedBinaryOp::And,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        self.depth -= steps;
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut lhs = self.parse_comparison()?;
        let mut steps = 0usize;
        loop {
            let op = match self.peek_kind() {
                TokenKind::EqEq => ParsedBinaryOp::Eq,
                TokenKind::BangEq => ParsedBinaryOp::Ne,
                _ => break,
            };
            let span = self.advance().span;
            if let Err(e) = self.enter_depth(span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let rhs = match self.parse_comparison() {
                Ok(r) => r,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        self.depth -= steps;
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut lhs = self.parse_additive()?;
        let mut steps = 0usize;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Lt => ParsedBinaryOp::Lt,
                TokenKind::LtEq => ParsedBinaryOp::Le,
                TokenKind::Gt => ParsedBinaryOp::Gt,
                TokenKind::GtEq => ParsedBinaryOp::Ge,
                _ => break,
            };
            let span = self.advance().span;
            if let Err(e) = self.enter_depth(span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let rhs = match self.parse_additive() {
                Ok(r) => r,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        self.depth -= steps;
        Ok(lhs)
    }

    fn parse_additive(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut lhs = self.parse_multiplicative()?;
        let mut steps = 0usize;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Plus => ParsedBinaryOp::Add,
                TokenKind::Minus => ParsedBinaryOp::Sub,
                _ => break,
            };
            let span = self.advance().span;
            if let Err(e) = self.enter_depth(span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let rhs = match self.parse_multiplicative() {
                Ok(r) => r,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        self.depth -= steps;
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut lhs = self.parse_unary()?;
        let mut steps = 0usize;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Star => ParsedBinaryOp::Mul,
                TokenKind::Slash => ParsedBinaryOp::Div,
                _ => break,
            };
            let span = self.advance().span;
            if let Err(e) = self.enter_depth(span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let rhs = match self.parse_unary() {
                Ok(r) => r,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        self.depth -= steps;
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        match self.peek_kind() {
            TokenKind::Bang => {
                let span = self.advance().span;
                self.enter_depth(span)?;
                let operand = self.parse_unary();
                self.depth -= 1;
                Ok(ParsedExpr {
                    span,
                    kind: ParsedExprKind::Unary {
                        op: ParsedUnaryOp::Not,
                        operand: Box::new(operand?),
                    },
                })
            }
            TokenKind::Minus => {
                let span = self.advance().span;
                match self.peek_kind() {
                    TokenKind::Float(v) => {
                        let neg = -*v;
                        self.advance();
                        check_const_f32_range(neg, span)?;
                        Ok(ParsedExpr {
                            span,
                            kind: ParsedExprKind::FloatLit(neg),
                        })
                    }
                    TokenKind::Int(raw) => {
                        let u = *raw;
                        self.advance();
                        let val = fold_negative_i32(u, span)?;
                        Ok(ParsedExpr {
                            span,
                            kind: ParsedExprKind::IntLit(val),
                        })
                    }
                    _ => {
                        self.enter_depth(span)?;
                        let operand = self.parse_unary();
                        self.depth -= 1;
                        Ok(ParsedExpr {
                            span,
                            kind: ParsedExprKind::Unary {
                                op: ParsedUnaryOp::Neg,
                                operand: Box::new(operand?),
                            },
                        })
                    }
                }
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let mut expr = self.parse_primary()?;
        let mut steps = 0usize;
        while matches!(self.peek_kind(), TokenKind::Dot) {
            let dot_span = self.advance().span;
            if let Err(e) = self.enter_depth(dot_span) {
                self.depth -= steps;
                return Err(e);
            }
            steps += 1;
            let (ch_str, ch_span) = match self.expect_ident("channel ('x', 'y', 'z', 'w')") {
                Ok(v) => v,
                Err(e) => {
                    self.depth -= steps;
                    return Err(e);
                }
            };
            let Some(channel) = parse_channel_suffix(&ch_str) else {
                self.depth -= steps;
                return Err(FormulaDslError::new(
                    ch_span,
                    FormulaDslErrorKind::UnexpectedToken {
                        expected: "channel ('x', 'y', 'z', 'w')",
                        found: format!("identifier '{ch_str}'"),
                    },
                ));
            };
            expr = ParsedExpr {
                span: ch_span,
                kind: ParsedExprKind::Channel {
                    base: Box::new(expr),
                    channel,
                },
            };
        }
        self.depth -= steps;
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<ParsedExpr, FormulaDslError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::True => {
                self.advance();
                Ok(ParsedExpr {
                    span: tok.span,
                    kind: ParsedExprKind::BoolLit(true),
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(ParsedExpr {
                    span: tok.span,
                    kind: ParsedExprKind::BoolLit(false),
                })
            }
            TokenKind::Int(raw) => {
                self.advance();
                let val = i32::try_from(raw).map_err(|_| {
                    FormulaDslError::new(
                        tok.span,
                        FormulaDslErrorKind::InvalidLiteral {
                            detail: "integer literal exceeds i32 range",
                        },
                    )
                })?;
                Ok(ParsedExpr {
                    span: tok.span,
                    kind: ParsedExprKind::IntLit(val),
                })
            }
            TokenKind::Float(v) => {
                self.advance();
                check_const_f32_range(v, tok.span)?;
                Ok(ParsedExpr {
                    span: tok.span,
                    kind: ParsedExprKind::FloatLit(v),
                })
            }
            TokenKind::LParen => {
                self.advance();
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(inner)
            }
            TokenKind::Ident(name) => {
                self.advance();
                if matches!(self.peek_kind(), TokenKind::LParen) {
                    self.advance();
                    if name == "entity" {
                        let eid = self.expect_nonzero_u32("non-zero entity id")?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        return Ok(ParsedExpr {
                            span: tok.span,
                            kind: ParsedExprKind::EntityLit(eid),
                        });
                    }
                    if name == "comp" {
                        let cid = self.expect_nonzero_u64("non-zero component id")?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        return Ok(ParsedExpr {
                            span: tok.span,
                            kind: ParsedExprKind::CompLit(cid),
                        });
                    }
                    let mut args = Vec::new();
                    if !matches!(self.peek_kind(), TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr()?);
                            if matches!(self.peek_kind(), TokenKind::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen, "')'")?;
                    Ok(ParsedExpr {
                        span: tok.span,
                        kind: ParsedExprKind::Call { name, args },
                    })
                } else {
                    Ok(ParsedExpr {
                        span: tok.span,
                        kind: ParsedExprKind::Ident(name),
                    })
                }
            }
            TokenKind::Eof => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedEof {
                    expected: "expression",
                },
            )),
            other => Err(FormulaDslError::new(
                tok.span,
                FormulaDslErrorKind::UnexpectedToken {
                    expected: "expression",
                    found: other.describe(),
                },
            )),
        }
    }
}

fn check_const_f32_range(v: f32, span: FormulaDslSpan) -> Result<(), FormulaDslError> {
    if !v.is_finite() || !(FORMULA_NODE_CONST_MIN..=FORMULA_NODE_CONST_MAX).contains(&v) {
        return Err(FormulaDslError::new(
            span,
            FormulaDslErrorKind::InvalidLiteral {
                detail: "f32 constant out of finite FormulaNode range",
            },
        ));
    }
    Ok(())
}

fn fold_negative_i32(raw: u64, span: FormulaDslSpan) -> Result<i32, FormulaDslError> {
    if raw == (i32::MAX as u64) + 1 {
        Ok(i32::MIN)
    } else if raw <= i32::MAX as u64 {
        Ok(-(raw as i32))
    } else {
        Err(FormulaDslError::new(
            span,
            FormulaDslErrorKind::InvalidLiteral {
                detail: "negative integer literal exceeds i32 range",
            },
        ))
    }
}
