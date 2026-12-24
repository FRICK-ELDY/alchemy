//! Deterministic lightweight syntax highlighter and dirty-line/revision cache (s-1061).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`), zero external crates.
//! - Supports `CodeLanguage::Formula` and `CodeLanguage::Shader` with deterministic tokenization
//!   for keywords, types, function/node names, numbers, string literals, comments, and operators.
//! - Steady-state frames where `(buffer.revision(), language)` are unchanged skip re-tokenization
//!   and allocate zero heap memory (`sync` returns `false`).
//! - Single-line edits without newline or block-comment delimiter changes re-tokenize only the
//!   dirty lines, preserving cached `Arc<str>` spans for untouched lines.
//!
//! Non-guarantees:
//! - Semantic type checking or external LSP highlighting.

#![forbid(unsafe_code)]

use std::sync::Arc;

use super::buffer::CodeBuffer;
use crate::spatial_lens::glass::{GlassColor, ACCENT, MUTED, TEXT};

/// Target DSL grammar selected for syntax highlighting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CodeLanguage {
    #[default]
    Formula,
    /// Shared Shader DSL mode (s-1051).
    Shader,
}

/// Token classification produced by the deterministic tokenizer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Keyword,
    Type,
    FunctionOrNode,
    Number,
    StringLit,
    Comment,
    Operator,
    Punctuation,
    Identifier,
    Plain,
}

/// One highlighted token span within a single logical line (`0`-based char columns).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start_col: usize,
    pub end_col: usize,
    pub kind: TokenKind,
    pub text: Arc<str>,
}

/// Pre-formatted gutter label and highlighted spans cached per logical line.
#[derive(Clone, Debug)]
pub struct CachedHighlightLine {
    pub gutter_label: Arc<str>,
    pub spans: Vec<HighlightSpan>,
    pub char_len: usize,
    /// True if a `/* ... */` block comment remains open at the end of this line.
    pub ends_in_block_comment: bool,
}

/// Versioned + dirty-line syntax highlight cache (zero alloc on steady frames).
#[derive(Clone, Debug, Default)]
pub struct HighlightCache {
    cached_revision: Option<u64>,
    cached_language: CodeLanguage,
    lines: Vec<CachedHighlightLine>,
    max_line_chars: usize,
    rebuild_count: u64,
    tokenized_lines_total: u64,
}

impl HighlightCache {
    /// Synchronize cached tokens with `buffer` and `language`.
    ///
    /// Returns `true` if any line was tokenized, or `false` when the cache was already up to date
    /// (steady-state zero-allocation fast path).
    pub fn sync(&mut self, buffer: &mut CodeBuffer, language: CodeLanguage) -> bool {
        let rev = buffer.revision();
        if self.cached_revision == Some(rev) && self.cached_language == language {
            return false;
        }
        let dirty = buffer.take_dirty_lines();
        let line_count = buffer.line_count();
        let incremental_possible = !dirty.all
            && self.cached_revision.is_some()
            && self.cached_language == language
            && self.lines.len() == line_count
            && !dirty.lines.is_empty();

        if incremental_possible {
            let mut needs_tail_rescan_from: Option<usize> = None;
            let mut sorted = dirty.lines;
            sorted.sort_unstable();
            sorted.dedup();
            for line_idx in sorted {
                if line_idx >= line_count {
                    continue;
                }
                let in_block = line_idx
                    .checked_sub(1)
                    .and_then(|prev| self.lines.get(prev))
                    .is_some_and(|l| l.ends_in_block_comment);
                let prev_ends = self
                    .lines
                    .get(line_idx)
                    .is_some_and(|l| l.ends_in_block_comment);
                let cached =
                    build_cached_line(line_idx, buffer.line_str(line_idx), language, in_block);
                let new_ends = cached.ends_in_block_comment;
                self.lines[line_idx] = cached;
                self.tokenized_lines_total = self.tokenized_lines_total.saturating_add(1);
                if new_ends != prev_ends {
                    needs_tail_rescan_from = Some(match needs_tail_rescan_from {
                        Some(cur) => cur.min(line_idx + 1),
                        None => line_idx + 1,
                    });
                }
            }
            if let Some(start_from) = needs_tail_rescan_from {
                let mut in_block = start_from
                    .checked_sub(1)
                    .and_then(|prev| self.lines.get(prev))
                    .is_some_and(|l| l.ends_in_block_comment);
                for line_idx in start_from..line_count {
                    let prev_ends = self.lines[line_idx].ends_in_block_comment;
                    let cached =
                        build_cached_line(line_idx, buffer.line_str(line_idx), language, in_block);
                    in_block = cached.ends_in_block_comment;
                    self.lines[line_idx] = cached;
                    self.tokenized_lines_total = self.tokenized_lines_total.saturating_add(1);
                    if in_block == prev_ends {
                        break;
                    }
                }
            }
        } else {
            self.lines.clear();
            self.lines.reserve(line_count);
            let mut in_block = false;
            for line_idx in 0..line_count {
                let cached =
                    build_cached_line(line_idx, buffer.line_str(line_idx), language, in_block);
                in_block = cached.ends_in_block_comment;
                self.lines.push(cached);
                self.tokenized_lines_total = self.tokenized_lines_total.saturating_add(1);
            }
        }

        self.max_line_chars = self.lines.iter().map(|l| l.char_len).max().unwrap_or(0);
        self.cached_revision = Some(rev);
        self.cached_language = language;
        self.rebuild_count = self.rebuild_count.saturating_add(1);
        true
    }

    #[inline]
    pub fn max_line_chars(&self) -> usize {
        self.max_line_chars
    }

    #[inline]
    pub fn lines(&self) -> &[CachedHighlightLine] {
        &self.lines
    }

    #[cfg(test)]
    #[inline]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    #[inline]
    #[cfg(test)]
    pub fn tokenized_lines_total(&self) -> u64 {
        self.tokenized_lines_total
    }
}

/// Color palette for syntax tokens (high-contrast dark glass theme).
pub fn token_color(kind: TokenKind) -> GlassColor {
    match kind {
        TokenKind::Keyword => ACCENT,
        TokenKind::Type => GlassColor::new(0.49, 0.76, 0.98, 1.0),
        TokenKind::FunctionOrNode => GlassColor::new(0.96, 0.82, 0.45, 1.0),
        TokenKind::Number => GlassColor::new(0.96, 0.65, 0.42, 1.0),
        TokenKind::StringLit => GlassColor::new(0.55, 0.88, 0.58, 1.0),
        TokenKind::Comment => MUTED,
        TokenKind::Operator => GlassColor::new(0.84, 0.72, 0.98, 1.0),
        TokenKind::Punctuation => GlassColor::new(0.72, 0.76, 0.82, 1.0),
        TokenKind::Identifier | TokenKind::Plain => TEXT,
    }
}

fn build_cached_line(
    line_idx: usize,
    line: &str,
    language: CodeLanguage,
    in_block_comment: bool,
) -> CachedHighlightLine {
    let (spans, ends_in_block_comment) = tokenize_line(line, language, in_block_comment);
    let char_len = line.chars().count();
    let gutter_label = Arc::<str>::from(format!("{:>3}", line_idx + 1));
    CachedHighlightLine {
        gutter_label,
        spans,
        char_len,
        ends_in_block_comment,
    }
}

/// Deterministically tokenize one logical line without trailing `\n`.
pub fn tokenize_line(
    line: &str,
    language: CodeLanguage,
    mut in_block_comment: bool,
) -> (Vec<HighlightSpan>, bool) {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let total = chars.len();
    let mut spans = Vec::new();
    let mut i = 0usize;

    while i < total {
        if in_block_comment {
            let start_col = i;
            let start_byte = chars[i].0;
            while i < total {
                if chars[i].1 == '*' && i + 1 < total && chars[i + 1].1 == '/' {
                    i += 2;
                    in_block_comment = false;
                    break;
                }
                i += 1;
            }
            let end_byte = if i < total { chars[i].0 } else { line.len() };
            push_span(
                &mut spans,
                start_col,
                i,
                TokenKind::Comment,
                &line[start_byte..end_byte],
            );
            continue;
        }

        let (start_byte, ch) = chars[i];
        if ch.is_whitespace() {
            let start_col = i;
            while i < total && chars[i].1.is_whitespace() {
                i += 1;
            }
            let end_byte = if i < total { chars[i].0 } else { line.len() };
            push_span(
                &mut spans,
                start_col,
                i,
                TokenKind::Plain,
                &line[start_byte..end_byte],
            );
            continue;
        }

        // Line comment `// ...`
        if ch == '/' && i + 1 < total && chars[i + 1].1 == '/' {
            push_span(
                &mut spans,
                i,
                total,
                TokenKind::Comment,
                &line[start_byte..],
            );
            break;
        }

        // Block comment `/* ... */`
        if ch == '/' && i + 1 < total && chars[i + 1].1 == '*' {
            let start_col = i;
            i += 2;
            in_block_comment = true;
            while i < total {
                if chars[i].1 == '*' && i + 1 < total && chars[i + 1].1 == '/' {
                    i += 2;
                    in_block_comment = false;
                    break;
                }
                i += 1;
            }
            let end_byte = if i < total { chars[i].0 } else { line.len() };
            push_span(
                &mut spans,
                start_col,
                i,
                TokenKind::Comment,
                &line[start_byte..end_byte],
            );
            continue;
        }

        // String literal `"..."`
        if ch == '"' {
            let start_col = i;
            i += 1;
            while i < total {
                let c = chars[i].1;
                if c == '\\' && i + 1 < total {
                    i += 2;
                    continue;
                }
                i += 1;
                if c == '"' {
                    break;
                }
            }
            let end_byte = if i < total { chars[i].0 } else { line.len() };
            push_span(
                &mut spans,
                start_col,
                i,
                TokenKind::StringLit,
                &line[start_byte..end_byte],
            );
            continue;
        }

        // Numeric literal
        if ch.is_ascii_digit() {
            let start_col = i;
            while i < total
                && (chars[i].1.is_ascii_digit()
                    || chars[i].1 == '.'
                    || chars[i].1 == '_'
                    || chars[i].1 == 'e'
                    || chars[i].1 == 'E')
            {
                i += 1;
            }
            let end_byte = if i < total { chars[i].0 } else { line.len() };
            push_span(
                &mut spans,
                start_col,
                i,
                TokenKind::Number,
                &line[start_byte..end_byte],
            );
            continue;
        }

        // Identifier / keyword / type / function-or-node
        if ch.is_alphabetic() || ch == '_' {
            let start_col = i;
            while i < total && (chars[i].1.is_alphanumeric() || chars[i].1 == '_') {
                i += 1;
            }
            let end_byte = if i < total { chars[i].0 } else { line.len() };
            let ident = &line[start_byte..end_byte];
            let followed_by_paren = next_non_ws_char(&chars, i) == Some('(');
            let kind = classify_identifier(ident, language, followed_by_paren);
            push_span(&mut spans, start_col, i, kind, ident);
            continue;
        }

        // Operator or punctuation
        let start_col = i;
        i += 1;
        let end_byte = if i < total { chars[i].0 } else { line.len() };
        let kind = if matches!(
            ch,
            '+' | '-' | '*' | '/' | '%' | '=' | '!' | '<' | '>' | '&' | '|' | '^' | '~'
        ) {
            TokenKind::Operator
        } else {
            TokenKind::Punctuation
        };
        push_span(&mut spans, start_col, i, kind, &line[start_byte..end_byte]);
    }

    (spans, in_block_comment)
}

fn push_span(
    spans: &mut Vec<HighlightSpan>,
    start_col: usize,
    end_col: usize,
    kind: TokenKind,
    text: &str,
) {
    if text.is_empty() {
        return;
    }
    spans.push(HighlightSpan {
        start_col,
        end_col,
        kind,
        text: Arc::<str>::from(text),
    });
}

fn next_non_ws_char(chars: &[(usize, char)], mut idx: usize) -> Option<char> {
    while idx < chars.len() {
        if !chars[idx].1.is_whitespace() {
            return Some(chars[idx].1);
        }
        idx += 1;
    }
    None
}

const FORMULA_KEYWORDS: &[&str] = &[
    "var", "let", "const", "on", "if", "else", "then", "seq", "sequence", "delay", "display",
    "drive", "set", "read", "true", "false", "in", "out",
];
const FORMULA_TYPES: &[&str] = &[
    "f32",
    "i32",
    "u32",
    "bool",
    "vec2",
    "vec3",
    "vec4",
    "quat",
    "entity",
    "component",
];
const FORMULA_BUILTINS: &[&str] = &[
    "sin",
    "cos",
    "tan",
    "abs",
    "sqrt",
    "min",
    "max",
    "clamp",
    "lerp",
    "dot",
    "cross",
    "normalize",
    "length",
    "ElapsedTime",
    "DeltaTime",
    "StateVar",
    "Display",
    "If",
    "Sequence",
    "Delay",
];
const SHADER_KEYWORDS_WS: &str = "param tex let surface range comp albedo emission alpha normal";
const SHADER_TYPES_WS: &str = "float vec2 vec3 vec4 color";
const SHADER_BUILTINS_WS: &str = "uv0 world_normal view_dir world_pos sample_tex2d \
    toon_ramp rim_light matcap pbr_lighting lerp clamp smoothstep step saturate one_minus \
    abs sin cos pow sqrt min max fract floor ceil dot cross normalize length reflect";

fn classify_shader_identifier(ident: &str, followed_by_paren: bool) -> TokenKind {
    if SHADER_KEYWORDS_WS
        .split_ascii_whitespace()
        .any(|w| w == ident)
    {
        TokenKind::Keyword
    } else if SHADER_TYPES_WS.split_ascii_whitespace().any(|w| w == ident) {
        TokenKind::Type
    } else if followed_by_paren
        || SHADER_BUILTINS_WS
            .split_ascii_whitespace()
            .any(|w| w == ident)
    {
        TokenKind::FunctionOrNode
    } else {
        TokenKind::Identifier
    }
}

fn classify_identifier(ident: &str, language: CodeLanguage, followed_by_paren: bool) -> TokenKind {
    if language == CodeLanguage::Shader {
        return classify_shader_identifier(ident, followed_by_paren);
    }
    if FORMULA_KEYWORDS.contains(&ident) {
        TokenKind::Keyword
    } else if FORMULA_TYPES.contains(&ident) {
        TokenKind::Type
    } else if followed_by_paren || FORMULA_BUILTINS.contains(&ident) {
        TokenKind::FunctionOrNode
    } else {
        TokenKind::Identifier
    }
}
