//! Frame state ([`UiFrame`]), builder core ([`UiBuilder`]), and low-level paint emitters.

use crate::color::Color;
use crate::interaction::InteractionState;
use crate::node::NodeKey;
use crate::paint::{
    ControlRole, HitList, HitRect, PaintExtra, PaintKind, PaintList, PaintPrim, PrimRange,
};
use crate::resp::PanelSize;
use crate::style::{Align, ButtonVariant, Justify, TextColor, TextSize};
use crate::text::TextShaper;
use crate::theme::{ColorRoles, Theme};
use crate::tween::TweenTable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Axis {
    Vertical,
    Horizontal,
}

/// Explicit field geometry for [`UiBuilder::field_sized`] (keeps that API under clippy's arity cap).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldSize {
    /// `None` = fill from parent row/column rules (same as [`UiBuilder::field`]).
    pub width: Option<f32>,
    pub height: f32,
}

impl FieldSize {
    #[inline]
    pub const fn height(height: f32) -> Self {
        Self {
            width: None,
            height,
        }
    }

    #[inline]
    pub const fn exact(width: f32, height: f32) -> Self {
        Self {
            width: Some(width),
            height,
        }
    }
}

pub(super) struct RectSpec {
    pub(super) key: NodeKey,
    pub(super) rect: [f32; 4],
    pub(super) color: Color,
    pub(super) radius_dp: f32,
    pub(super) border_dp: f32,
    pub(super) hit: bool,
    pub(super) interactive_control: bool,
}

pub(super) struct StackFrame {
    pub(super) axis: Axis,
    pub(super) origin: [f32; 2],
    pub(super) cursor: f32,
    pub(super) cross_max: f32,
    pub(super) gap: f32,
    pub(super) pad_x: f32,
    pub(super) pad_y: f32,
    pub(super) items: Align,
    pub(super) justify: Justify,
    /// Fixed main-axis size when set (e.g. bar height / w_full width).
    pub(super) fixed_main: Option<f32>,
    pub(super) fixed_cross: Option<f32>,
    /// Child boxes recorded for justify-between / center.
    pub(super) child_mains: Vec<f32>,
    pub(super) child_crosses: Vec<f32>,
    /// Exclusive end indices in paint.prims after each child (for per-child shifts).
    pub(super) child_paint_ends: Vec<usize>,
    /// Exclusive end indices in hits.rects after each child.
    pub(super) child_hit_ends: Vec<usize>,
    /// Start index in paint.prims when this frame opened (children only; exclude chrome bg).
    pub(super) paint_start: usize,
    /// Start index in hits.rects when this frame opened.
    pub(super) hit_start: usize,
    pub(super) key: NodeKey,
}

/// Persistent frame state owned by the host across ticks.
#[derive(Debug)]
pub struct UiFrame {
    pub theme: Theme,
    pub interaction: InteractionState,
    pub tweens: TweenTable,
    pub paint: PaintList,
    pub hits: HitList,
}

impl UiFrame {
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            interaction: InteractionState::default(),
            tweens: TweenTable::default(),
            paint: PaintList::default(),
            hits: HitList::default(),
        }
    }

    /// Patch interactive control fills and focus rings from current [`InteractionState`].
    ///
    /// Call after [`InteractionState::apply_pointer`] when it returns true.
    /// Does not re-run `view` (foundation §4).
    ///
    /// Distinguishes Idle / Hover / Press / Focus per [`ControlRole`]:
    /// - Press takes precedence over Hover (Primary → `accent_press`, Neutral → `control_press`,
    ///   Danger → darkened `control_danger`, Ghost → translucent `control_press`).
    /// - Hover retints Primary → `accent_hot`, Neutral → `control_hot`, Danger → lightened
    ///   `control_danger`, Ghost → translucent `control_hot`.
    /// - Focus adds `focus_ring` border color + `border_2_dp` thickness (restoring idle border
    ///   when focus leaves).
    ///
    /// Walks [`PaintList::ranges`] (not a flat prim scan). Within each range only
    /// prims whose `key` equals the range key are updated, so nested parent spans
    /// do not retint children twice.
    ///
    /// - `None` — update every interactive control range (safe fallback).
    /// - `Some(keys)` — only those keys; **`Some(&[])` is a no-op** (unlike a bare
    ///   empty slice meaning “all”). Prefer
    ///   [`InteractionState::take_retint_keys`] for the `Some` path.
    pub fn resolve_interactive_colors(&mut self, keys: Option<&[NodeKey]>) {
        let hover = self.interaction.hover;
        let press = self.interaction.press;
        let focus = self.interaction.focus;
        let colors = &self.theme.colors;
        let focus_border_dp = self.theme.border_2_dp;
        self.paint.sync_state_sidecars();
        for range in &self.paint.ranges {
            if let Some(filter) = keys {
                if !filter.contains(&range.key) {
                    continue;
                }
            }
            let start = range.start as usize;
            let end = (range.start + range.count) as usize;
            let end = end.min(self.paint.prims.len());
            let start = start.min(end);
            for i in start..end {
                let p = &mut self.paint.prims[i];
                if p.key != range.key || !p.interactive_control || p.kind != PaintKind::Rect {
                    continue;
                }
                let role = self.paint.control_roles[i];
                p.color = if press == Some(p.key) {
                    resolve_press_color(role, p.base_color, colors)
                } else if hover == Some(p.key) {
                    resolve_hover_color(role, p.base_color, colors)
                } else {
                    p.base_color
                };
                if focus == Some(p.key) {
                    self.paint.border_colors[i] = Some(colors.focus_ring);
                    p.border_dp = focus_border_dp;
                } else {
                    self.paint.border_colors[i] = None;
                    p.border_dp = self.paint.base_border_dp[i];
                }
            }
        }
    }
}

#[inline]
fn resolve_hover_color(role: ControlRole, base: Color, colors: &ColorRoles) -> Color {
    match role {
        ControlRole::Primary => colors.accent_hot,
        ControlRole::Danger => base.with_state_layer(0.14),
        ControlRole::Ghost => colors.control_hot.with_alpha(0.35),
        ControlRole::Neutral | ControlRole::None => colors.control_hot,
    }
}

#[inline]
fn resolve_press_color(role: ControlRole, base: Color, colors: &ColorRoles) -> Color {
    match role {
        ControlRole::Primary => colors.accent_press,
        ControlRole::Danger => base.scaled_rgb(0.72),
        ControlRole::Ghost => colors.control_press.with_alpha(0.55),
        ControlRole::Neutral | ControlRole::None => colors.control_press,
    }
}

/// Horizontal advance for a text run (matches [`super::fluent::TextCall::show`] ink padding).
#[inline]
pub(super) fn text_ink_advance(metrics_width: f32) -> f32 {
    (metrics_width * 1.12).max(metrics_width + 4.0)
}

/// Ephemeral builder borrowed for one `view` pass.
pub struct UiBuilder<'a> {
    pub(super) theme: &'a Theme,
    pub(super) panel: PanelSize,
    now_ms: u64,
    #[allow(dead_code)] // reserved for focus rings / tween kicks in later slices
    interaction: &'a InteractionState,
    #[allow(dead_code)] // reserved for structure-change crossfades
    tweens: &'a mut TweenTable,
    pub(super) shaper: &'a mut dyn TextShaper,
    pub(super) paint: &'a mut PaintList,
    pub(super) hits: &'a mut HitList,
    pub(super) stack: Vec<StackFrame>,
    /// Remaining width budget for buttons inside a list-row trail (None = uncapped).
    pub(super) button_cap_remaining: Option<f32>,
    /// True after the first capped button in the current trail (inserts gap).
    pub(super) button_cap_started: bool,
}

impl<'a> UiBuilder<'a> {
    pub fn begin(
        frame: &'a mut UiFrame,
        panel: PanelSize,
        now_ms: u64,
        shaper: &'a mut dyn TextShaper,
    ) -> Self {
        frame.paint.clear();
        frame.hits.clear();
        let theme = &frame.theme;
        Self {
            theme,
            panel,
            now_ms,
            interaction: &frame.interaction,
            tweens: &mut frame.tweens,
            shaper,
            paint: &mut frame.paint,
            hits: &mut frame.hits,
            stack: Vec::new(),
            button_cap_remaining: None,
            button_cap_started: false,
        }
    }

    pub fn panel_size(&self) -> PanelSize {
        self.panel
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub fn theme(&self) -> &Theme {
        self.theme
    }

    pub(super) fn space(&self, n: u8) -> f32 {
        if n == 0 {
            0.0
        } else {
            self.theme.space.get(n)
        }
    }

    pub(super) fn text_size_dp(&self, size: TextSize) -> f32 {
        let t = &self.theme.text;
        let raw = match size {
            TextSize::Xs => t.xs,
            TextSize::Sm => t.sm,
            TextSize::Base => t.base,
            TextSize::Lg => t.lg,
            TextSize::Xl => t.xl,
            TextSize::Xxl => t.xxl,
        };
        raw.max(self.theme.density.min_text_dp())
    }

    pub(super) fn text_color(&self, role: TextColor) -> Color {
        let c = &self.theme.colors;
        match role {
            TextColor::Content => c.text,
            TextColor::Muted => c.muted,
            TextColor::Accent => c.accent,
            TextColor::OnAccent => c.on_accent,
            TextColor::Danger => c.danger,
            TextColor::Disabled => c.disabled_text,
        }
    }

    pub(super) fn button_fill(&self, variant: ButtonVariant) -> Color {
        let c = &self.theme.colors;
        match variant {
            ButtonVariant::Primary => c.accent,
            ButtonVariant::Neutral => c.control_idle,
            ButtonVariant::Danger => c.control_danger,
            ButtonVariant::Ghost => Color::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    pub(super) fn button_text_color(&self, variant: ButtonVariant) -> Color {
        match variant {
            ButtonVariant::Primary => self.text_color(TextColor::OnAccent),
            ButtonVariant::Neutral | ButtonVariant::Danger | ButtonVariant::Ghost => {
                self.text_color(TextColor::Content)
            }
        }
    }

    pub(super) fn button_control_role(variant: ButtonVariant) -> ControlRole {
        match variant {
            ButtonVariant::Primary => ControlRole::Primary,
            ButtonVariant::Neutral => ControlRole::Neutral,
            ButtonVariant::Danger => ControlRole::Danger,
            ButtonVariant::Ghost => ControlRole::Ghost,
        }
    }

    pub(super) fn button_radius(&self, variant: ButtonVariant) -> f32 {
        match variant {
            ButtonVariant::Ghost => 0.0,
            _ => self.theme.shell.control_radius,
        }
    }

    pub(super) fn record_range(&mut self, key: NodeKey, start: usize) {
        let count = (self.paint.prims.len() - start) as u32;
        if count > 0 {
            self.paint.ranges.push(PrimRange {
                key,
                start: start as u32,
                count,
            });
        }
    }

    pub(super) fn emit_rect(&mut self, spec: RectSpec) {
        self.emit_rect_with_role(spec, ControlRole::None, None);
    }

    pub(super) fn emit_rect_with_role(
        &mut self,
        spec: RectSpec,
        role: ControlRole,
        border_color: Option<Color>,
    ) {
        self.paint.prims.push(PaintPrim {
            key: spec.key,
            kind: PaintKind::Rect,
            rect: spec.rect,
            color: spec.color,
            radius_dp: spec.radius_dp,
            border_dp: spec.border_dp,
            interactive_control: spec.interactive_control,
            base_color: spec.color,
        });
        self.paint.extras.push(PaintExtra::None);
        self.paint.sync_state_sidecars();
        if let Some(last) = self.paint.control_roles.last_mut() {
            *last = role;
        }
        if let Some(last) = self.paint.border_colors.last_mut() {
            *last = border_color;
        }
        if spec.hit {
            self.hits.rects.push(HitRect {
                key: spec.key,
                rect: spec.rect,
            });
        }
    }

    pub(super) fn emit_glyph_run(
        &mut self,
        key: NodeKey,
        rect: [f32; 4],
        color: Color,
        extra: PaintExtra,
    ) {
        self.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect,
            color,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: color,
        });
        self.paint.extras.push(extra);
    }
}
