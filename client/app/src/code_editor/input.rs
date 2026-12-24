//! Device-agnostic code editor state, viewport scrolling, diagnostic jump, and key routing (s-1061).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`), zero external crates.
//! - Shared across Desktop and OpenXR surfaces: key navigation, selection, Undo/Redo,
//!   clipboard paste, vertical/horizontal scroll, pointer UV hit-to-caret, and diagnostic jump.
//! - Enforces `read_only` fail-closed on every mutating operation while keeping read-only
//!   scrolling and diagnostic inspection safe.
//!
//! Non-guarantees:
//! - OS clipboard polling (caller passes pasted UTF-8 string into `on_paste`).
//! - Networked Apply or transport dispatch (handled by `spatial_lens::formula_text`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use super::buffer::CodeBuffer;
use super::completion::CompletionPopupState;
use super::highlight::{CodeLanguage, HighlightCache};

/// Maximum diagnostic rows cached for zero-allocation steady-state rendering.
pub const MAX_VISIBLE_DIAGNOSTICS: usize = 6;

/// Default code editor line height and monospace-approximated advance metrics (px).
pub const DEFAULT_LINE_HEIGHT_PX: f32 = 16.0;
pub const DEFAULT_CHAR_WIDTH_PX: f32 = 7.2;
pub const DEFAULT_GUTTER_WIDTH_PX: f32 = 34.0;
pub const DEFAULT_BOX_PAD_PX: f32 = 4.0;

/// Structured diagnostic row bound to a 1-based `(line, column)` (`0` = unbound).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeDiagnostic {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl CodeDiagnostic {
    pub fn format_display(&self) -> String {
        if self.line > 0 {
            format!("L{}:C{} {}", self.line, self.column.max(1), self.message)
        } else {
            self.message.clone()
        }
    }
}

/// Device-agnostic keyboard keys handled by [`CodeEditorState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeEditorKey {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Enter,
    Tab,
    Escape,
    SelectAll,
    Undo,
    Redo,
    TriggerCompletion,
}

/// Modifier state accompanying a [`CodeEditorKey`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodeEditorModifiers {
    pub shift: bool,
    pub ctrl: bool,
}

/// Scrollable viewport metrics for the code editor canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodeEditorViewport {
    pub scroll_line: usize,
    pub scroll_col: usize,
    pub visible_lines: usize,
    pub visible_cols: usize,
    pub line_height_px: f32,
    pub char_width_px: f32,
    pub gutter_width_px: f32,
}

impl Default for CodeEditorViewport {
    fn default() -> Self {
        Self {
            scroll_line: 0,
            scroll_col: 0,
            visible_lines: 10,
            visible_cols: 42,
            line_height_px: DEFAULT_LINE_HEIGHT_PX,
            char_width_px: DEFAULT_CHAR_WIDTH_PX,
            gutter_width_px: DEFAULT_GUTTER_WIDTH_PX,
        }
    }
}

impl CodeEditorViewport {
    /// Scroll vertically by `delta_lines` (negative = up, positive = down), clamped safely.
    pub fn scroll_vertical(&mut self, delta_lines: isize, total_lines: usize) {
        let max_scroll = total_lines.saturating_sub(self.visible_lines.max(1));
        if delta_lines < 0 {
            self.scroll_line = self.scroll_line.saturating_sub(delta_lines.unsigned_abs());
        } else {
            self.scroll_line = self
                .scroll_line
                .saturating_add(delta_lines as usize)
                .min(max_scroll);
        }
    }

    /// Scroll horizontally by `delta_cols` (negative = left, positive = right), clamped safely.
    pub fn scroll_horizontal(&mut self, delta_cols: isize, max_line_chars: usize) {
        let max_scroll = max_line_chars.saturating_sub(self.visible_cols.max(1));
        if delta_cols < 0 {
            self.scroll_col = self.scroll_col.saturating_sub(delta_cols.unsigned_abs());
        } else {
            self.scroll_col = self
                .scroll_col
                .saturating_add(delta_cols as usize)
                .min(max_scroll);
        }
    }

    /// Keep scroll offsets inside valid bounds after buffer edits or viewport resize.
    pub fn clamp(&mut self, total_lines: usize, max_line_chars: usize) {
        let max_v = total_lines.saturating_sub(self.visible_lines.max(1));
        let max_h = max_line_chars.saturating_sub(self.visible_cols.max(1));
        if self.scroll_line > max_v {
            self.scroll_line = max_v;
        }
        if self.scroll_col > max_h {
            self.scroll_col = max_h;
        }
    }

    /// Adjust `scroll_line` / `scroll_col` so `(caret_line, caret_col)` (`0`-based) stays visible.
    pub fn ensure_caret_visible(
        &mut self,
        caret_line: usize,
        caret_col: usize,
        total_lines: usize,
    ) {
        let vis_lines = self.visible_lines.max(1);
        let vis_cols = self.visible_cols.max(1);
        if caret_line < self.scroll_line {
            self.scroll_line = caret_line;
        } else if caret_line >= self.scroll_line + vis_lines {
            self.scroll_line = caret_line + 1 - vis_lines;
        }
        let max_v = total_lines.saturating_sub(vis_lines);
        if self.scroll_line > max_v {
            self.scroll_line = max_v;
        }

        if caret_col < self.scroll_col {
            self.scroll_col = caret_col;
        } else if caret_col >= self.scroll_col + vis_cols {
            self.scroll_col = caret_col + 1 - vis_cols;
        }
    }

    /// Convert local coordinates inside the editor box (`(0, 0)` = top-left) to `0`-based `(line, col)`.
    pub fn hit_test_line_col(&self, local_x: f32, local_y: f32) -> (usize, usize) {
        let rel_y = (local_y - DEFAULT_BOX_PAD_PX).max(0.0);
        let row_in_view = (rel_y / self.line_height_px.max(1.0)).floor() as usize;
        let line = self.scroll_line.saturating_add(row_in_view);

        let text_origin_x = self.gutter_width_px + 6.0;
        let rel_x = (local_x - text_origin_x).max(0.0);
        let col_in_view = (rel_x / self.char_width_px.max(1.0)).round() as usize;
        let col = self.scroll_col.saturating_add(col_in_view);
        (line, col)
    }
}

/// Complete reusable code editor widget state (buffer + highlighter + viewport + diagnostics).
#[derive(Clone, Debug)]
pub struct CodeEditorState {
    pub buffer: CodeBuffer,
    pub language: CodeLanguage,
    pub viewport: CodeEditorViewport,
    pub diagnostics: Vec<CodeDiagnostic>,
    cached_diag_labels: Vec<Arc<str>>,
    pub highlight_cache: HighlightCache,
    pub completion: CompletionPopupState,
    pub editing: bool,
    /// Last painted editor box rect `[x, y, w, h]` in panel canvas coordinates (unclipped).
    pub last_box_rect: [f32; 4],
    /// Last painted visible (clipped) editor box rect `[x, y, w, h]` for hover/hit-test routing.
    pub last_visible_rect: [f32; 4],
}

impl Default for CodeEditorState {
    fn default() -> Self {
        Self::new(CodeLanguage::Formula)
    }
}

impl CodeEditorState {
    pub fn new(language: CodeLanguage) -> Self {
        Self {
            buffer: CodeBuffer::new(),
            language,
            viewport: CodeEditorViewport::default(),
            diagnostics: Vec::new(),
            cached_diag_labels: Vec::new(),
            highlight_cache: HighlightCache::default(),
            completion: CompletionPopupState::default(),
            editing: false,
            last_box_rect: [0.0; 4],
            last_visible_rect: [0.0; 4],
        }
    }

    #[inline]
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// Replace the entire buffer (recording Undo; closes completion and clamps viewport).
    pub fn set_text(&mut self, raw: &str) -> bool {
        if !self.buffer.set_text(raw) {
            return false;
        }
        self.completion.close();
        self.follow_caret();
        true
    }

    /// Switch syntax highlighting language (used by Shader DSL / tests).
    #[allow(dead_code)]
    pub fn set_language(&mut self, language: CodeLanguage) {
        self.language = language;
        self.completion.close();
    }

    /// Synchronize the syntax highlight cache with the current buffer revision and language.
    pub fn sync_highlight_cache(&mut self) -> bool {
        self.highlight_cache.sync(&mut self.buffer, self.language)
    }

    /// Pre-formatted diagnostic strings (`Arc<str>`) for zero-allocation steady-state emission.
    pub fn cached_diag_labels(&self) -> &[Arc<str>] {
        &self.cached_diag_labels
    }

    /// True if any diagnostic targets `line_1based`.
    pub fn has_error_on_line(&self, line_1based: usize) -> bool {
        line_1based > 0 && self.diagnostics.iter().any(|d| d.line == line_1based)
    }

    /// Clear all structured diagnostics and cached labels.
    pub fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
        self.cached_diag_labels.clear();
    }

    /// Append a structured diagnostic row (`line`/`column` are 1-based, `0` = unbound).
    pub fn push_diagnostic(&mut self, line: usize, column: usize, message: impl Into<String>) {
        let diag = CodeDiagnostic {
            line,
            column,
            message: message.into(),
        };
        if self.cached_diag_labels.len() < MAX_VISIBLE_DIAGNOSTICS {
            self.cached_diag_labels
                .push(Arc::<str>::from(diag.format_display()));
        }
        self.diagnostics.push(diag);
    }

    /// Replace all diagnostics at once.
    #[cfg(test)]
    pub fn set_diagnostics(&mut self, diagnostics: Vec<CodeDiagnostic>) {
        self.clear_diagnostics();
        for d in diagnostics {
            self.push_diagnostic(d.line, d.column, d.message);
        }
    }

    /// Reset text from an authoritative snapshot and clamp viewport.
    pub fn reset_from_snapshot(&mut self, text: &str) {
        self.completion.close();
        self.buffer.reset_from_snapshot(text);
        self.viewport
            .clamp(self.buffer.line_count(), self.buffer.max_line_chars());
    }

    /// Focus editing (fail-closed when `read_only`).
    pub fn begin_edit(&mut self, read_only: bool) {
        self.editing = !read_only;
    }

    /// Release editing focus without altering buffer contents.
    #[inline]
    pub fn end_edit(&mut self) {
        self.editing = false;
        self.completion.close();
    }

    /// Handle typed UTF-8 characters (fail-closed when `read_only` or not editing).
    /// Returns `true` when the buffer mutated.
    pub fn on_text_input(&mut self, text: &str, read_only: bool) -> bool {
        if read_only || !self.editing {
            return false;
        }
        let changed = self.buffer.insert_text(text);
        if changed {
            self.completion.refresh_if_open(&self.buffer, self.language);
            self.follow_caret();
        }
        changed
    }

    /// Handle clipboard paste (fail-closed when `read_only`, not editing, or exceeds `MAX_DSL_TEXT_BYTES`).
    /// Returns `true` when the buffer mutated.
    pub fn on_paste(&mut self, text: &str, read_only: bool) -> bool {
        if read_only || !self.editing {
            return false;
        }
        self.completion.close();
        let changed = self.buffer.paste(text);
        if changed {
            self.follow_caret();
        }
        changed
    }

    /// Handle a navigation, selection, Undo/Redo, or edit key.
    /// Returns `true` when the buffer text mutated.
    pub fn on_key(
        &mut self,
        key: CodeEditorKey,
        mods: CodeEditorModifiers,
        read_only: bool,
    ) -> bool {
        if !self.editing {
            return false;
        }
        if key == CodeEditorKey::TriggerCompletion {
            let _ = self.trigger_completion(read_only);
            return false;
        }
        if self.completion.open {
            match key {
                CodeEditorKey::Up => {
                    self.completion.select_prev();
                    return false;
                }
                CodeEditorKey::Down => {
                    self.completion.select_next();
                    return false;
                }
                CodeEditorKey::Enter | CodeEditorKey::Tab => {
                    return self.confirm_completion(read_only);
                }
                CodeEditorKey::Escape => {
                    self.cancel_completion();
                    return false;
                }
                CodeEditorKey::Backspace | CodeEditorKey::Delete => {}
                _ => self.completion.close(),
            }
        }
        let mut mutated = false;
        match key {
            CodeEditorKey::Left => self.buffer.move_left(mods.shift),
            CodeEditorKey::Right => self.buffer.move_right(mods.shift),
            CodeEditorKey::Up => self.buffer.move_vertical(-1, mods.shift),
            CodeEditorKey::Down => self.buffer.move_vertical(1, mods.shift),
            CodeEditorKey::Home => self.buffer.move_line_start(mods.shift),
            CodeEditorKey::End => self.buffer.move_line_end(mods.shift),
            CodeEditorKey::PageUp => {
                let step = self.viewport.visible_lines.max(1) as isize;
                self.buffer.move_vertical(-step, mods.shift);
            }
            CodeEditorKey::PageDown => {
                let step = self.viewport.visible_lines.max(1) as isize;
                self.buffer.move_vertical(step, mods.shift);
            }
            CodeEditorKey::SelectAll => self.buffer.select_all(),
            CodeEditorKey::Escape => {
                self.editing = false;
                return false;
            }
            CodeEditorKey::Backspace => {
                if !read_only {
                    mutated = self.buffer.backspace();
                }
            }
            CodeEditorKey::Delete => {
                if !read_only {
                    mutated = self.buffer.delete();
                }
            }
            CodeEditorKey::Enter => {
                if !read_only {
                    mutated = self.buffer.insert_newline();
                }
            }
            CodeEditorKey::Tab => {
                if !read_only {
                    mutated = self.buffer.insert_tab();
                }
            }
            CodeEditorKey::Undo => {
                if !read_only {
                    mutated = self.buffer.undo();
                }
            }
            CodeEditorKey::Redo => {
                if !read_only {
                    mutated = self.buffer.redo();
                }
            }
            CodeEditorKey::TriggerCompletion => {}
        }
        if mutated && self.completion.open {
            self.completion.refresh_if_open(&self.buffer, self.language);
        }
        self.follow_caret();
        mutated
    }

    /// Scroll vertically and/or horizontally (allowed even when `read_only`).
    pub fn on_scroll(&mut self, delta_lines: isize, delta_cols: isize) {
        if delta_lines != 0 {
            self.viewport
                .scroll_vertical(delta_lines, self.buffer.line_count());
        }
        if delta_cols != 0 {
            self.viewport
                .scroll_horizontal(delta_cols, self.buffer.max_line_chars());
        }
    }

    /// Jump caret and scroll viewport to a 1-based `(line, col)` location.
    /// Returns `false` if `line_1based == 0`.
    pub fn jump_to_line_col(&mut self, line_1based: usize, col_1based: usize) -> bool {
        if line_1based == 0 {
            return false;
        }
        self.completion.close();
        let line0 = line_1based.saturating_sub(1);
        let col0 = col_1based.saturating_sub(1);
        self.buffer.set_caret_line_col(line0, col0, false);
        self.follow_caret();
        true
    }

    /// Click handler for diagnostic row `index`: jumps caret and scrolls to the diagnostic's
    /// `(line, column)` and focuses editing when `!read_only`.
    pub fn jump_to_diagnostic(&mut self, index: usize, read_only: bool) -> bool {
        let Some(diag) = self.diagnostics.get(index).cloned() else {
            return false;
        };
        if !self.jump_to_line_col(diag.line, diag.column) {
            return false;
        }
        if !read_only {
            self.editing = true;
        }
        true
    }

    /// True if panel canvas UV `(px, py)` lies inside the visible clipped editor rect.
    pub fn contains_uv(&self, uv_px: [f32; 2]) -> bool {
        let [x, y, w, h] = self.last_visible_rect;
        w > 0.0 && h > 0.0 && (x..=x + w).contains(&uv_px[0]) && (y..=y + h).contains(&uv_px[1])
    }

    /// Place caret from a panel-space click UV inside `last_box_rect` and focus editing.
    pub fn click_at_uv(&mut self, uv_px: [f32; 2], read_only: bool) {
        self.completion.close();
        if self.contains_uv(uv_px) {
            let local_x = uv_px[0] - self.last_box_rect[0];
            let local_y = uv_px[1] - self.last_box_rect[1];
            let (line, col) = self.viewport.hit_test_line_col(local_x, local_y);
            self.buffer.set_caret_line_col(line, col, false);
            self.follow_caret();
        }
        self.begin_edit(read_only);
    }

    pub(super) fn follow_caret(&mut self) {
        let (line, col) = self.buffer.caret_line_col();
        self.viewport
            .ensure_caret_visible(line, col, self.buffer.line_count());
    }
}
