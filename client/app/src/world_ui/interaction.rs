//! Local volatile UIX interaction state (`Slider` drag preview + `ScrollRect` local offsets)
//! and single-Commit generation on release / discrete click (s-868).
//!
//! Guarantees:
//! - Dragging a `Slider` updates only local volatile preview state (`0` network sends per drag
//!   frame) and emits at most one [`WorldUiCommit::SliderValue`] on release when the value changed.
//! - Scrolling a `ScrollRect` (wheel or drag) mutates only local per-client offsets (`0` network
//!   bytes) bounded by [`MAX_TRACKED_SCROLL_RECTS`].
//! - Discrete `Button` / `Checkbox` activations build a single [`WorldUiCommit`] carrying CAS
//!   precondition hashes (`expected_hash`).
//!
//! Non-guarantees:
//! - Network transport I/O (see [`super::hit::publish_world_ui_commit`]).
//! - Synchronizing scroll position across peers.

use std::collections::BTreeMap;

use alchemy_protocol::{
    edit_field_id, encode_bool_u8, field_value_hash, hash_f32, hash_flags, UNSET_FIELD_HASH,
};
use alchemy_shared_sim::{ComponentId, EntityId, PropValue, SceneStore};

use super::bake::WorldUiWidgetKind;
use super::hit::WorldUiHit;
use super::layout::{read_text_field_spec_by_cid, SliderDirection, UiRectPx};
use super::text_field::TextFieldEditState;

/// Maximum number of `ScrollRect` local offsets retained in memory (DoS / churn ceiling).
const MAX_TRACKED_SCROLL_RECTS: usize = 128;

/// Single discrete network commit emitted by world-space UIX interaction (s-868).
#[derive(Clone, Debug, PartialEq)]
pub enum WorldUiCommit {
    /// Increment `Button.UI_BUTTON_PULSE` with CAS precondition.
    ButtonPulse {
        entity_id: EntityId,
        component_id: ComponentId,
        next_pulse: u32,
        expected_hash: Vec<u8>,
    },
    /// Toggle `Checkbox.CHECKBOX_CHECKED` with CAS precondition.
    CheckboxToggle {
        entity_id: EntityId,
        component_id: ComponentId,
        next_checked: bool,
        expected_hash: Vec<u8>,
    },
    /// Commit final `Slider.SLIDER_VALUE` on drag release with press-time CAS precondition.
    SliderValue {
        entity_id: EntityId,
        component_id: ComponentId,
        value: f32,
        expected_hash: Vec<u8>,
    },
    /// Commit sanitized `TextField.TEXT_FIELD_TEXT` on Enter / blur with CAS precondition (s-1119).
    TextFieldValue {
        entity_id: EntityId,
        component_id: ComponentId,
        text: String,
        expected_hash: Vec<u8>,
    },
}

/// Active local volatile `Slider` drag state (0 network sends while active).
#[derive(Clone, Debug, PartialEq)]
struct ActiveSliderDrag {
    canvas_entity_id: EntityId,
    entity_id: EntityId,
    component_id: ComponentId,
    rect: UiRectPx,
    min: f32,
    max: f32,
    whole_numbers: bool,
    direction: SliderDirection,
    initial_value: f32,
    preview_value: f32,
    expected_hash: Vec<u8>,
}

/// Active local volatile `ScrollRect` drag state (XR / pointer drag scrolling).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveScrollDrag {
    canvas_entity_id: EntityId,
    component_id: ComponentId,
    horizontal: bool,
    vertical: bool,
    viewport_w: f32,
    viewport_h: f32,
    content_w: f32,
    content_h: f32,
    sensitivity: f32,
    start_uv: [f32; 2],
    start_offset: [f32; 2],
}

/// Per-client volatile UIX interaction state shared by Desktop and XR surfaces (s-868).
#[derive(Clone, Debug, Default)]
pub struct WorldUiVolatileState {
    scroll_offsets: BTreeMap<ComponentId, [f32; 2]>,
    active_slider: Option<ActiveSliderDrag>,
    active_scroll: Option<ActiveScrollDrag>,
    /// Local volatile `TextField` edit state (caret, selection, IME preedit · s-1119).
    text_field: TextFieldEditState,
    /// Monotonic revision bumped whenever local scroll offsets change.
    scroll_rev: u64,
    /// Monotonic revision bumped whenever local slider preview changes.
    slider_rev: u64,
    /// Monotonic revision bumped whenever local `TextField` edit state changes (s-1119).
    text_field_rev: u64,
}

impl WorldUiVolatileState {
    /// Create empty volatile interaction state.
    pub fn new() -> Self {
        Self {
            active_slider: None,
            active_scroll: None,
            scroll_offsets: BTreeMap::new(),
            scroll_rev: 0,
            slider_rev: 0,
            text_field: TextFieldEditState::new(),
            text_field_rev: 0,
        }
    }

    /// Borrow all local `ScrollRect` offsets.
    #[inline]
    pub fn scroll_offsets(&self) -> &BTreeMap<ComponentId, [f32; 2]> {
        &self.scroll_offsets
    }

    /// Current local offset for a `ScrollRect` component (`[0.0, 0.0]` when unset).
    #[inline]
    pub fn scroll_offset(&self, component_id: ComponentId) -> [f32; 2] {
        self.scroll_offsets
            .get(&component_id)
            .copied()
            .unwrap_or([0.0, 0.0])
    }

    /// Active `(slider_component_id, preview_value)` when a local slider drag is in progress.
    #[inline]
    pub fn slider_preview(&self) -> Option<(ComponentId, f32)> {
        self.active_slider
            .as_ref()
            .map(|d| (d.component_id, d.preview_value))
    }

    /// Active drag canvas `EntityId` (for continuous UV tracking on the same canvas).
    #[inline]
    pub fn active_drag_canvas(&self) -> Option<EntityId> {
        self.active_slider
            .as_ref()
            .map(|d| d.canvas_entity_id)
            .or_else(|| self.active_scroll.map(|d| d.canvas_entity_id))
    }

    /// True while a `Slider` or `ScrollRect` drag is active.
    #[inline]
    pub fn is_dragging(&self) -> bool {
        self.active_slider.is_some() || self.active_scroll.is_some()
    }

    /// Revision triple `(scroll_rev, slider_rev, text_field_rev)` for dirty gating in `UixEngine`.
    #[inline]
    pub(crate) fn revision_triple(&self) -> (u64, u64, u64) {
        (self.scroll_rev, self.slider_rev, self.text_field_rev)
    }

    /// Borrow local volatile `TextField` edit state (s-1119).
    #[inline]
    pub fn text_field(&self) -> &TextFieldEditState {
        &self.text_field
    }

    /// Mutably borrow local volatile `TextField` edit state and mark it dirty (s-1119).
    #[inline]
    pub fn text_field_mut(&mut self) -> &mut TextFieldEditState {
        self.text_field_rev = self.text_field_rev.wrapping_add(1);
        &mut self.text_field
    }

    /// Focus a `TextField` component from the current `SceneStore` snapshot (s-1119).
    pub fn focus_text_field(
        &mut self,
        scene: &SceneStore,
        canvas_entity_id: EntityId,
        entity_id: EntityId,
        cid: ComponentId,
    ) {
        let s = read_text_field_spec_by_cid(scene, cid);
        self.text_field.focus(
            canvas_entity_id, entity_id, cid, &s.text, s.max_chars, s.is_password, s.read_only,
        );
        self.text_field_rev = self.text_field_rev.wrapping_add(1);
    }

    /// Blur the currently focused `TextField` and build a commit if text changed (s-1119).
    pub fn blur_text_field(&mut self, scene: &SceneStore) -> Option<WorldUiCommit> {
        let commit = self.build_text_field_commit(scene);
        if self.text_field.blur() {
            self.text_field_rev = self.text_field_rev.wrapping_add(1);
        }
        commit
    }

    /// Build a [`WorldUiCommit::TextFieldValue`] when the focused buffer differs from `scene` (s-1119).
    pub fn build_text_field_commit(&self, scene: &SceneStore) -> Option<WorldUiCommit> {
        self.text_field.build_commit(scene)
    }

    /// Cancel any in-flight local drag without emitting a network commit.
    pub fn cancel_drags(&mut self) {
        if self.active_slider.take().is_some() {
            self.slider_rev = self.slider_rev.wrapping_add(1);
        }
        self.active_scroll = None;
    }

    /// Build a discrete [`WorldUiCommit`] for a clicked `Button` or `Checkbox`.
    /// Returns `None` for non-discrete widgets (`Slider`, `ScrollRect`, `InteractionBlock`).
    pub fn build_click_commit(scene: &SceneStore, hit: &WorldUiHit) -> Option<WorldUiCommit> {
        match hit.kind {
            WorldUiWidgetKind::Button { .. } => {
                let (cur, expected_hash) = match scene
                    .component_property(hit.component_id, edit_field_id::UI_BUTTON_PULSE)
                {
                    Some(PropValue::U32(v)) => (*v, hash_flags(*v).to_vec()),
                    _ => (0, UNSET_FIELD_HASH.to_vec()),
                };
                Some(WorldUiCommit::ButtonPulse {
                    entity_id: hit.entity_id,
                    component_id: hit.component_id,
                    next_pulse: cur.wrapping_add(1),
                    expected_hash,
                })
            }
            WorldUiWidgetKind::Checkbox { .. } => {
                let (cur, expected_hash) = match scene
                    .component_property(hit.component_id, edit_field_id::CHECKBOX_CHECKED)
                {
                    Some(PropValue::Bool(b)) => {
                        (*b, field_value_hash(&encode_bool_u8(*b)).to_vec())
                    }
                    _ => (false, UNSET_FIELD_HASH.to_vec()),
                };
                Some(WorldUiCommit::CheckboxToggle {
                    entity_id: hit.entity_id,
                    component_id: hit.component_id,
                    next_checked: !cur,
                    expected_hash,
                })
            }
            _ => None,
        }
    }

    /// Start a local volatile `Slider` drag on press (0 network sends).
    /// Returns `true` if `hit` was a `Slider` and drag started.
    pub fn begin_slider_drag(
        &mut self,
        scene: &SceneStore,
        hit: &WorldUiHit,
        uv: [f32; 2],
    ) -> bool {
        let WorldUiWidgetKind::Slider {
            min,
            max,
            whole_numbers,
            direction,
            ..
        } = hit.kind
        else {
            return false;
        };
        let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
        let (initial_value, expected_hash) =
            match scene.component_property(hit.component_id, edit_field_id::SLIDER_VALUE) {
                Some(PropValue::F32(v)) if v.is_finite() => {
                    let clamped = v.clamp(lo, hi);
                    let eff = if whole_numbers {
                        clamped.round().clamp(lo, hi)
                    } else {
                        clamped
                    };
                    (eff, hash_f32(*v).to_vec())
                }
                _ => {
                    let def = 0.0_f32.clamp(lo, hi);
                    let eff = if whole_numbers {
                        def.round().clamp(lo, hi)
                    } else {
                        def
                    };
                    (eff, UNSET_FIELD_HASH.to_vec())
                }
            };
        let preview_value = compute_slider_value(hit.rect, direction, min, max, whole_numbers, uv);
        self.active_slider = Some(ActiveSliderDrag {
            canvas_entity_id: hit.canvas_entity_id,
            entity_id: hit.entity_id,
            component_id: hit.component_id,
            rect: hit.rect,
            min,
            max,
            whole_numbers,
            direction,
            initial_value,
            preview_value,
            expected_hash,
        });
        self.slider_rev = self.slider_rev.wrapping_add(1);
        true
    }

    /// Update active `Slider` local preview value from current canvas UV (0 network sends).
    /// Returns `true` if the local preview value changed.
    pub fn update_slider_drag(&mut self, uv: [f32; 2]) -> bool {
        let Some(drag) = self.active_slider.as_mut() else {
            return false;
        };
        let next = compute_slider_value(
            drag.rect,
            drag.direction,
            drag.min,
            drag.max,
            drag.whole_numbers,
            uv,
        );
        if (next - drag.preview_value).abs() > 1e-6 {
            drag.preview_value = next;
            self.slider_rev = self.slider_rev.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Finish an active `Slider` drag on release, returning a single [`WorldUiCommit::SliderValue`]
    /// if the final value differs from the press-time value.
    pub fn end_slider_drag(&mut self) -> Option<WorldUiCommit> {
        let drag = self.active_slider.take()?;
        self.slider_rev = self.slider_rev.wrapping_add(1);
        if (drag.preview_value - drag.initial_value).abs() <= 1e-6 {
            return None;
        }
        Some(WorldUiCommit::SliderValue {
            entity_id: drag.entity_id,
            component_id: drag.component_id,
            value: drag.preview_value,
            expected_hash: drag.expected_hash,
        })
    }

    /// Start a local volatile `ScrollRect` drag on press (0 network sends).
    pub fn begin_scroll_drag(&mut self, hit: &WorldUiHit, uv: [f32; 2]) -> bool {
        let WorldUiWidgetKind::ScrollRect {
            horizontal,
            vertical,
            content_w,
            content_h,
            sensitivity,
        } = hit.kind
        else {
            return false;
        };
        let start_offset = self.scroll_offset(hit.component_id);
        self.active_scroll = Some(ActiveScrollDrag {
            canvas_entity_id: hit.canvas_entity_id,
            component_id: hit.component_id,
            horizontal,
            vertical,
            viewport_w: hit.rect.w,
            viewport_h: hit.rect.h,
            content_w,
            content_h,
            sensitivity,
            start_uv: uv,
            start_offset,
        });
        true
    }

    /// Update active `ScrollRect` local offset from current canvas UV (0 network sends).
    pub fn update_scroll_drag(&mut self, uv: [f32; 2]) -> bool {
        let Some(drag) = self.active_scroll else {
            return false;
        };
        if !uv[0].is_finite() || !uv[1].is_finite() {
            return false;
        }
        let dx = (drag.start_uv[0] - uv[0]) * drag.sensitivity;
        let dy = (drag.start_uv[1] - uv[1]) * drag.sensitivity;
        self.set_clamped_scroll_offset(
            drag.component_id,
            drag.start_offset[0] + dx,
            drag.start_offset[1] + dy,
            drag.horizontal,
            drag.vertical,
            drag.viewport_w,
            drag.viewport_h,
            drag.content_w,
            drag.content_h,
        )
    }

    /// Finish an active `ScrollRect` drag (0 network sends).
    pub fn end_scroll_drag(&mut self) {
        self.active_scroll = None;
    }

    /// Apply a local 2D scroll wheel delta (virtual px) to a `ScrollRect` (0 network sends).
    #[allow(clippy::too_many_arguments)]
    pub fn scroll_by(
        &mut self,
        component_id: ComponentId,
        delta_x: f32,
        delta_y: f32,
        horizontal: bool,
        vertical: bool,
        viewport_w: f32,
        viewport_h: f32,
        content_w: f32,
        content_h: f32,
        sensitivity: f32,
    ) -> bool {
        if !delta_x.is_finite() || !delta_y.is_finite() || !sensitivity.is_finite() {
            return false;
        }
        let cur = self.scroll_offset(component_id);
        self.set_clamped_scroll_offset(
            component_id,
            cur[0] + delta_x * sensitivity,
            cur[1] + delta_y * sensitivity,
            horizontal,
            vertical,
            viewport_w,
            viewport_h,
            content_w,
            content_h,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn set_clamped_scroll_offset(
        &mut self,
        component_id: ComponentId,
        next_x: f32,
        next_y: f32,
        horizontal: bool,
        vertical: bool,
        viewport_w: f32,
        viewport_h: f32,
        content_w: f32,
        content_h: f32,
    ) -> bool {
        let max_x = if horizontal && content_w.is_finite() && viewport_w.is_finite() {
            (content_w - viewport_w).max(0.0)
        } else {
            0.0
        };
        let max_y = if vertical && content_h.is_finite() && viewport_h.is_finite() {
            (content_h - viewport_h).max(0.0)
        } else {
            0.0
        };
        let clamped_x = if next_x.is_finite() { next_x.clamp(0.0, max_x) } else { 0.0 };
        let clamped_y = if next_y.is_finite() { next_y.clamp(0.0, max_y) } else { 0.0 };
        let prev = self.scroll_offset(component_id);
        if (clamped_x - prev[0]).abs() <= 1e-4 && (clamped_y - prev[1]).abs() <= 1e-4 {
            return false;
        }
        if !self.scroll_offsets.contains_key(&component_id)
            && self.scroll_offsets.len() >= MAX_TRACKED_SCROLL_RECTS
        {
            if let Some(&first_key) = self.scroll_offsets.keys().next() {
                self.scroll_offsets.remove(&first_key);
            }
        }
        self.scroll_offsets.insert(component_id, [clamped_x, clamped_y]);
        self.scroll_rev = self.scroll_rev.wrapping_add(1);
        true
    }
}

/// Map a canvas-space UV point onto a `Slider` value in `[min, max]`.
pub fn compute_slider_value(
    rect: UiRectPx,
    direction: SliderDirection,
    min: f32,
    max: f32,
    whole_numbers: bool,
    uv: [f32; 2],
) -> f32 {
    if !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    if !uv[0].is_finite() || !uv[1].is_finite() {
        return lo;
    }
    let norm = match direction {
        SliderDirection::Horizontal if rect.w > 1e-4 => ((uv[0] - rect.x) / rect.w).clamp(0.0, 1.0),
        SliderDirection::Vertical if rect.h > 1e-4 => {
            (1.0 - (uv[1] - rect.y) / rect.h).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };
    let raw = lo + (hi - lo) * norm;
    if whole_numbers { raw.round().clamp(lo, hi) } else { raw.clamp(lo, hi) }
}
