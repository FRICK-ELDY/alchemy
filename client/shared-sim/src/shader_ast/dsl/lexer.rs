//! Fail-closed lexer for Shader text DSL with byte-limit and control-char guards (s-1048).
//!
//! Guarantees:
//! - Enforces [`MAX_SHADER_DSL_BYTES`] before scanning.
//! - Rejects forbidden ASCII control characters (`0x00..=0x1F`, `0x7F` except `\n`, `\r`, `\t`),
//!   including inside `//` line comments.
//! - Tracks 1-based `(line, col)` spans on every emitted token.
//!
//! Non-guarantees:
//! - Preserving comments or arbitrary whitespace.

#![forbid(unsafe_code)]

use super::error::{ShaderDslError, ShaderDslErrorKind, ShaderDslSpan, MAX_SHADER_DSL_BYTES};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TokenKind {
    // Keywords
    Param,
    Tex,
    Let,
    Surface,
    Range,
    Underscore,
    // Identifiers & literals
    Ident(String),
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
    Eq,
    // Arithmetic operators
    Plus,
    Minus,
    Star,
    Slash,
    Eof,
}

impl TokenKind {
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Param => "'param'".to_owned(),
            Self::Tex => "'tex'".to_owned(),
            Self::Let => "'let'".to_owned(),
            Self::Surface => "'surface'".to_owned(),
            Self::Range => "'range'".to_owned(),
            Self::Underscore => "'_'".to_owned(),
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
            Self::Plus => "'+'".to_owned(),
            Self::Minus => "'-'".to_owned(),
            Self::Star => "'*'".to_owned(),
            Self::Slash => "'/'".to_owned(),
            Self::Eof => "end of input".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    pub(super) kind: TokenKind,
    pub(super) span: ShaderDslSpan,
}

/// Tokenize `src` into a deterministic token stream terminated by [`TokenKind::Eof`].
pub(super) fn tokenize(src: &str) -> Result<Vec<Token>, ShaderDslError> {
    if src.len() > MAX_SHADER_DSL_BYTES {
        return Err(ShaderDslError::new(
            ShaderDslSpan::START,
            ShaderDslErrorKind::InputTooLarge {
                bytes: src.len(),
                max: MAX_SHADER_DSL_BYTES,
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

        if is_forbidden_control(b) {
            return Err(ShaderDslError::new(
                ShaderDslSpan::new(line, col),
                ShaderDslErrorKind::ControlCharacter { byte: b },
            ));
        }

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

        // Line comments: `// ...`
        if b == b'/' && bytes.get(pos + 1) == Some(&b'/') {
            pos += 2;
            col += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                let cb = bytes[pos];
                if is_forbidden_control(cb) {
                    return Err(ShaderDslError::new(
                        ShaderDslSpan::new(line, col),
                        ShaderDslErrorKind::ControlCharacter { byte: cb },
                    ));
                }
                pos += 1;
                if (cb & 0xC0) != 0x80 {
                    col += 1;
                }
            }
            continue;
        }

        let span = ShaderDslSpan::new(line, col);

        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
                col += 1;
            }
            let text = &src[start..pos];
            let kind = match text {
                "param" => TokenKind::Param,
                "tex" => TokenKind::Tex,
                "let" => TokenKind::Let,
                "surface" => TokenKind::Surface,
                "range" => TokenKind::Range,
                "_" => TokenKind::Underscore,
                _ => TokenKind::Ident(text.to_owned()),
            };
            tokens.push(Token { kind, span });
            continue;
        }

        // Numeric literal (int or float)
        if b.is_ascii_digit() {
            let (kind, next_pos, next_col) = lex_number(src, bytes, pos, col, span)?;
            pos = next_pos;
            col = next_col;
            tokens.push(Token { kind, span });
            continue;
        }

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
        return Err(ShaderDslError::new(
            span,
            ShaderDslErrorKind::UnexpectedChar { ch },
        ));
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: ShaderDslSpan::new(line, col),
    });
    Ok(tokens)
}

#[inline]
fn is_forbidden_control(b: u8) -> bool {
    (b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')) || b == 0x7F
}

fn lex_number(
    src: &str,
    bytes: &[u8],
    mut pos: usize,
    mut col: usize,
    span: ShaderDslSpan,
) -> Result<(TokenKind, usize, usize), ShaderDslError> {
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
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidLiteral {
                    detail: "missing exponent digits in float literal",
                },
            ));
        }
    }
    if bytes
        .get(pos)
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
    {
        return Err(ShaderDslError::new(
            span,
            ShaderDslErrorKind::InvalidLiteral {
                detail: "unexpected suffix on numeric literal",
            },
        ));
    }
    let lit = &src[start..pos];
    let kind = if is_float {
        let v: f32 = lit.parse().map_err(|_| {
            ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidLiteral {
                    detail: "malformed f32 literal",
                },
            )
        })?;
        if !v.is_finite() {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidLiteral {
                    detail: "non-finite f32 literal",
                },
            ));
        }
        TokenKind::Float(v)
    } else {
        let n: u64 = lit.parse().map_err(|_| {
            ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidLiteral {
                    detail: "integer literal overflow",
                },
            )
        })?;
        TokenKind::Int(n)
    };
    Ok((kind, pos, col))
}
