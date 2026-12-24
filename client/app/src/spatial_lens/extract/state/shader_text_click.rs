//! Shader DSL code editor click routing and focus preservation (s-1051 / s-1063).

#![forbid(unsafe_code)]

use super::super::super::binding::{
    action_binding, decode_shader_completion_index, decode_shader_diag_index,
    decode_shader_template_index, ACTION_SHADER_APPLY, ACTION_SHADER_COMPLETION_TRIGGER,
    ACTION_SHADER_REVERT, ACTION_SHADER_SCROLL_DOWN, ACTION_SHADER_SCROLL_LEFT,
    ACTION_SHADER_SCROLL_RIGHT, ACTION_SHADER_SCROLL_UP, ACTION_SHADER_TEMPLATE_LILTOON,
    ACTION_SHADER_TEMPLATE_PBS, ACTION_SHADER_TEXT_FOCUS, ACTION_SHADER_TOGGLE_DETACH,
};
use super::model::{InspectorAction, SpatialLensState};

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
const COMP_TRIGGER: u32 = action_binding(ACTION_SHADER_COMPLETION_TRIGGER);

impl SpatialLensState {
    /// Handle Shader DSL text surface click actions (s-1051 / s-1063).
    pub(super) fn handle_shader_text_click(
        &mut self,
        binding: u32,
    ) -> Option<(bool, Option<InspectorAction>)> {
        if let Some(diag_idx) = decode_shader_diag_index(binding) {
            let _ = self
                .shader_text
                .jump_to_diagnostic(diag_idx, self.read_only);
            return Some((true, None));
        }
        if let Some(cand_idx) = decode_shader_completion_index(binding) {
            let _ = self
                .shader_text
                .confirm_completion_at(cand_idx, self.read_only);
            return Some((true, None));
        }
        if let Some(tpl_idx) = decode_shader_template_index(binding) {
            let _ = self
                .shader_text
                .insert_template_by_index(tpl_idx, self.read_only);
            return Some((true, None));
        }
        match binding {
            COMP_TRIGGER => {
                let _ = self.shader_text.trigger_completion(self.read_only);
                Some((true, None))
            }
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
        matches!(
            binding,
            FOCUS | DETACH | UP | DOWN | LEFT | RIGHT | COMP_TRIGGER
        ) || decode_shader_diag_index(binding).is_some()
            || decode_shader_completion_index(binding).is_some()
            || decode_shader_template_index(binding).is_some()
    }
}
