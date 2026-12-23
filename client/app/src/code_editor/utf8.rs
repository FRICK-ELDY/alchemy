//! UTF-8 character-boundary helpers and line-ending sanitization for `code_editor`.
//!
//! Guarantees: every boundary helper returns an index where `str::is_char_boundary` holds, and
//! `sanitize_line_endings` normalizes CRLF/CR to LF while enforcing `MAX_DSL_TEXT_BYTES`.
//! Non-guarantees: grapheme-cluster segmentation beyond Unicode scalar values (`char`).

use alchemy_shared_sim::MAX_DSL_TEXT_BYTES;

/// Normalize CRLF/CR to LF. When `reject_control` is true, fail-closed on disallowed control chars;
/// when `clamp_on_cap` is true, stop at the byte cap instead of returning `None`.
pub(super) fn sanitize_line_endings(
    raw: &str,
    reject_control: bool,
    clamp_on_cap: bool,
) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(MAX_DSL_TEXT_BYTES));
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        let norm = if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            '\n'
        } else {
            ch
        };
        if norm.is_control() && !matches!(norm, '\n' | '\t') {
            if reject_control {
                return None;
            }
            continue;
        }
        if out.len() + norm.len_utf8() > MAX_DSL_TEXT_BYTES {
            if clamp_on_cap {
                break;
            }
            return None;
        }
        out.push(norm);
    }
    Some(out)
}

#[inline]
pub(super) fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut clamped = idx.min(s.len());
    while clamped > 0 && !s.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}

#[inline]
pub(super) fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let clamped = clamp_char_boundary(s, idx);
    s[..clamped]
        .char_indices()
        .next_back()
        .map(|(byte_off, _)| byte_off)
        .unwrap_or(0)
}

#[inline]
pub(super) fn next_char_boundary(s: &str, idx: usize) -> usize {
    let clamped = clamp_char_boundary(s, idx);
    let Some(ch) = s[clamped..].chars().next() else {
        return s.len();
    };
    clamped + ch.len_utf8()
}
