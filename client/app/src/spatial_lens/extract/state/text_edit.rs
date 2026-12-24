//! Inline text editing (Name / Component Utf8Text / Hierarchy filter) and Attach browser cache.
//!
//! Guarantees: UTF-8 byte-length bounds enforced on draft edits, validation before emitting
//! `SetNodeField` / `SetComponentField`, and zero steady-state allocations for Attach browser cache.
//! Non-guarantees: click focus routing (see `click`) or keyboard/IME event capture.

use std::sync::Arc;

use alchemy_shared_sim::{category_path_children, CategoryPathChildren, FieldValueKind, PropValue};

use super::super::super::frame_view::{InspectorDraft, NODE_PROP_NAME};
use super::super::bindings::attach_browser_breadcrumb_text;
use super::model::{
    InspectorAction, SpatialLensState, MAX_ENTITY_NAME_LEN, MAX_HIERARCHY_FILTER_LEN,
};

impl SpatialLensState {
    /// True when the Name field is actively capturing desktop keyboard input.
    #[inline]
    pub fn is_editing_name(&self) -> bool {
        self.visible && self.name_editing && self.selected_entity_id.is_some()
    }

    /// True when the Hierarchy search field is capturing keyboard input (S28 / P2-2).
    #[inline]
    pub fn is_editing_hierarchy_filter(&self) -> bool {
        self.visible && self.hierarchy_filter_editing
    }

    /// True when the Formula DSL text surface is actively capturing keyboard input (s-912 / s-1061).
    #[inline]
    pub fn is_editing_formula_text(&self) -> bool {
        self.visible && self.formula_text.is_editing()
    }

    /// True when the Shader DSL text surface is actively capturing keyboard input (s-1051).
    #[inline]
    pub fn is_editing_shader_text(&self) -> bool {
        self.visible && self.shader_text.is_editing()
    }

    /// True when Name, Hierarchy filter, Formula DSL, or Shader DSL text is capturing keyboard input.
    #[inline]
    pub fn is_editing_text(&self) -> bool {
        self.is_editing_name()
            || self.is_editing_hierarchy_filter()
            || self.is_editing_formula_text()
            || self.is_editing_shader_text()
    }

    /// Finish inline text editing (Node Name or Component `Utf8Text`) and emit the corresponding
    /// `SetNodeField` / `SetComponentField` action if valid (S13 / World UI).
    #[inline]
    pub fn finish_name_edit(&mut self) -> Option<InspectorAction> {
        self.name_editing = false;
        if let Some(InspectorDraft::Text {
            entity_id,
            component_id,
            field_id,
            text,
        }) = self.draft.take()
        {
            if entity_id == 0 {
                return None;
            }
            match component_id {
                None => {
                    if field_id == NODE_PROP_NAME && alchemy_protocol::is_valid_node_name(&text) {
                        return Some(InspectorAction::SetNodeField {
                            entity_id,
                            field_id: NODE_PROP_NAME,
                            value: PropValue::Bytes(text.into_bytes()),
                        });
                    }
                }
                Some(cid) => {
                    if cid != 0 {
                        let is_asset_uri = alchemy_shared_sim::lookup_field_spec(field_id)
                            .is_some_and(|s| matches!(s.kind, FieldValueKind::AssetUri));
                        if is_asset_uri {
                            if let Some(canonical) = alchemy_protocol::normalize_asset_uri(&text) {
                                return Some(InspectorAction::SetComponentField {
                                    entity_id,
                                    component_id: cid,
                                    field_id,
                                    value: PropValue::Bytes(canonical.into_bytes()),
                                });
                            }
                        } else if alchemy_protocol::is_valid_ui_text(&text) {
                            return Some(InspectorAction::SetComponentField {
                                entity_id,
                                component_id: cid,
                                field_id,
                                value: PropValue::Bytes(text.into_bytes()),
                            });
                        }
                    }
                }
            }
        }
        None
    }

    /// Cancel inline Name editing without emitting a network edit (Esc).
    #[inline]
    pub fn cancel_name_edit(&mut self) {
        self.name_editing = false;
        if matches!(self.draft, Some(InspectorDraft::Text { .. })) {
            self.draft = None;
        }
    }

    /// Close attach component browser and reset hierarchical `category_path` drill-down (s-716 / s-771).
    #[inline]
    pub fn close_attach_browser(&mut self) {
        self.attach_menu_open = false;
        self.attach_browser_path.clear();
    }

    /// Return cached `(CategoryPathChildren, breadcrumb)` for [`Self::attach_browser_path`],
    /// recomputing only when the path changed (zero per-frame heap allocations · s-771).
    pub(in super::super) fn ensure_attach_browser_cache(
        &mut self,
    ) -> (&CategoryPathChildren, &Arc<str>) {
        if !self.attach_browser_cache_valid
            || self.attach_browser_cache_path != self.attach_browser_path
        {
            self.attach_browser_cache_path.clear();
            self.attach_browser_cache_path
                .extend_from_slice(&self.attach_browser_path);
            self.attach_browser_cache = category_path_children(&self.attach_browser_path);
            self.attach_browser_breadcrumb =
                attach_browser_breadcrumb_text(&self.attach_browser_path);
            self.attach_browser_cache_valid = true;
        }
        (&self.attach_browser_cache, &self.attach_browser_breadcrumb)
    }

    /// Begin Hierarchy search field focus (opens Root so filtered rows are visible · S28 / P2-2).
    pub fn begin_hierarchy_filter_edit(&mut self) {
        let _ = self.finish_name_edit();
        self.hierarchy_filter_editing = true;
        self.hierarchy_root_open = true;
        self.close_attach_browser();
    }

    /// Keep the current filter and release keyboard focus (Enter / focus loss · S28 / P2-2).
    #[inline]
    pub fn finish_hierarchy_filter_edit(&mut self) {
        if !self.hierarchy_filter_editing {
            return;
        }
        self.hierarchy_filter_editing = false;
        self.set_hierarchy_filter(&self.hierarchy_filter.clone());
    }

    /// Clear the filter and release keyboard focus (Esc · S28 / P2-2).
    #[inline]
    pub fn cancel_hierarchy_filter_edit(&mut self) {
        self.hierarchy_filter_editing = false;
        self.clear_hierarchy_filter();
    }

    /// Append printable text to the Hierarchy search filter (S28 / P2-2).
    pub fn on_hierarchy_filter_text_input(&mut self, text: &str) {
        if !self.is_editing_hierarchy_filter() {
            return;
        }
        let mut changed = false;
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if self.hierarchy_filter.len() + ch.len_utf8() > MAX_HIERARCHY_FILTER_LEN {
                continue;
            }
            self.hierarchy_filter.push(ch);
            changed = true;
        }
        if changed {
            self.invalidate_hierarchy_cache();
        }
    }

    /// Delete one character from the Hierarchy search filter (S28 / P2-2).
    pub fn on_hierarchy_filter_backspace(&mut self) {
        if !self.is_editing_hierarchy_filter() {
            return;
        }
        if self.hierarchy_filter.pop().is_some() {
            self.invalidate_hierarchy_cache();
        }
    }

    /// Append printable UTF-8 text to the active inline text draft (Node Name or Component `Utf8Text`).
    pub fn on_name_text_input(&mut self, text: &str) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self.selected_entity_id else {
            self.name_editing = false;
            return;
        };
        let (buf, max_bytes) = match &mut self.draft {
            Some(InspectorDraft::Text {
                entity_id,
                component_id,
                field_id,
                text: cur,
            }) if *entity_id == eid => {
                let cap = if component_id.is_some() {
                    if alchemy_shared_sim::lookup_field_spec(*field_id)
                        .is_some_and(|s| matches!(s.kind, FieldValueKind::AssetUri))
                    {
                        alchemy_protocol::MAX_ASSET_URI_BYTES
                    } else {
                        alchemy_protocol::MAX_UI_TEXT_BYTES
                    }
                } else {
                    MAX_ENTITY_NAME_LEN
                };
                (cur, cap)
            }
            _ => {
                self.draft = Some(InspectorDraft::Text {
                    entity_id: eid,
                    component_id: None,
                    field_id: NODE_PROP_NAME,
                    text: String::new(),
                });
                match &mut self.draft {
                    Some(InspectorDraft::Text { text: cur, .. }) => (cur, MAX_ENTITY_NAME_LEN),
                    _ => unreachable!(),
                }
            }
        };
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if buf.len() + ch.len_utf8() > max_bytes {
                break;
            }
            buf.push(ch);
        }
    }

    /// Handle Formula DSL text surface click actions (s-912 / s-914 / s-1061).
    pub(super) fn handle_formula_text_click(
        &mut self,
        binding: u32,
        frame: &super::super::super::frame_view::FrameViewPair,
    ) -> Option<(bool, Option<InspectorAction>)> {
        use super::super::super::binding::{
            decode_formula_completion_index, decode_formula_diag_index,
            decode_formula_template_index,
        };
        use super::super::bindings::{
            INSPECT_ACTION_FORMULA_APPLY, INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER,
            INSPECT_ACTION_FORMULA_REVERT, INSPECT_ACTION_FORMULA_SCROLL_DOWN,
            INSPECT_ACTION_FORMULA_SCROLL_LEFT, INSPECT_ACTION_FORMULA_SCROLL_RIGHT,
            INSPECT_ACTION_FORMULA_SCROLL_UP, INSPECT_ACTION_FORMULA_TEXT_FOCUS,
            INSPECT_ACTION_FORMULA_TOGGLE_DETACH, INSPECT_ACTION_FORMULA_TOGGLE_UNPACK,
        };
        if let Some(diag_idx) = decode_formula_diag_index(binding) {
            let _ = self
                .formula_text
                .jump_to_diagnostic(diag_idx, self.read_only);
            return Some((true, None));
        }
        if let Some(cand_idx) = decode_formula_completion_index(binding) {
            let _ = self
                .formula_text
                .confirm_completion_at(cand_idx, self.read_only);
            return Some((true, None));
        }
        if let Some(tpl_idx) = decode_formula_template_index(binding) {
            let _ = self
                .formula_text
                .insert_template_by_index(tpl_idx, self.read_only);
            return Some((true, None));
        }
        match binding {
            INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER => {
                let _ = self.formula_text.trigger_completion(self.read_only);
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_TEXT_FOCUS => {
                if let Some(uv) = self.last_hover_uv {
                    self.formula_text.click_editor_at_uv(uv, self.read_only);
                } else {
                    self.formula_text.begin_edit(self.read_only);
                }
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_TOGGLE_DETACH => {
                self.formula_text.toggle_display_mode();
                if self.formula_text.is_detached_visible() && self.shader_text.is_detached_visible()
                {
                    self.shader_text.toggle_display_mode();
                }
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_SCROLL_UP => {
                self.formula_text.on_scroll(-3, 0);
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_SCROLL_DOWN => {
                self.formula_text.on_scroll(3, 0);
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_SCROLL_LEFT => {
                self.formula_text.on_scroll(0, -6);
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_SCROLL_RIGHT => {
                self.formula_text.on_scroll(0, 6);
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_REVERT => {
                self.formula_text.revert();
                Some((true, None))
            }
            INSPECT_ACTION_FORMULA_APPLY => {
                let act = self
                    .formula_text
                    .root_entity_id
                    .map(|root_entity_id| InspectorAction::ApplyFormulaText { root_entity_id });
                Some((true, act))
            }
            INSPECT_ACTION_FORMULA_TOGGLE_UNPACK => {
                let act = self.formula_text.root_entity_id.and_then(|root_eid| {
                    match crate::dual_editor::build_toggle_pack_unpack_command(
                        &frame.scene,
                        root_eid,
                        self.read_only,
                    ) {
                        Some(crate::dual_editor::DualEditorCommand::SetComponentField {
                            entity_id,
                            component_id,
                            field_id,
                            value,
                        }) => Some(InspectorAction::SetComponentField {
                            entity_id,
                            component_id,
                            field_id,
                            value,
                        }),
                        _ => None,
                    }
                });
                Some((true, act))
            }
            _ => None,
        }
    }

    /// Returns `true` when clicking `binding` should preserve active Formula text editor focus.
    pub(super) fn keeps_formula_focus_binding(binding: u32) -> bool {
        use super::super::super::binding::{
            decode_formula_completion_index, decode_formula_diag_index,
            decode_formula_template_index,
        };
        use super::super::bindings::{
            INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER, INSPECT_ACTION_FORMULA_SCROLL_DOWN,
            INSPECT_ACTION_FORMULA_SCROLL_LEFT, INSPECT_ACTION_FORMULA_SCROLL_RIGHT,
            INSPECT_ACTION_FORMULA_SCROLL_UP, INSPECT_ACTION_FORMULA_TEXT_FOCUS,
            INSPECT_ACTION_FORMULA_TOGGLE_DETACH,
        };
        matches!(
            binding,
            INSPECT_ACTION_FORMULA_TEXT_FOCUS
                | INSPECT_ACTION_FORMULA_TOGGLE_DETACH
                | INSPECT_ACTION_FORMULA_SCROLL_UP
                | INSPECT_ACTION_FORMULA_SCROLL_DOWN
                | INSPECT_ACTION_FORMULA_SCROLL_LEFT
                | INSPECT_ACTION_FORMULA_SCROLL_RIGHT
                | INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER
        ) || decode_formula_diag_index(binding).is_some()
            || decode_formula_completion_index(binding).is_some()
            || decode_formula_template_index(binding).is_some()
    }

    /// Handle Shader DSL text surface click actions (s-1051).
    pub(super) fn handle_shader_text_click(
        &mut self,
        binding: u32,
    ) -> Option<(bool, Option<InspectorAction>)> {
        use super::super::super::binding::{
            action_binding, decode_shader_diag_index, ACTION_SHADER_APPLY, ACTION_SHADER_REVERT,
            ACTION_SHADER_SCROLL_DOWN, ACTION_SHADER_SCROLL_LEFT, ACTION_SHADER_SCROLL_RIGHT,
            ACTION_SHADER_SCROLL_UP, ACTION_SHADER_TEMPLATE_LILTOON, ACTION_SHADER_TEMPLATE_PBS,
            ACTION_SHADER_TEXT_FOCUS, ACTION_SHADER_TOGGLE_DETACH,
        };
        if let Some(diag_idx) = decode_shader_diag_index(binding) {
            let _ = self
                .shader_text
                .jump_to_diagnostic(diag_idx, self.read_only);
            return Some((true, None));
        }
        const FOCUS: u32 = action_binding(ACTION_SHADER_TEXT_FOCUS);
        const APPLY: u32 = action_binding(ACTION_SHADER_APPLY);
        const REVERT: u32 = action_binding(ACTION_SHADER_REVERT);
        const TPL_LIL: u32 = action_binding(ACTION_SHADER_TEMPLATE_LILTOON);
        const TPL_PBS: u32 = action_binding(ACTION_SHADER_TEMPLATE_PBS);
        const DETACH: u32 = action_binding(ACTION_SHADER_TOGGLE_DETACH);
        const UP: u32 = action_binding(ACTION_SHADER_SCROLL_UP);
        const DOWN: u32 = action_binding(ACTION_SHADER_SCROLL_DOWN);
        const LEFT: u32 = action_binding(ACTION_SHADER_SCROLL_LEFT);
        const RIGHT: u32 = action_binding(ACTION_SHADER_SCROLL_RIGHT);
        match binding {
            FOCUS => {
                if let Some(uv) = self.last_hover_uv {
                    self.shader_text.click_editor_at_uv(uv, self.read_only);
                } else {
                    self.shader_text.begin_edit(self.read_only);
                }
                Some((true, None))
            }
            DETACH => {
                self.shader_text.toggle_display_mode();
                if self.shader_text.is_detached_visible() && self.formula_text.is_detached_visible()
                {
                    self.formula_text.toggle_display_mode();
                }
                Some((true, None))
            }
            UP | DOWN | LEFT | RIGHT => {
                let (dl, dc) = match binding {
                    UP => (-3, 0),
                    DOWN => (3, 0),
                    LEFT => (0, -6),
                    _ => (0, 6),
                };
                self.shader_text.on_scroll(dl, dc);
                Some((true, None))
            }
            REVERT => {
                self.shader_text.revert();
                Some((true, None))
            }
            TPL_LIL => {
                let _ = self.shader_text.expand_liltoon_template(self.read_only);
                Some((true, None))
            }
            TPL_PBS => {
                let _ = self.shader_text.expand_pbs_template(self.read_only);
                Some((true, None))
            }
            APPLY => {
                let act = self
                    .shader_text
                    .root_entity_id
                    .map(|root_entity_id| InspectorAction::ApplyShaderText { root_entity_id });
                Some((true, act))
            }
            _ => None,
        }
    }

    /// Returns `true` when clicking `binding` should preserve active Shader text editor focus.
    pub(super) fn keeps_shader_focus_binding(binding: u32) -> bool {
        use super::super::super::binding::{
            action_binding, decode_shader_diag_index, ACTION_SHADER_SCROLL_DOWN,
            ACTION_SHADER_SCROLL_LEFT, ACTION_SHADER_SCROLL_RIGHT, ACTION_SHADER_SCROLL_UP,
            ACTION_SHADER_TEXT_FOCUS, ACTION_SHADER_TOGGLE_DETACH,
        };
        const FOCUS: u32 = action_binding(ACTION_SHADER_TEXT_FOCUS);
        const DETACH: u32 = action_binding(ACTION_SHADER_TOGGLE_DETACH);
        const UP: u32 = action_binding(ACTION_SHADER_SCROLL_UP);
        const DOWN: u32 = action_binding(ACTION_SHADER_SCROLL_DOWN);
        const LEFT: u32 = action_binding(ACTION_SHADER_SCROLL_LEFT);
        const RIGHT: u32 = action_binding(ACTION_SHADER_SCROLL_RIGHT);
        matches!(binding, FOCUS | DETACH | UP | DOWN | LEFT | RIGHT)
            || decode_shader_diag_index(binding).is_some()
    }

    /// Delete one character from the active inline text draft (Node Name or Component `Utf8Text`).
    pub fn on_name_backspace(&mut self) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self.selected_entity_id else {
            self.name_editing = false;
            return;
        };
        if let Some(InspectorDraft::Text {
            entity_id, text, ..
        }) = &mut self.draft
        {
            if *entity_id == eid {
                text.pop();
            }
        }
    }
}
