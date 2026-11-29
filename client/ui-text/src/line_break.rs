//! T1 Japanese kinsoku + simple word wrap (foundation §9.1). No Bidi.

/// Characters that must not start a line (行頭禁則).
pub fn is_line_start_kinsoku(c: char) -> bool {
    matches!(
        c,
        '、' | '。'
            | '）'
            | '」'
            | '』'
            | '］'
            | '】'
            | '〉'
            | '》'
            | '･'
            | '・'
            | 'ー'
            | 'ぁ'
            | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'っ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ッ'
            | 'ャ'
            | 'ュ'
            | 'ョ'
            | ','
            | '.'
            | ')'
            | ']'
            | '}'
            | '!'
            | '?'
            | ':'
            | ';'
            | '%'
    )
}

/// Characters that must not end a line (行末禁則).
pub fn is_line_end_kinsoku(c: char) -> bool {
    matches!(
        c,
        '（' | '「' | '『' | '［' | '【' | '〈' | '《' | '(' | '[' | '{' | '“' | '‘'
    )
}

/// Wrap `text` into lines that fit `max_width` using `char_width`.
///
/// Word-aware for ASCII runs; applies kinsoku so forbidden start/end chars move with the
/// previous/next cluster when possible. Does not allocate per-char strings beyond the result.
pub fn wrap_lines(
    text: &str,
    max_width: f32,
    mut char_width: impl FnMut(char) -> f32,
) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let max_width = max_width.max(1.0);
    let chars: Vec<char> = text.chars().collect();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut width = 0.0_f32;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            lines.push(chars[start..i].iter().collect());
            i += 1;
            start = i;
            width = 0.0;
            continue;
        }
        let w = char_width(ch);
        if width + w > max_width && i > start {
            let mut break_at = i;
            // Prefer break at last ASCII whitespace in the line.
            if let Some(rel) = chars[start..i]
                .iter()
                .rposition(|c| c.is_ascii_whitespace())
            {
                let cand = start + rel + 1;
                if cand > start && cand <= i {
                    break_at = cand;
                }
            }
            // Kinsoku: don't end line on 行末禁則; don't start next on 行頭禁則.
            while break_at > start + 1 && is_line_end_kinsoku(chars[break_at - 1]) {
                break_at -= 1;
            }
            while break_at < i && is_line_start_kinsoku(chars[break_at]) {
                break_at += 1;
            }
            if break_at <= start {
                break_at = i;
            }
            lines.push(chars[start..break_at].iter().collect());
            start = break_at;
            width = 0.0;
            i = break_at;
            continue;
        }
        width += w;
        i += 1;
    }
    if start < chars.len() {
        lines.push(chars[start..].iter().collect());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinsoku_sets() {
        assert!(is_line_start_kinsoku('。'));
        assert!(is_line_start_kinsoku(','));
        assert!(is_line_end_kinsoku('「'));
        assert!(!is_line_start_kinsoku('A'));
    }

    #[test]
    fn wraps_ascii_words() {
        let lines = wrap_lines("hello world foo", 6.0 * 0.6, |_| 0.6);
        assert!(lines.len() >= 2);
        assert!(lines[0].contains("hello") || lines[0].starts_with("hello"));
    }
}
