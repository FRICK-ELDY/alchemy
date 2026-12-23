//! Fail-closed lexer for Formula text DSL with byte-limit and control-char guards (s-911).
//!
//! Guarantees:
//! - Enforces [`MAX_DSL_TEXT_BYTES`] before scanning.
//! - Rejects ASCII control characters (`0x00..=0x1F`, `0x7F`) except `\n`, `\r`, `\t` fail-closed.
//! - Tracks 1-based `(line, col)` spans on every token.
//! - Skips `//` single-line comments and whitespace deterministically.
//!
//! Non-guarantees:
//! - Preservation of comments or original whitespace (canonical formatting normalizes output).

#![forbid(unsafe_code)]

use super::super::nodes::MAX_DSL_TEXT_BYTES;
use super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TokenKind {
    // Keywords
    Bind,
    Var,
    Let,
    Drive,
    Display,
    On,
    Set,
    If,
    Else,
    Delay,
    Sequence,
    True,
    False,
    // Identifiers & literals
    Ident(String),
    /// Unsigned integer literal; negative sign is folded by the parser so `i32::MIN` works cleanly.
    Int(u64),
    Float(f32),
    // Punctuation & delimiters
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Semi,
    Dot,
    // Operators
    Eq,
    EqEq,
    BangEq,
    Bang,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    AmpAmp,
    PipePipe,
    Eof,
}

impl TokenKind {
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Bind => "'bind'".to_owned(),
            Self::Var => "'var'".to_owned(),
            Self::Let => "'let'".to_owned(),
            Self::Drive => "'drive'".to_owned(),
            Self::Display => "'display'".to_owned(),
            Self::On => "'on'".to_owned(),
            Self::Set => "'set'".to_owned(),
            Self::If => "'if'".to_owned(),
            Self::Else => "'else'".to_owned(),
            Self::Delay => "'delay'".to_owned(),
            Self::Sequence => "'sequence'".to_owned(),
            Self::True => "'true'".to_owned(),
            Self::False => "'false'".to_owned(),
            Self::Ident(s) => format!("identifier '{s}'"),
            Self::Int(n) => format!("integer '{n}'"),
            Self::Float(v) => format!("float '{v}'"),
            Self::LParen => "'('".to_owned(),
            Self::RParen => "')'".to_owned(),
            Self::LBrace => "'{'".to_owned(),
            Self::RBrace => "'}'".to_owned(),
            Self::Comma => "','".to_owned(),
            Self::Colon => "':'".to_owned(),
            Self::Semi => "';'".to_owned(),
            Self::Dot => "'.'".to_owned(),
            Self::Eq => "'='".to_owned(),
            Self::EqEq => "'=='".to_owned(),
            Self::BangEq => "'!='".to_owned(),
            Self::Bang => "'!'".to_owned(),
            Self::Lt => "'<'".to_owned(),
            Self::LtEq => "'<='".to_owned(),
            Self::Gt => "'>'".to_owned(),
            Self::GtEq => "'>='".to_owned(),
            Self::Plus => "'+'".to_owned(),
            Self::Minus => "'-'".to_owned(),
            Self::Star => "'*'".to_owned(),
            Self::Slash => "'/'".to_owned(),
            Self::AmpAmp => "'&&'".to_owned(),
            Self::PipePipe => "'||'".to_owned(),
            Self::Eof => "end of input".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    pub kind: TokenKind,
    pub span: FormulaDslSpan,
}

/// Tokenize `src` into a deterministic token stream terminated by [`TokenKind::Eof`].
pub(super) fn tokenize(src: &str) -> Result<Vec<Token>, FormulaDslError> {
    if src.len() > MAX_DSL_TEXT_BYTES {
        return Err(FormulaDslError::new(
            FormulaDslSpan::START,
            FormulaDslErrorKind::InputTooLarge {
                bytes: src.len(),
                max: MAX_DSL_TEXT_BYTES,
            },
        ));
    }

    let bytes = src.as_bytes();
    let mut pos = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens = Vec::new();

    while pos < bytes.len() {
        let b = bytes[pos];

        // Reject forbidden ASCII control characters fail-closed (even inside comments).
        if (b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')) || b == 0x7F {
            return Err(FormulaDslError::new(
                FormulaDslSpan::new(line, col),
                FormulaDslErrorKind::ControlCharacter { byte: b },
            ));
        }

        // Whitespace
        if b == b'\n' {
            pos += 1;
            line += 1;
            col = 1;
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r') {
            pos += 1;
            col += 1;
            continue;
        }

        // Line comments: `// ...` (scan for forbidden control chars; advance `col` per UTF-8 char).
        if b == b'/' && bytes.get(pos + 1) == Some(&b'/') {
            pos += 2;
            col += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                let cb = bytes[pos];
                if (cb < 0x20 && !matches!(cb, b'\r' | b'\t')) || cb == 0x7F {
                    return Err(FormulaDslError::new(
                        FormulaDslSpan::new(line, col),
                        FormulaDslErrorKind::ControlCharacter { byte: cb },
                    ));
                }
                pos += 1;
                if (cb & 0xC0) != 0x80 {
                    col += 1;
                }
            }
            continue;
        }

        let span = FormulaDslSpan::new(line, col);

        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
                col += 1;
            }
            let text = &src[start..pos];
            let kind = match text {
                "bind" => TokenKind::Bind,
                "var" => TokenKind::Var,
                "let" => TokenKind::Let,
                "drive" => TokenKind::Drive,
                "display" => TokenKind::Display,
                "on" => TokenKind::On,
                "set" => TokenKind::Set,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "delay" => TokenKind::Delay,
                "sequence" => TokenKind::Sequence,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                _ => TokenKind::Ident(text.to_owned()),
            };
            tokens.push(Token { kind, span });
            continue;
        }

        // Numeric literal (int or float)
        if b.is_ascii_digit() {
            let start = pos;
            let mut is_float = false;
            while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                pos += 1;
                col += 1;
            }
            if bytes.get(pos) == Some(&b'.') && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit) {
                is_float = true;
                pos += 1;
                col += 1;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                    col += 1;
                }
            }
            if matches!(bytes.get(pos), Some(b'e' | b'E')) {
                is_float = true;
                pos += 1;
                col += 1;
                if matches!(bytes.get(pos), Some(b'+' | b'-')) {
                    pos += 1;
                    col += 1;
                }
                let exp_start = pos;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                    col += 1;
                }
                if pos == exp_start {
                    return Err(FormulaDslError::new(
                        span,
                        FormulaDslErrorKind::InvalidLiteral {
                            detail: "missing exponent digits in float literal",
                        },
                    ));
                }
            }
            // Reject trailing identifier characters glued to a number (e.g. `123abc` or `1.0f`).
            if bytes
                .get(pos)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            {
                return Err(FormulaDslError::new(
                    span,
                    FormulaDslErrorKind::InvalidLiteral {
                        detail: "unexpected suffix on numeric literal",
                    },
                ));
            }
            let lit = &src[start..pos];
            let kind = if is_float {
                let v: f32 = lit.parse().map_err(|_| {
                    FormulaDslError::new(
                        span,
                        FormulaDslErrorKind::InvalidLiteral {
                            detail: "malformed f32 literal",
                        },
                    )
                })?;
                if !v.is_finite() {
                    return Err(FormulaDslError::new(
                        span,
                        FormulaDslErrorKind::InvalidLiteral {
                            detail: "non-finite f32 literal",
                        },
                    ));
                }
                TokenKind::Float(v)
            } else {
                let n: u64 = lit.parse().map_err(|_| {
                    FormulaDslError::new(
                        span,
                        FormulaDslErrorKind::InvalidLiteral {
                            detail: "integer literal overflow",
                        },
                    )
                })?;
                TokenKind::Int(n)
            };
            tokens.push(Token { kind, span });
            continue;
        }

        // Two-character operators
        if let Some(next) = bytes.get(pos + 1).copied() {
            let two = match (b, next) {
                (b'=', b'=') => Some(TokenKind::EqEq),
                (b'!', b'=') => Some(TokenKind::BangEq),
                (b'<', b'=') => Some(TokenKind::LtEq),
                (b'>', b'=') => Some(TokenKind::GtEq),
                (b'&', b'&') => Some(TokenKind::AmpAmp),
                (b'|', b'|') => Some(TokenKind::PipePipe),
                _ => None,
            };
            if let Some(kind) = two {
                tokens.push(Token { kind, span });
                pos += 2;
                col += 2;
                continue;
            }
        }

        // Single-character punctuation & operators
        let single = match b {
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b',' => Some(TokenKind::Comma),
            b':' => Some(TokenKind::Colon),
            b';' => Some(TokenKind::Semi),
            b'.' => Some(TokenKind::Dot),
            b'=' => Some(TokenKind::Eq),
            b'!' => Some(TokenKind::Bang),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            _ => None,
        };
        if let Some(kind) = single {
            tokens.push(Token { kind, span });
            pos += 1;
            col += 1;
            continue;
        }

        let ch = src[pos..].chars().next().unwrap_or('\u{FFFD}');
        return Err(FormulaDslError::new(
            span,
            FormulaDslErrorKind::UnexpectedChar { ch },
        ));
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: FormulaDslSpan::new(line, col),
    });
    Ok(tokens)
}
