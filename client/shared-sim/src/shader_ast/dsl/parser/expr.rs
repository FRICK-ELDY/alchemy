//! Recursive-descent expression parser with operator precedence for Shader text DSL (s-1048).
//!
//! Guarantees:
//! - Standard arithmetic precedence (`*`, `/` tighter than `+`, `-`; unary `-` and postfix `.ch`
//!   tightest) and left-associative binary chaining.
//! - Enforces [`super::super::error::MAX_SHADER_DSL_EXPR_DEPTH`] across parentheses, unary ops,
//!   function calls, binary operator chains, and postfix channel chains so deep ASTs cannot
//!   overflow the stack during lowering or drop.
//! - Supports `_` omitted optional argument placeholders inside function calls.
//!
//! Non-guarantees:
//! - Type validity of operators, channels, or function arguments (see [`super::super::typecheck`]).

#![forbid(unsafe_code)]

use super::super::super::types::{SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};
use super::super::error::{ShaderDslError, ShaderDslErrorKind};
use super::super::lexer::TokenKind;
use super::super::syntax::{ParsedBinaryOp, ParsedExpr, ParsedExprKind};
use super::{normalize_f32, Parser};

impl Parser<'_> {
    pub(super) fn parse_expr(&mut self) -> Result<ParsedExpr, ShaderDslError> {
        let span = self.peek().span;
        self.enter_expr(span)?;
        let res = self.parse_add_sub();
        self.leave_expr();
        res
    }

    fn parse_add_sub(&mut self) -> Result<ParsedExpr, ShaderDslError> {
        let mut lhs = self.parse_mul_div()?;
        let mut pushed = 0usize;
        let res = loop {
            let op = match self.peek().kind {
                TokenKind::Plus => ParsedBinaryOp::Add,
                TokenKind::Minus => ParsedBinaryOp::Sub,
                _ => break Ok(lhs),
            };
            let span = self.advance().span;
            if let Err(err) = self.enter_expr(span) {
                break Err(err);
            }
            pushed += 1;
            let rhs = match self.parse_mul_div() {
                Ok(r) => r,
                Err(err) => break Err(err),
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        };
        for _ in 0..pushed {
            self.leave_expr();
        }
        res
    }

    fn parse_mul_div(&mut self) -> Result<ParsedExpr, ShaderDslError> {
        let mut lhs = self.parse_unary()?;
        let mut pushed = 0usize;
        let res = loop {
            let op = match self.peek().kind {
                TokenKind::Star => ParsedBinaryOp::Mul,
                TokenKind::Slash => ParsedBinaryOp::Div,
                _ => break Ok(lhs),
            };
            let span = self.advance().span;
            if let Err(err) = self.enter_expr(span) {
                break Err(err);
            }
            pushed += 1;
            let rhs = match self.parse_unary() {
                Ok(r) => r,
                Err(err) => break Err(err),
            };
            lhs = ParsedExpr {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        };
        for _ in 0..pushed {
            self.leave_expr();
        }
        res
    }

    fn parse_unary(&mut self) -> Result<ParsedExpr, ShaderDslError> {
        if matches!(self.peek().kind, TokenKind::Minus) {
            let span = self.advance().span;
            // Fold negative numeric literal directly into FloatLit so Const(-x) round-trips cleanly,
            // while still passing through postfix parsing for uniform error reporting.
            match self.peek().kind {
                TokenKind::Float(v) => {
                    self.advance();
                    let lit = make_float_lit(span, -v)?;
                    return self.parse_postfix_on(lit);
                }
                TokenKind::Int(n) => {
                    self.advance();
                    let lit = make_float_lit(span, -(n as f32))?;
                    return self.parse_postfix_on(lit);
                }
                _ => {}
            }
            self.enter_expr(span)?;
            let operand = self.parse_unary();
            self.leave_expr();
            return Ok(ParsedExpr {
                span,
                kind: ParsedExprKind::Neg(Box::new(operand?)),
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<ParsedExpr, ShaderDslError> {
        let base = self.parse_primary()?;
        self.parse_postfix_on(base)
    }

    fn parse_postfix_on(&mut self, mut expr: ParsedExpr) -> Result<ParsedExpr, ShaderDslError> {
        let mut pushed = 0usize;
        let res = loop {
            if !self.eat(&TokenKind::Dot) {
                break Ok(expr);
            }
            let (channel, span) = match self.expect_ident("channel selector") {
                Ok(v) => v,
                Err(err) => break Err(err),
            };
            if let Err(err) = self.enter_expr(span) {
                break Err(err);
            }
            pushed += 1;
            expr = ParsedExpr {
                span,
                kind: ParsedExprKind::Channel {
                    base: Box::new(expr),
                    channel,
                },
            };
        };
        for _ in 0..pushed {
            self.leave_expr();
        }
        res
    }

    fn parse_primary(&mut self) -> Result<ParsedExpr, ShaderDslError> {
        let tok = self.peek();
        let span = tok.span;
        match &tok.kind {
            TokenKind::Float(v) => {
                let val = *v;
                self.advance();
                make_float_lit(span, val)
            }
            TokenKind::Int(n) => {
                let val = *n as f32;
                self.advance();
                make_float_lit(span, val)
            }
            TokenKind::LParen => {
                self.advance();
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(inner)
            }
            TokenKind::Ident(name) => {
                let ident = name.clone();
                self.advance();
                if matches!(self.peek().kind, TokenKind::LParen) {
                    self.advance();
                    let args = self.parse_call_args()?;
                    self.expect(&TokenKind::RParen, "')'")?;
                    Ok(ParsedExpr {
                        span,
                        kind: ParsedExprKind::Call { name: ident, args },
                    })
                } else {
                    Ok(ParsedExpr {
                        span,
                        kind: ParsedExprKind::Ident(ident),
                    })
                }
            }
            TokenKind::Eof => Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::UnexpectedEof {
                    expected: "expression",
                },
            )),
            _ => Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::UnexpectedToken {
                    expected: "expression",
                    found: tok.kind.describe(),
                },
            )),
        }
    }

    fn parse_call_args(&mut self) -> Result<Vec<Option<ParsedExpr>>, ShaderDslError> {
        let mut args = Vec::new();
        if matches!(self.peek().kind, TokenKind::RParen) {
            return Ok(args);
        }
        loop {
            if self.eat(&TokenKind::Underscore) {
                args.push(None);
            } else {
                args.push(Some(self.parse_expr()?));
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            if matches!(self.peek().kind, TokenKind::RParen) {
                break;
            }
        }
        Ok(args)
    }
}

fn make_float_lit(
    span: super::super::error::ShaderDslSpan,
    raw: f32,
) -> Result<ParsedExpr, ShaderDslError> {
    let v = normalize_f32(raw);
    if !v.is_finite() || !(SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(&v) {
        return Err(ShaderDslError::new(
            span,
            ShaderDslErrorKind::InvalidLiteral {
                detail: "numeric literal is non-finite or out of allowed range",
            },
        ));
    }
    Ok(ParsedExpr {
        span,
        kind: ParsedExprKind::FloatLit(v),
    })
}
