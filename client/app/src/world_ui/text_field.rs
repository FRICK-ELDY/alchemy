//! Local volatile `TextField` editing state (caret, selection, Desktop IME, XR virtual keyboard,
//! password masking, control-char sanitization, and max-char ceilings · s-1119).
//!
//! Guarantees:
//! - All text insertions (keyboard, Desktop IME commit, XR virtual keyboard) strip control
//!   characters via [`sanitize_text_field_input`] and enforce `max_chars` and `TEXT_FIELD_MAX_BYTES`.
//! - Caret and selection anchor are stored as Unicode scalar indices (`0..=char_count`) and remain
//!   UTF-8 boundary-safe across all operations.
//! - Password fields (`is_password = true`) mask rendered text with `*` and reject IME preedit
//!   fail-closed so secret input never leaks through OS IME composition.
//! - Read-only fields (`read_only = true`) reject all mutating edits while allowing focus/selection.
//!
//! Non-guarantees:
//! - Multi-line editing, rich text, or network transport I/O.

use alchemy_shared_sim::scene_store::{
    sanitize_text_field_input, TEXT_FIELD_MAX_BYTES, TEXT_FIELD_MAX_CHARS_CEILING,
    TEXT_FIELD_MIN_CHARS,
};
use alchemy_protocol::{edit_field_id, field_value_hash, UNSET_FIELD_HASH};
use alchemy_shared_sim::{ComponentId, EntityId, PropValue, SceneStore};

use crate::virtual_keyboard::KeyboardEvent;

use super::interaction::WorldUiCommit;

/// Active local volatile editing state for a focused [`alchemy_shared_sim::ComponentKind::TextField`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextFieldEditState {
    focused_canvas: Option<EntityId>,
    focused_entity: Option<EntityId>,
    focused_cid: Option<ComponentId>,
    text: String,
    caret: usize,
    selection_anchor: Option<usize>,
    ime_preedit: String,
    max_chars: usize,
    is_password: bool,
    read_only: bool,
}

/// Outcome of applying a virtual keyboard event to [`TextFieldEditState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFieldKeyOutcome {
    /// Text buffer or caret/selection changed.
    Changed,
    /// User pressed Enter/Submit (caller may commit & blur).
    Submit,
    /// User pressed Escape/Close (caller may blur).
    Cancel,
    /// No-op (unfocused, read-only, or boundary reached).
    NoOp,
}

impl TextFieldEditState {
    /// Create an unfocused text field edit state.
    pub fn new() -> Self {
        Self::default()
    }

    /// True when any `TextField` currently holds focus.
    #[inline]
    pub fn is_focused(&self) -> bool {
        self.focused_cid.is_some()
    }

    /// Currently focused `TextField` component ID, if any.
    #[inline]
    pub fn focused_component(&self) -> Option<ComponentId> {
        self.focused_cid
    }

    /// Current editable UTF-8 text buffer.
    #[inline]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Current caret position in Unicode scalar values (`0..=char_count`).
    #[inline]
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Active selection range `(start_char, end_char)` in ascending order, if non-empty.
    #[inline]
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        if anchor == self.caret {
            None
        } else if anchor < self.caret {
            Some((anchor, self.caret))
        } else {
            Some((self.caret, anchor))
        }
    }

    /// Active Desktop IME preedit composition string (always empty on password fields).
    #[inline]
    pub fn ime_preedit(&self) -> &str {
        &self.ime_preedit
    }

    /// True if the focused field is a password field.
    #[inline]
    pub fn is_password(&self) -> bool {
        self.is_password
    }

    /// Focus a `TextField` component, sanitizing initial text and placing the caret at the end.
    #[allow(clippy::too_many_arguments)]
    pub fn focus(
        &mut self,
        canvas_entity_id: EntityId,
        entity_id: EntityId,
        component_id: ComponentId,
        initial_text: &str,
        max_chars: u32,
        is_password: bool,
        read_only: bool,
    ) {
        let clamped_max = max_chars.clamp(TEXT_FIELD_MIN_CHARS, TEXT_FIELD_MAX_CHARS_CEILING) as usize;
        let clean = sanitize_text_field_input(initial_text, clamped_max);
        let len_chars = clean.chars().count();
        self.focused_canvas = Some(canvas_entity_id);
        self.focused_entity = Some(entity_id);
        self.focused_cid = Some(component_id);
        self.text = clean;
        self.caret = len_chars;
        self.selection_anchor = None;
        self.ime_preedit.clear();
        self.max_chars = clamped_max;
        self.is_password = is_password;
        self.read_only = read_only;
    }

    /// Clear focus and wipe secret buffers when leaving a password field.
    pub fn blur(&mut self) -> bool {
        if self.focused_cid.is_none() {
            return false;
        }
        self.focused_canvas = None;
        self.focused_entity = None;
        self.focused_cid = None;
        self.text.clear();
        self.caret = 0;
        self.selection_anchor = None;
        self.ime_preedit.clear();
        self.is_password = false;
        self.read_only = false;
        true
    }

    /// Render-ready string for display:
    /// - Password fields render `*` per scalar value (never exposing plaintext or IME preedit).
    /// - Non-password fields splice `ime_preedit` at `caret`.
    pub fn display_text(&self) -> String {
        if self.is_password {
            return "*".repeat(self.text.chars().count());
        }
        if self.ime_preedit.is_empty() {
            return self.text.clone();
        }
        let byte_idx = char_to_byte_index(&self.text, self.caret);
        let mut out = String::with_capacity(self.text.len() + self.ime_preedit.len());
        out.push_str(&self.text[..byte_idx]);
        out.push_str(&self.ime_preedit);
        out.push_str(&self.text[byte_idx..]);
        out
    }

    /// Insert text at the caret (replacing any active selection), enforcing control-character
    /// sanitization, `max_chars`, and `TEXT_FIELD_MAX_BYTES`.
    pub fn insert_text(&mut self, raw: &str) -> bool {
        if self.focused_cid.is_none() || self.read_only {
            return false;
        }
        let clean = sanitize_text_field_input(raw, self.max_chars);
        if clean.is_empty() {
            return false;
        }
        let had_selection = self.delete_selection_internal();
        let existing_chars = self.text.chars().count();
        let remaining_chars = self.max_chars.saturating_sub(existing_chars);
        if remaining_chars == 0 {
            return had_selection;
        }
        let remaining_bytes = TEXT_FIELD_MAX_BYTES.saturating_sub(self.text.len());
        let mut accepted = String::new();
        let mut added_chars = 0usize;
        for ch in clean.chars() {
            if added_chars >= remaining_chars || accepted.len() + ch.len_utf8() > remaining_bytes {
                break;
            }
            accepted.push(ch);
            added_chars += 1;
        }
        if accepted.is_empty() {
            return had_selection;
        }
        let byte_idx = char_to_byte_index(&self.text, self.caret);
        self.text.insert_str(byte_idx, &accepted);
        self.caret += added_chars;
        self.selection_anchor = None;
        true
    }

    /// Update Desktop IME preedit composition string (rejected fail-closed on password/read-only fields).
    pub fn set_ime_preedit(&mut self, preedit: &str) -> bool {
        if self.focused_cid.is_none() || self.read_only || self.is_password {
            if !self.ime_preedit.is_empty() {
                self.ime_preedit.clear();
                return true;
            }
            return false;
        }
        let sanitized = sanitize_text_field_input(preedit, self.max_chars);
        if self.ime_preedit == sanitized {
            return false;
        }
        self.ime_preedit = sanitized;
        true
    }

    /// Commit Desktop IME finalized text: clears preedit and inserts sanitized text.
    /// Password fields reject late IME commits fail-closed (s-1119).
    pub fn commit_ime(&mut self, committed: &str) -> bool {
        let had_preedit = !self.ime_preedit.is_empty();
        self.ime_preedit.clear();
        if self.is_password {
            return had_preedit;
        }
        let inserted = self.insert_text(committed);
        had_preedit || inserted
    }

    /// Delete the active selection or the character immediately before the caret.
    pub fn backspace(&mut self) -> bool {
        if self.focused_cid.is_none() || self.read_only {
            return false;
        }
        if self.delete_selection_internal() {
            return true;
        }
        if self.caret == 0 {
            return false;
        }
        let end_b = char_to_byte_index(&self.text, self.caret);
        let start_b = char_to_byte_index(&self.text, self.caret - 1);
        self.text.replace_range(start_b..end_b, "");
        self.caret -= 1;
        true
    }

    /// Delete the active selection or the character immediately after the caret.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn delete(&mut self) -> bool {
        if self.focused_cid.is_none() || self.read_only {
            return false;
        }
        if self.delete_selection_internal() {
            return true;
        }
        let total = self.text.chars().count();
        if self.caret >= total {
            return false;
        }
        let start_b = char_to_byte_index(&self.text, self.caret);
        let end_b = char_to_byte_index(&self.text, self.caret + 1);
        self.text.replace_range(start_b..end_b, "");
        true
    }

    /// Move caret one character left (`extend_selection = true` grows/shrinks selection).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn move_caret_left(&mut self, extend_selection: bool) -> bool {
        if self.focused_cid.is_none() {
            return false;
        }
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.caret);
            }
            if self.caret > 0 {
                self.caret -= 1;
                return true;
            }
            return false;
        }
        if let Some((start, _)) = self.selection_range() {
            self.caret = start;
            self.selection_anchor = None;
            return true;
        }
        self.selection_anchor = None;
        if self.caret > 0 {
            self.caret -= 1;
            true
        } else {
            false
        }
    }

    /// Move caret one character right (`extend_selection = true` grows/shrinks selection).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn move_caret_right(&mut self, extend_selection: bool) -> bool {
        if self.focused_cid.is_none() {
            return false;
        }
        let total = self.text.chars().count();
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.caret);
            }
            if self.caret < total {
                self.caret += 1;
                return true;
            }
            return false;
        }
        if let Some((_, end)) = self.selection_range() {
            self.caret = end;
            self.selection_anchor = None;
            return true;
        }
        self.selection_anchor = None;
        if self.caret < total {
            self.caret += 1;
            true
        } else {
            false
        }
    }

    /// Select the entire text buffer.
    pub fn select_all(&mut self) -> bool {
        if self.focused_cid.is_none() {
            return false;
        }
        let total = self.text.chars().count();
        if total == 0 {
            return false;
        }
        self.selection_anchor = Some(0);
        self.caret = total;
        true
    }

    /// Apply an XR virtual keyboard [`KeyboardEvent`] to the focused `TextField`.
    pub fn apply_virtual_keyboard(&mut self, event: KeyboardEvent) -> TextFieldKeyOutcome {
        if self.focused_cid.is_none() {
            return TextFieldKeyOutcome::NoOp;
        }
        match event {
            KeyboardEvent::Text(ref s) => {
                if self.insert_text(s) {
                    TextFieldKeyOutcome::Changed
                } else {
                    TextFieldKeyOutcome::NoOp
                }
            }
            KeyboardEvent::Backspace => {
                if self.backspace() {
                    TextFieldKeyOutcome::Changed
                } else {
                    TextFieldKeyOutcome::NoOp
                }
            }
            KeyboardEvent::Enter => TextFieldKeyOutcome::Submit,
            KeyboardEvent::Hide => TextFieldKeyOutcome::Cancel,
            KeyboardEvent::ImeToggle | KeyboardEvent::ImeCycleProfile => TextFieldKeyOutcome::NoOp,
        }
    }

    /// Build a [`WorldUiCommit::TextFieldValue`] when the focused buffer differs from `scene`.
    pub fn build_commit(&self, scene: &SceneStore) -> Option<WorldUiCommit> {
        let cid = self.focused_cid?;
        let entity_id = self.focused_entity?;
        if self.read_only {
            return None;
        }
        let (cur, expected_hash) =
            match scene.component_property(cid, edit_field_id::TEXT_FIELD_TEXT) {
                Some(PropValue::Bytes(b)) => (
                    std::str::from_utf8(b).unwrap_or(""),
                    field_value_hash(b).to_vec(),
                ),
                _ => ("", UNSET_FIELD_HASH.to_vec()),
            };
        if self.text == cur {
            return None;
        }
        Some(WorldUiCommit::TextFieldValue {
            entity_id,
            component_id: cid,
            text: self.text.clone(),
            expected_hash,
        })
    }

    fn delete_selection_internal(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        let start_b = char_to_byte_index(&self.text, start);
        let end_b = char_to_byte_index(&self.text, end);
        self.text.replace_range(start_b..end_b, "");
        self.caret = start;
        self.selection_anchor = None;
        true
    }
}

/// Convert a Unicode scalar index (`0..=char_count`) to its UTF-8 byte offset in `s`.
#[inline]
pub(crate) fn char_to_byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}
