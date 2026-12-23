//! Multi-line UTF-8 safe code buffer with selection, caret navigation, and Undo/Redo (s-1061).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`), zero external crates.
//! - Every caret and selection anchor byte offset stays on a valid UTF-8 char boundary within
//!   `0..=self.text.len()` and never panics on multi-byte characters.
//! - Enforces `MAX_DSL_TEXT_BYTES` fail-closed: insertions or pastes exceeding the byte cap
//!   leave buffer text, caret, selection, and revision unchanged and return `false`.
//! - Tracks monotonic `revision` and dirty line indices so steady-state highlight caches can
//!   skip re-tokenization and heap allocation.
//!
//! Non-guarantees:
//! - Character-level networked CRDT or unbounded Undo history (capped at `MAX_UNDO_HISTORY`).

#![forbid(unsafe_code)]

use alchemy_shared_sim::MAX_DSL_TEXT_BYTES;

/// Maximum local Undo / Redo snapshots retained per buffer.
pub const MAX_UNDO_HISTORY: usize = 64;

/// Tab insertion width in spaces.
const TAB_SPACES: &str = "  ";

#[derive(Clone, Debug, PartialEq, Eq)]
struct UndoSnapshot {
    text: String,
    caret: usize,
    anchor: usize,
}

/// Dirty-line delta recorded since the last cache sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirtyLines {
    pub all: bool,
    pub lines: Vec<usize>,
}

/// UTF-8 safe multi-line editing buffer shared by Formula and Shader DSL editors (s-1061).
#[derive(Clone, Debug)]
pub struct CodeBuffer {
    text: String,
    line_starts: Vec<usize>,
    caret: usize,
    anchor: usize,
    revision: u64,
    dirty_all: bool,
    dirty_lines: Vec<usize>,
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
}

impl Default for CodeBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl CodeBuffer {
    /// Construct an empty buffer at revision `0`.
    pub fn new() -> Self {
        Self {
            text: String::new(),
            line_starts: vec![0],
            caret: 0,
            anchor: 0,
            revision: 0,
            dirty_all: true,
            dirty_lines: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len().max(1)
    }

    /// Borrow one logical line without its trailing `\n`.
    pub fn line_str(&self, line: usize) -> &str {
        let Some(&start) = self.line_starts.get(line) else {
            return "";
        };
        let end = match self.line_starts.get(line + 1) {
            Some(&next_start) => next_start.saturating_sub(1),
            None => self.text.len(),
        };
        let safe_end = end.min(self.text.len()).max(start);
        &self.text[start..safe_end]
    }

    /// Longest line length in Unicode scalar values (used for horizontal scroll bounds).
    pub fn max_line_chars(&self) -> usize {
        (0..self.line_count())
            .map(|idx| self.line_str(idx).chars().count())
            .max()
            .unwrap_or(0)
    }

    /// Current caret position as `(line, col)` (`0`-based line, `0`-based char column).
    pub fn caret_line_col(&self) -> (usize, usize) {
        self.byte_to_line_col(self.caret)
    }

    /// Active selection byte range `(start, end)` when `anchor != caret`.
    #[inline]
    pub fn selection_bytes(&self) -> Option<(usize, usize)> {
        if self.anchor == self.caret {
            None
        } else {
            Some((self.anchor.min(self.caret), self.anchor.max(self.caret)))
        }
    }

    /// Active selection as `((start_line, start_col), (end_line, end_col))` (`0`-based).
    pub fn selection_line_cols(&self) -> Option<((usize, usize), (usize, usize))> {
        let (start, end) = self.selection_bytes()?;
        Some((self.byte_to_line_col(start), self.byte_to_line_col(end)))
    }

    /// Borrow the currently selected UTF-8 slice, if any.
    #[cfg(test)]
    pub fn selected_text(&self) -> Option<&str> {
        let (start, end) = self.selection_bytes()?;
        Some(&self.text[start..end])
    }

    /// Convert a valid byte offset into `(line, char_col)` (`0`-based).
    pub fn byte_to_line_col(&self, byte_idx: usize) -> (usize, usize) {
        let clamped = clamp_char_boundary(&self.text, byte_idx);
        let line = match self.line_starts.binary_search(&clamped) {
            Ok(idx) => idx,
            Err(next) => next.saturating_sub(1),
        };
        let line_start = self.line_starts.get(line).copied().unwrap_or(0);
        let col = self.text[line_start..clamped].chars().count();
        (line, col)
    }

    /// Convert `(line, char_col)` (`0`-based) into a valid UTF-8 byte offset (clamped safely).
    pub fn line_col_to_byte(&self, line: usize, col: usize) -> usize {
        let clamped_line = line.min(self.line_count().saturating_sub(1));
        let start = self.line_starts.get(clamped_line).copied().unwrap_or(0);
        let slice = self.line_str(clamped_line);
        let rel = slice
            .char_indices()
            .nth(col)
            .map(|(byte_off, _)| byte_off)
            .unwrap_or(slice.len());
        start + rel
    }

    /// Consume recorded dirty-line flags for incremental highlight cache sync.
    pub(crate) fn take_dirty_lines(&mut self) -> DirtyLines {
        let out = DirtyLines {
            all: self.dirty_all,
            lines: std::mem::take(&mut self.dirty_lines),
        };
        self.dirty_all = false;
        out
    }

    /// Reset buffer content from an authoritative snapshot (clears Undo/Redo history).
    pub fn reset_from_snapshot(&mut self, raw: &str) {
        let normalized = sanitize_line_endings(raw, false, true).unwrap_or_default();
        self.undo_stack.clear();
        self.redo_stack.clear();
        if self.text == normalized {
            self.caret = clamp_char_boundary(&self.text, self.caret);
            self.anchor = self.caret;
            return;
        }
        self.text = normalized;
        self.rebuild_line_starts();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.bump_revision_all();
    }

    /// Replace the entire buffer (recording Undo; fail-closed on control chars or byte cap).
    #[cfg(test)]
    pub fn set_text(&mut self, raw: &str) -> bool {
        let Some(normalized) = sanitize_line_endings(raw, true, false) else {
            return false;
        };
        if normalized.len() > MAX_DSL_TEXT_BYTES {
            return false;
        }
        if self.text == normalized {
            self.caret = self.text.len();
            self.anchor = self.caret;
            return true;
        }
        self.push_undo();
        self.text = normalized;
        self.rebuild_line_starts();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.bump_revision_all();
        true
    }

    /// Insert typed UTF-8 text at the caret (replacing selection if active).
    ///
    /// Fail-closed: returns `false` without mutating state if the resulting byte length
    /// would exceed `MAX_DSL_TEXT_BYTES` or if no insertable characters remain.
    pub fn insert_text(&mut self, raw: &str) -> bool {
        let Some(clean) = sanitize_line_endings(raw, false, false) else {
            return false;
        };
        if clean.is_empty() {
            return false;
        }
        self.replace_selection_with(&clean)
    }

    /// Paste clipboard text at the caret (normalizes CRLF/CR, enforces `MAX_DSL_TEXT_BYTES` fail-closed).
    #[inline]
    pub fn paste(&mut self, raw: &str) -> bool {
        self.insert_text(raw)
    }
    /// Insert a newline at the caret (replacing selection if active).
    #[inline]
    pub fn insert_newline(&mut self) -> bool {
        self.replace_selection_with("\n")
    }
    /// Insert soft-tab spaces at the caret (replacing selection if active).
    #[inline]
    pub fn insert_tab(&mut self) -> bool {
        self.replace_selection_with(TAB_SPACES)
    }
    /// Delete active selection or the single Unicode scalar immediately before the caret.
    #[inline]
    pub fn backspace(&mut self) -> bool {
        self.delete_step(false)
    }
    /// Delete active selection or the single Unicode scalar immediately after the caret.
    #[inline]
    pub fn delete(&mut self) -> bool {
        self.delete_step(true)
    }

    fn delete_step(&mut self, forward: bool) -> bool {
        if let Some((start, end)) = self.selection_bytes() {
            return self.apply_byte_replace(start, end, "");
        }
        let (start, end) = if forward {
            if self.caret >= self.text.len() {
                return false;
            }
            (self.caret, next_char_boundary(&self.text, self.caret))
        } else {
            if self.caret == 0 {
                return false;
            }
            (prev_char_boundary(&self.text, self.caret), self.caret)
        };
        self.apply_byte_replace(start, end, "")
    }

    /// Move caret one character left (or collapse selection to its start when `!extend`).
    #[inline]
    pub fn move_left(&mut self, extend: bool) {
        self.move_horizontal(false, extend);
    }
    /// Move caret one character right (or collapse selection to its end when `!extend`).
    #[inline]
    pub fn move_right(&mut self, extend: bool) {
        self.move_horizontal(true, extend);
    }

    fn move_horizontal(&mut self, forward: bool, extend: bool) {
        if !extend {
            if let Some((start, end)) = self.selection_bytes() {
                self.caret = if forward { end } else { start };
                self.anchor = self.caret;
                return;
            }
        }
        self.caret = if forward {
            next_char_boundary(&self.text, self.caret)
        } else {
            prev_char_boundary(&self.text, self.caret)
        };
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Move caret vertically by `delta_lines` (negative = up, positive = down).
    pub fn move_vertical(&mut self, delta_lines: isize, extend: bool) {
        let (line, col) = self.caret_line_col();
        let max_line = self.line_count().saturating_sub(1);
        let target_line = if delta_lines < 0 {
            line.saturating_sub(delta_lines.unsigned_abs())
        } else {
            line.saturating_add(delta_lines as usize).min(max_line)
        };
        self.set_caret_line_col(target_line, col, extend);
    }

    /// Move caret to start of current line (`Home`).
    pub fn move_line_start(&mut self, extend: bool) {
        let (line, _) = self.caret_line_col();
        self.set_caret_line_col(line, 0, extend);
    }

    /// Move caret to end of current line (`End`).
    pub fn move_line_end(&mut self, extend: bool) {
        let (line, _) = self.caret_line_col();
        let col = self.line_str(line).chars().count();
        self.set_caret_line_col(line, col, extend);
    }

    /// Select the entire buffer (`Ctrl+A`).
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Place caret at `0`-based `(line, col)` clamped to valid buffer bounds.
    pub fn set_caret_line_col(&mut self, line: usize, col: usize, extend: bool) {
        self.caret = self.line_col_to_byte(line, col);
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Undo the most recent local buffer mutation.
    pub fn undo(&mut self) -> bool {
        self.apply_history_step(true)
    }

    /// Redo the most recently undone local buffer mutation.
    pub fn redo(&mut self) -> bool {
        self.apply_history_step(false)
    }

    fn apply_history_step(&mut self, is_undo: bool) -> bool {
        let (src, dst) = if is_undo {
            (&mut self.undo_stack, &mut self.redo_stack)
        } else {
            (&mut self.redo_stack, &mut self.undo_stack)
        };
        let Some(target) = src.pop() else {
            return false;
        };
        dst.push(UndoSnapshot {
            text: std::mem::take(&mut self.text),
            caret: self.caret,
            anchor: self.anchor,
        });
        if dst.len() > MAX_UNDO_HISTORY {
            dst.remove(0);
        }
        self.text = target.text;
        self.rebuild_line_starts();
        self.caret = clamp_char_boundary(&self.text, target.caret);
        self.anchor = clamp_char_boundary(&self.text, target.anchor);
        self.bump_revision_all();
        true
    }

    fn replace_selection_with(&mut self, replacement: &str) -> bool {
        let (start, end) = self.selection_bytes().unwrap_or((self.caret, self.caret));
        self.apply_byte_replace(start, end, replacement)
    }

    fn apply_byte_replace(&mut self, start: usize, end: usize, replacement: &str) -> bool {
        if start > end || end > self.text.len() {
            return false;
        }
        let removed_bytes = end.saturating_sub(start);
        let next_len = self
            .text
            .len()
            .saturating_sub(removed_bytes)
            .saturating_add(replacement.len());
        if next_len > MAX_DSL_TEXT_BYTES {
            return false;
        }
        let touches_newline = self.text[start..end].contains('\n') || replacement.contains('\n');
        let edit_line = self.byte_to_line_col(start).0;

        self.push_undo();
        self.text.replace_range(start..end, replacement);
        self.caret = start + replacement.len();
        self.anchor = self.caret;
        self.rebuild_line_starts();
        if touches_newline {
            self.bump_revision_all();
        } else {
            self.bump_revision_line(edit_line);
        }
        true
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(UndoSnapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        });
        if self.undo_stack.len() > MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn rebuild_line_starts(&mut self) {
        self.line_starts.clear();
        self.line_starts.push(0);
        for (idx, b) in self.text.bytes().enumerate() {
            if b == b'\n' {
                self.line_starts.push(idx + 1);
            }
        }
    }

    fn bump_revision_all(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.dirty_all = true;
        self.dirty_lines.clear();
    }

    fn bump_revision_line(&mut self, line: usize) {
        self.revision = self.revision.wrapping_add(1);
        if !self.dirty_all && !self.dirty_lines.contains(&line) {
            self.dirty_lines.push(line);
        }
    }
}

/// Normalize CRLF/CR to LF. When `reject_control` is true, fail-closed on disallowed control chars;
/// when `clamp_on_cap` is true, stop at the byte cap instead of returning `None`.
fn sanitize_line_endings(raw: &str, reject_control: bool, clamp_on_cap: bool) -> Option<String> {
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
fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut clamped = idx.min(s.len());
    while clamped > 0 && !s.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}

#[inline]
fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let clamped = clamp_char_boundary(s, idx);
    s[..clamped]
        .char_indices()
        .next_back()
        .map(|(byte_off, _)| byte_off)
        .unwrap_or(0)
}

#[inline]
fn next_char_boundary(s: &str, idx: usize) -> usize {
    let clamped = clamp_char_boundary(s, idx);
    let Some(ch) = s[clamped..].chars().next() else {
        return s.len();
    };
    clamped + ch.len_utf8()
}
