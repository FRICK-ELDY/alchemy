//! Dash UIX layer builder (`DashLayerBuilder`) with clip scopes and G0 glass helpers.
//!
//! Guarantees:
//! - One `PaintPrim` + `DrawMeta` + `PrimRange` per emitted draw command with contiguous keys.
//! - Scissor clip scopes via [`Self::with_clip`] clip both visuals and hit targets identically.
//! - Skips empty / whitespace-only labels and clipped-out rects.
//!
//! Non-guarantees:
//! - Direct GPU upload or network state mutation.

use alchemy_ui_core::{NodeKey, PaintExtra, PaintKind, PaintPrim, PrimRange};

use crate::spatial_lens::glass::{
    card_payload, card_selected_payload, control_payload, select_ring_border_packed, shell_payload,
    TEXT as GLASS_TEXT,
};

use super::super::super::layout::{Color, Rect, WidgetId};
use super::super::super::paint::{to_ui_color, DrawMeta, LabelRun, LabelText};
use super::super::{
    field_value, shell_border_packed, DashState, HomeField, BG, DANGER, DEFAULT_SESSION_NAME,
    FIELD, FIELD_FOCUS, FIELD_SELECT, MUTED, TEXT,
};
use super::model::{rect_xywh, DashHit, DashLayer};

/// Builder for a single Dash UIX logical layer (`chrome` / `hud` / `page` / `popup`).
pub(crate) struct DashLayerBuilder<'a> {
    out: &'a mut DashLayer,
    clip: Option<Rect>,
    next_key: u32,
}

impl<'a> DashLayerBuilder<'a> {
    pub(crate) fn new(out: &'a mut DashLayer) -> Self {
        out.clear();
        Self {
            out,
            clip: None,
            next_key: 0,
        }
    }

    fn next_key(&mut self) -> NodeKey {
        let key = NodeKey::new(self.next_key);
        self.next_key = self.next_key.saturating_add(1);
        key
    }

    pub(crate) fn push_rect(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(rect, color, None, None);
    }

    pub(crate) fn push_rect_styled(
        &mut self,
        rect: Rect,
        color: Color,
        rounded_payload: Option<[u32; 4]>,
        border_rgba: Option<u32>,
    ) {
        let Some(rect) = self.clip_rect(rect) else {
            return;
        };
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        let ui_color = to_ui_color(color);
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: rect_xywh(rect),
            color: ui_color,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: ui_color,
        });
        self.out.paint.extras.push(PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            rounded_payload,
            border_rgba,
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    pub(crate) fn push_label(
        &mut self,
        rect: Rect,
        text: impl Into<String>,
        color: Color,
        scale: f32,
    ) {
        let Some(rect) = self.clip_rect(rect) else {
            return;
        };
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        let ui_color = to_ui_color(color);
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect: rect_xywh(rect),
            color: ui_color,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: ui_color,
        });
        self.out.paint.extras.push(PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            label: Some(LabelRun {
                text: LabelText::Owned(text),
                scale,
            }),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    pub(crate) fn push_icon(&mut self, rect: Rect, name: &'static str) {
        let t = GLASS_TEXT.rgba;
        self.push_icon_colored(rect, name, Color::rgba(t[0], t[1], t[2], t[3]));
    }

    pub(crate) fn push_icon_colored(&mut self, rect: Rect, name: &'static str, color: Color) {
        let Some(rect) = self.clip_rect(rect) else {
            return;
        };
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        let ui_color = to_ui_color(color);
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect: rect_xywh(rect),
            color: ui_color,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: ui_color,
        });
        self.out.paint.extras.push(PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            icon: Some(name),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// Dynamic catalog thumbnail quad sampled from `@binding(8)` `thumbnail_atlas` (s-992).
    pub(crate) fn push_thumbnail(&mut self, rect: Rect, uv: [f32; 4]) {
        let Some(rect) = self.clip_rect(rect) else {
            return;
        };
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: rect_xywh(rect),
            color: GLASS_TEXT,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: GLASS_TEXT,
        });
        self.out.paint.extras.push(PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            thumbnail_uv: Some(uv),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    pub(crate) fn register_hit(&mut self, widget: WidgetId, rect: Rect) {
        let Some(rect) = self.clip_rect(rect) else {
            return;
        };
        self.out.hits.push(DashHit {
            widget,
            rect: rect_xywh(rect),
        });
    }

    pub(crate) fn with_clip(&mut self, clip: Rect, f: impl FnOnce(&mut Self)) {
        let prev = self.clip;
        self.clip = Some(clip);
        f(self);
        self.clip = prev;
    }

    /// G0 outer shell board (radius xl / soft glow · x0135).
    pub(crate) fn push_shell(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(shell_payload(false)),
            Some(shell_border_packed()),
        );
    }

    /// Center content board: shell when floating chrome, else flat fill (x0142).
    pub(crate) fn push_center_board(&mut self, state: &DashState, rect: Rect) {
        if state.connection.shell.float_chrome_bars() {
            self.push_shell(rect, BG);
        } else {
            self.push_rect(rect, Color::rgba(0.12, 0.13, 0.16, 1.0));
        }
    }

    /// G0 card panel (radius 8 / border 1 · x0130).
    pub(crate) fn push_card(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(card_payload()),
            Some(shell_border_packed()),
        );
    }

    /// G0 card with selection edge (cyan border · x0130).
    #[allow(dead_code)]
    pub(crate) fn push_card_selected(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(card_selected_payload()),
            Some(select_ring_border_packed()),
        );
    }

    /// G0 control / field / button (radius 6 / border 1 · x0130).
    pub(crate) fn push_control(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(
            rect,
            color,
            Some(control_payload()),
            Some(shell_border_packed()),
        );
    }

    /// Home / Settings / Room text fields (G0 control · x0131).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_field(
        &mut self,
        state: &DashState,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        field: HomeField,
        id: WidgetId,
    ) -> f32 {
        let h = 40.0;
        let field_err = state.home_field_error_for(field);
        self.push_label(Rect::new(x, y, w, 16.0), label, MUTED, 1.0);
        let r = Rect::new(x, y + 16.0, w, h);
        let focused = state.connection.home_focus == Some(field);
        let selected = focused && state.connection.field_select_all;
        let base = if selected {
            FIELD_SELECT
        } else if focused {
            FIELD_FOCUS
        } else if field_err.is_some() {
            Color::rgba(0.42, 0.22, 0.22, 1.0)
        } else {
            FIELD
        };
        self.push_control(r, state.interact(id, base));
        // P0-1: secret fields must never paint or retain IME preedit.
        let mut shown = field_value(state, field);
        if focused && !field.is_secret() && !state.connection.ime_preedit_paint.is_empty() {
            shown.push_str(&state.connection.ime_preedit_paint);
        }
        let placeholder_text = match field {
            HomeField::Birthday => Some("YYYY-MM-DD"),
            HomeField::SessionName => Some(DEFAULT_SESSION_NAME),
            _ => None,
        };
        let placeholder = placeholder_text.is_some() && shown.is_empty() && !focused;
        if shown.is_empty() {
            shown = if focused {
                "_".into()
            } else {
                placeholder_text.unwrap_or("").into()
            };
        } else if focused && !selected {
            shown.push('_');
        }
        let color = if placeholder { MUTED } else { TEXT };
        self.push_label(
            Rect::new(x + 10.0, y + 26.0, w - 20.0, 20.0),
            &shown,
            color,
            1.5,
        );
        self.register_hit(id, r);
        let mut next_y = y + 16.0 + h + 10.0;
        if let Some(err) = field_err {
            self.push_label(Rect::new(x, next_y - 2.0, w, 12.0), err, DANGER, 0.85);
            next_y += 14.0;
        }
        next_y
    }

    fn clip_rect(&self, rect: Rect) -> Option<Rect> {
        match self.clip {
            Some(clip) => rect.intersect(clip),
            None => Some(rect),
        }
    }
}
