//! Zero-dependency, budget-bounded Pure Rust JSON parser for material metadata import (s-1053).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external dependencies.
//! - Rejects payloads larger than [`ImportBudget::max_json_bytes`] before scanning.
//! - Enforces [`ImportBudget::max_json_depth`] to prevent stack overflow on adversarial nesting.
//! - Produces deterministic [`BTreeMap`]-backed objects.
//!
//! # Non-guarantees
//! - Non-standard JSON extensions (comments, trailing commas, `NaN`/`Infinity` bare literals).

use std::collections::BTreeMap;

use super::contract::{ImportBudget, LilToonImportError, LilToonImportValue};

/// Minimal JSON DOM used internally by the Pure Rust material import mappers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub(crate) fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(arr) => Some(arr),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub(crate) fn as_f32(&self) -> Option<f32> {
        match self {
            Self::Number(n) => Some(*n as f32),
            _ => None,
        }
    }

    pub(crate) fn as_usize(&self) -> Option<usize> {
        match self {
            Self::Number(n) if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 => {
                if *n <= usize::MAX as f64 {
                    Some(*n as usize)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub(crate) fn to_import_value(&self) -> LilToonImportValue {
        match self {
            Self::Null => LilToonImportValue::Null,
            Self::Bool(b) => LilToonImportValue::Bool(*b),
            Self::Number(n) => {
                if n.is_finite()
                    && n.fract() == 0.0
                    && n.abs() <= 9_007_199_254_740_991.0
                    && (*n as i64) as f64 == *n
                {
                    LilToonImportValue::Int(*n as i64)
                } else {
                    LilToonImportValue::Float(*n as f32)
                }
            }
            Self::String(s) => LilToonImportValue::Text(s.clone()),
            Self::Array(items) => match items.len() {
                3 => {
                    if let (Some(a), Some(b), Some(c)) =
                        (items[0].as_f32(), items[1].as_f32(), items[2].as_f32())
                    {
                        LilToonImportValue::Vec3([a, b, c])
                    } else {
                        LilToonImportValue::Null
                    }
                }
                4 => {
                    if let (Some(a), Some(b), Some(c), Some(d)) = (
                        items[0].as_f32(),
                        items[1].as_f32(),
                        items[2].as_f32(),
                        items[3].as_f32(),
                    ) {
                        LilToonImportValue::Vec4([a, b, c, d])
                    } else {
                        LilToonImportValue::Null
                    }
                }
                _ => LilToonImportValue::Null,
            },
            Self::Object(map) => {
                // Support Unity/glTF texture info objects like `{"index": 2}` or `{"name": "albedo.png"}`.
                if let Some(idx) = map.get("index").and_then(JsonValue::as_usize) {
                    LilToonImportValue::TextureIndex(idx)
                } else if let Some(name) = map
                    .get("name")
                    .or_else(|| map.get("uri"))
                    .or_else(|| map.get("path"))
                    .and_then(JsonValue::as_str)
                {
                    LilToonImportValue::Text(name.to_string())
                } else {
                    LilToonImportValue::Null
                }
            }
        }
    }
}

/// Parse a JSON document enforcing byte-size and nesting-depth caps.
pub(crate) fn parse_json_bounded(
    input: &str,
    budget: &ImportBudget,
) -> Result<JsonValue, LilToonImportError> {
    if input.len() > budget.max_json_bytes {
        return Err(LilToonImportError::InputTooLarge {
            bytes: input.len(),
            max_bytes: budget.max_json_bytes,
        });
    }
    let mut parser = Parser {
        bytes: input.as_bytes(),
        pos: 0,
        max_depth: budget.max_json_depth,
    };
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(LilToonImportError::InvalidJson {
            offset: parser.pos,
            message: "trailing characters after JSON root".to_string(),
        });
    }
    Ok(val)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    max_depth: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn err(&self, msg: impl Into<String>) -> LilToonImportError {
        LilToonImportError::InvalidJson {
            offset: self.pos,
            message: msg.into(),
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, LilToonImportError> {
        if depth > self.max_depth {
            return Err(LilToonImportError::NestingTooDeep {
                max_depth: self.max_depth,
            });
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.parse_literal(b"true", JsonValue::Bool(true)),
            Some(b'f') => self.parse_literal(b"false", JsonValue::Bool(false)),
            Some(b'n') => self.parse_literal(b"null", JsonValue::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(_) => Err(self.err("unexpected token")),
            None => Err(self.err("unexpected end of JSON")),
        }
    }

    fn parse_literal(
        &mut self,
        lit: &[u8],
        value: JsonValue,
    ) -> Result<JsonValue, LilToonImportError> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(value)
        } else {
            Err(self.err("invalid literal"))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, LilToonImportError> {
        if depth > self.max_depth {
            return Err(LilToonImportError::NestingTooDeep {
                max_depth: self.max_depth,
            });
        }
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("expected string key in object"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("expected ':' after object key"));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => return Err(self.err("expected ',' or '}' in object")),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, LilToonImportError> {
        if depth > self.max_depth {
            return Err(LilToonImportError::NestingTooDeep {
                max_depth: self.max_depth,
            });
        }
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let val = self.parse_value(depth)?;
            items.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, LilToonImportError> {
        self.pos += 1; // '"'
        let mut out = String::new();
        let mut chunk_start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                if let Ok(s) = std::str::from_utf8(&self.bytes[chunk_start..self.pos]) {
                    out.push_str(s);
                } else {
                    return Err(self.err("invalid UTF-8 in string"));
                }
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(self.err("unescaped control character in string"));
            }
            if b == b'\\' {
                if let Ok(s) = std::str::from_utf8(&self.bytes[chunk_start..self.pos]) {
                    out.push_str(s);
                } else {
                    return Err(self.err("invalid UTF-8 in string"));
                }
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| self.err("unterminated escape sequence"))?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err(self.err("unpaired UTF-16 high surrogate"));
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(self.err("invalid UTF-16 low surrogate"));
                            }
                            let combined =
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(combined)
                                .ok_or_else(|| self.err("invalid unicode scalar"))?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| self.err("invalid unicode scalar"))?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(self.err("invalid escape character")),
                }
                chunk_start = self.pos;
            } else {
                self.pos += 1;
            }
        }
        Err(self.err("unterminated string"))
    }

    fn parse_hex4(&mut self) -> Result<u16, LilToonImportError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.err("truncated \\uXXXX escape"))?;
        let s = std::str::from_utf8(slice).map_err(|_| self.err("invalid \\uXXXX UTF-8"))?;
        let val = u16::from_str_radix(s, 16).map_err(|_| self.err("invalid \\uXXXX hex"))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<JsonValue, LilToonImportError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err("invalid number")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("expected digit after decimal point"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("expected digit in exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.err("invalid number UTF-8"))?;
        let n = s
            .parse::<f64>()
            .map_err(|_| self.err("failed to parse number"))?;
        Ok(JsonValue::Number(n))
    }
}
