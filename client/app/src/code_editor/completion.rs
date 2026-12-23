//! `NodeCatalog`-driven inline completion popup state and caret-prefix matching (s-1062).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero external crates).
//! - Deterministic prefix-filtered candidate list backed by `alchemy_shared_sim::complete_dsl_symbols`.
//! - Pre-formatted `Arc<str>` candidate labels so steady-state frames render with zero heap allocation.
//! - Fail-closed replacement: respects `MAX_DSL_TEXT_BYTES` via `CodeBuffer::apply_byte_replace`.
//!
//! Non-guarantees:
//! - External LSP / network completion or fuzzy edit-distance ranking.

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_shared_sim::{
    complete_dsl_symbols, dsl_templates, lookup_dsl_template, NodeCompletionCandidate, NodeDomain,
};

use super::buffer::CodeBuffer;
use super::highlight::CodeLanguage;
use super::input::CodeEditorState;

/// Maximum completion candidates shown simultaneously in the inline popup.
pub const MAX_COMPLETION_CANDIDATES: usize = 6;

/// Map [`CodeLanguage`] onto its corresponding [`NodeDomain`].
#[inline]
pub const fn domain_for_language(language: CodeLanguage) -> NodeDomain {
    match language {
        CodeLanguage::Formula => NodeDomain::Formula,
        CodeLanguage::Shader => NodeDomain::Shader,
    }
}

/// Inline `NodeCatalog` completion popup state owned by [`super::CodeEditorState`].
#[derive(Clone, Debug, Default)]
pub struct CompletionPopupState {
    pub open: bool,
    pub prefix: String,
    pub candidates: Vec<NodeCompletionCandidate>,
    pub selected: usize,
    cached_labels: Vec<Arc<str>>,
}

impl CompletionPopupState {
    /// Open or refresh completion candidates for the identifier prefix immediately before the caret.
    ///
    /// Returns `true` when the popup is open with at least one candidate.
    pub fn open_at_caret(&mut self, buffer: &CodeBuffer, language: CodeLanguage) -> bool {
        let (_, _, prefix) = extract_identifier_prefix(buffer);
        let candidates = complete_dsl_symbols(
            domain_for_language(language),
            &prefix,
            MAX_COMPLETION_CANDIDATES,
        );
        if candidates.is_empty() {
            self.close();
            return false;
        }
        self.open = true;
        self.prefix = prefix;
        self.selected = 0;
        self.cached_labels = candidates
            .iter()
            .map(|c| Arc::<str>::from(c.signature.as_str()))
            .collect();
        self.candidates = candidates;
        true
    }

    /// Re-filter candidates when the popup is already open after typing or deleting characters.
    pub fn refresh_if_open(&mut self, buffer: &CodeBuffer, language: CodeLanguage) {
        if !self.open {
            return;
        }
        let (_, _, prefix) = extract_identifier_prefix(buffer);
        // Close automatically if the user typed whitespace / punctuation after an existing prefix.
        if prefix.is_empty() && !self.prefix.is_empty() {
            self.close();
            return;
        }
        let candidates = complete_dsl_symbols(
            domain_for_language(language),
            &prefix,
            MAX_COMPLETION_CANDIDATES,
        );
        if candidates.is_empty() {
            self.close();
            return;
        }
        self.prefix = prefix;
        if self.selected >= candidates.len() {
            self.selected = 0;
        }
        self.cached_labels = candidates
            .iter()
            .map(|c| Arc::<str>::from(c.signature.as_str()))
            .collect();
        self.candidates = candidates;
    }

    /// Move selection to the next candidate (wrapping around).
    pub fn select_next(&mut self) {
        if !self.candidates.is_empty() {
            self.selected = (self.selected + 1) % self.candidates.len();
        }
    }

    /// Move selection to the previous candidate (wrapping around).
    pub fn select_prev(&mut self) {
        if !self.candidates.is_empty() {
            self.selected = if self.selected == 0 {
                self.candidates.len() - 1
            } else {
                self.selected - 1
            };
        }
    }

    /// Close and clear the popup without mutating the editor buffer.
    pub fn close(&mut self) {
        self.open = false;
        self.prefix.clear();
        self.candidates.clear();
        self.cached_labels.clear();
        self.selected = 0;
    }

    /// Pre-formatted candidate labels (`Arc<str>`) for zero-allocation steady-state rendering.
    #[inline]
    pub fn cached_labels(&self) -> &[Arc<str>] {
        &self.cached_labels
    }

    /// Confirm the selected (or indexed) candidate into `buffer`, replacing the active prefix.
    ///
    /// Returns `true` when the buffer mutated. Always closes the popup.
    pub fn confirm_into_buffer(&mut self, buffer: &mut CodeBuffer, index: Option<usize>) -> bool {
        if !self.open {
            return false;
        }
        let idx = index.unwrap_or(self.selected);
        let Some(candidate) = self.candidates.get(idx).cloned() else {
            self.close();
            return false;
        };
        let (start, end, _) = extract_identifier_prefix(buffer);
        let inserted = buffer.apply_byte_replace(start, end, &candidate.insert_text);
        self.close();
        inserted
    }
}

/// Insert a starter template by `key` or domain-local `index` into `buffer` (fail-closed on
/// unknown key, domain mismatch, or `MAX_DSL_TEXT_BYTES` overflow).
pub(super) fn insert_template_into_buffer(
    buffer: &mut CodeBuffer,
    language: CodeLanguage,
    key_or_index: Result<&str, usize>,
) -> bool {
    let domain = domain_for_language(language);
    let tpl = match key_or_index {
        Ok(key) => lookup_dsl_template(key).filter(|t| t.domain == domain),
        Err(idx) => dsl_templates(domain).get(idx),
    };
    let Some(tpl) = tpl else {
        return false;
    };
    if buffer.text().trim().is_empty() {
        buffer.apply_byte_replace(0, buffer.text().len(), tpl.body)
    } else if buffer.text().ends_with('\n') {
        let end = buffer.text().len();
        buffer.apply_byte_replace(end, end, tpl.body)
    } else {
        let end = buffer.text().len();
        let mut snippet = String::with_capacity(tpl.body.len() + 1);
        snippet.push('\n');
        snippet.push_str(tpl.body);
        buffer.apply_byte_replace(end, end, &snippet)
    }
}

/// Extract the ASCII identifier prefix (`[A-Za-z0-9_]`) immediately preceding the buffer caret.
fn extract_identifier_prefix(buffer: &CodeBuffer) -> (usize, usize, String) {
    let text = buffer.text();
    let end = buffer.caret_byte().min(text.len());
    let bytes = text.as_bytes();
    let mut start = end;
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_alphanumeric() || b == b'_' {
            start -= 1;
        } else {
            break;
        }
    }
    (start, end, text[start..end].to_owned())
}

impl CodeEditorState {
    /// Open or refresh the inline `NodeCatalog` completion popup at the caret (s-1062).
    /// Fail-closed when `read_only` is true.
    pub fn trigger_completion(&mut self, read_only: bool) -> bool {
        if read_only {
            self.completion.close();
            return false;
        }
        self.editing = true;
        self.completion.open_at_caret(&self.buffer, self.language)
    }

    /// Confirm the currently selected completion candidate (or `index` if specified),
    /// replacing the active identifier prefix with the candidate snippet (s-1062).
    pub fn confirm_completion_at(&mut self, index: Option<usize>, read_only: bool) -> bool {
        if read_only || !self.completion.open {
            self.completion.close();
            return false;
        }
        let mutated = self.completion.confirm_into_buffer(&mut self.buffer, index);
        if mutated {
            self.follow_caret();
        }
        mutated
    }

    /// Confirm the currently selected completion candidate (s-1062).
    #[inline]
    pub fn confirm_completion(&mut self, read_only: bool) -> bool {
        self.confirm_completion_at(None, read_only)
    }

    /// Cancel and close the completion popup without altering buffer text or focus (s-1062).
    #[inline]
    pub fn cancel_completion(&mut self) {
        self.completion.close();
    }

    /// Insert a starter template by stable `template_key` (fail-closed on `read_only` or unknown key).
    #[cfg(test)]
    pub fn insert_template(&mut self, template_key: &str, read_only: bool) -> bool {
        if read_only {
            return false;
        }
        self.completion.close();
        let mutated =
            insert_template_into_buffer(&mut self.buffer, self.language, Ok(template_key));
        if mutated {
            self.editing = true;
            self.follow_caret();
        }
        mutated
    }

    /// Insert a starter template by domain-local `index` (fail-closed on `read_only` or out of range).
    pub fn insert_template_by_index(&mut self, index: usize, read_only: bool) -> bool {
        if read_only {
            return false;
        }
        self.completion.close();
        let mutated = insert_template_into_buffer(&mut self.buffer, self.language, Err(index));
        if mutated {
            self.editing = true;
            self.follow_caret();
        }
        mutated
    }
}
