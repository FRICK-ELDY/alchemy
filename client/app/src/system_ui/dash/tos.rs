//! Terms-of-Service re-consent page (x014a).
//!
//! Shown when world answered `tos_reconsent_required`. The only agree hit is registered while the
//! prompt is [`TosPhase::Ready`], so a click can never consent to a version that is not on screen.

use super::*;
use crate::api::tos_gate::{TosPhase, TosPrompt};

/// Label for the agree button: reflects why it is (not) pressable.
fn agree_label(prompt: &TosPrompt) -> &'static str {
    match prompt.phase {
        TosPhase::Ready => "I agree",
        TosPhase::Accepting => "Sending...",
        TosPhase::Pending | TosPhase::Loading => "Loading...",
        TosPhase::Failed => "Unavailable",
    }
}

/// Close button rect: beside Agree when it fits, stacked below on narrow layouts (never dropped).
fn close_rect(agree: Rect, inner_w: f32) -> Rect {
    let beside_w = inner_w - agree.w - 12.0;
    if beside_w >= 100.0 {
        Rect::new(
            agree.x + agree.w + 12.0,
            agree.y,
            beside_w.min(160.0),
            agree.h,
        )
    } else {
        Rect::new(agree.x, agree.y + agree.h + 12.0, agree.w, agree.h)
    }
}

fn push_tos_button(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    rect: Rect,
    id: WidgetId,
    base: Color,
) {
    let color = state.interact(id, base);
    if state.tos_control_focus == Some(id) {
        view.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::card_selected_payload()),
            Some(crate::spatial_lens::glass::select_ring_border_packed()),
        );
    } else {
        view.push_control(rect, color);
    }
}

/// Scroll viewport and content height for the ToS re-consent modal (s-979).
pub(crate) fn tos_scroll_metrics(state: &DashState) -> Option<(Rect, f32)> {
    let prompt = state.room.tos_reconsent.as_ref()?;
    let body = page_body_rect(state);
    let pw = body.w.clamp(1.0, 600.0);
    let ph = body.h.clamp(1.0, 420.0);
    let px = body.x + (body.w - pw) * 0.5;
    let py = body.y + (body.h - ph) * 0.35;
    let panel = Rect::new(px, py, pw, ph);
    let pad = 20.0_f32.min(pw * 0.08);
    let inner_w = (panel.w - pad * 2.0 - metrics::SETTINGS_SCROLLBAR_GUTTER).max(1.0);
    let mut h = 18.0 + 32.0;
    if !prompt.notice.is_empty() {
        h += 28.0;
    }
    if prompt.info.is_some() {
        h += 26.0 + 28.0;
    }
    h += 44.0 + 44.0;
    let agree_w = inner_w.min(220.0);
    if inner_w - agree_w - 12.0 < 100.0 {
        h += 12.0 + 44.0;
    }
    h += 18.0;
    Some((panel, h))
}

pub(crate) fn build_tos_reconsent_view(out: &mut AdaptedLayout, state: &DashState) {
    let Some(prompt) = state.room.tos_reconsent.as_ref() else {
        return;
    };
    let Some((panel, content_h)) = tos_scroll_metrics(state) else {
        return;
    };
    let max_scroll = (content_h - panel.h).max(0.0);
    let scroll = state.page_scroll.clamp(0.0, max_scroll);
    let bar = metrics::settings_scrollbar_geom(panel, content_h, scroll);
    let gutter = if bar.is_some() {
        metrics::SETTINGS_SCROLLBAR_GUTTER
    } else {
        0.0
    };

    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, panel);
    view.with_clip(panel, |view| {
        let pad = 20.0_f32.min(panel.w * 0.08);
        let x = panel.x + pad;
        let inner_w = (panel.w - pad * 2.0 - gutter).max(1.0);
        let mut y = panel.y + 18.0 - scroll;

        view.push_label(
            Rect::new(x, y, inner_w, 24.0),
            "Terms of Service updated",
            TEXT,
            2.2,
        );
        y += 32.0;

        if !prompt.notice.is_empty() {
            view.push_label(Rect::new(x, y, inner_w, 20.0), &prompt.notice, MUTED, 1.1);
            y += 28.0;
        }
        if let Some(info) = prompt.info.as_ref() {
            view.push_label(
                Rect::new(x, y, inner_w, 22.0),
                format!("Version: {}", info.tos_version),
                TEXT,
                1.35,
            );
            y += 26.0;
            view.push_label(
                Rect::new(x, y, inner_w, 22.0),
                format!("Read: {}", info.tos_url),
                ACCENT,
                1.1,
            );
            y += 28.0;
        }
        view.push_label(
            Rect::new(x, y, inner_w, 36.0),
            "Agreeing records consent to the version shown above only. Then join the room again.",
            MUTED,
            1.0,
        );
        y += 44.0;

        let agree_w = inner_w.min(220.0);
        let agree = Rect::new(x, y, agree_w, 44.0);
        let can_accept = prompt.can_accept();
        let agree_base = if can_accept { ACCENT } else { BTN };
        push_tos_button(view, state, agree, WidgetId::TosReconsentAgree, agree_base);
        view.push_label(
            Rect::new(
                agree.x + 16.0,
                agree.y + 12.0,
                (agree_w - 32.0).max(0.0),
                20.0,
            ),
            agree_label(prompt),
            TEXT,
            1.5,
        );
        if can_accept {
            view.register_hit(WidgetId::TosReconsentAgree, agree);
        }

        // Close is always reachable: beside Agree when it fits, stacked below on narrow layouts.
        let close = close_rect(agree, inner_w);
        push_tos_button(view, state, close, WidgetId::TosReconsentClose, BTN);
        view.push_label(
            Rect::new(
                close.x + 16.0,
                close.y + 12.0,
                (close.w - 32.0).max(0.0),
                20.0,
            ),
            "Not now",
            TEXT,
            1.5,
        );
        view.register_hit(WidgetId::TosReconsentClose, close);
    });
    if let Some(bar) = bar {
        push_scrollbar(
            &mut view,
            state,
            bar,
            WidgetId::PageScrollTrack,
            WidgetId::PageScrollThumb,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tos_gate::TosInfo;

    fn ready_state() -> DashState {
        let mut s = DashState {
            open: true,
            ..Default::default()
        };
        let mut p = TosPrompt::pending();
        p.show_info(
            TosInfo {
                tos_version: "B".into(),
                tos_url: "https://example.test/terms/B".into(),
            },
            "",
        );
        s.room.tos_reconsent = Some(p);
        s
    }

    fn view_of(state: &DashState) -> AdaptedLayout {
        let mut view = AdaptedLayout::default();
        build_tos_reconsent_view(&mut view, state);
        view
    }

    fn has_hit(view: &AdaptedLayout, id: WidgetId) -> bool {
        view.hits.iter().any(|h| h.widget == id)
    }

    #[test]
    fn prompt_yields_to_settings_and_exit_tabs() {
        use super::super::{page_overlay_kind, DashTab, PageOverlayKind};
        let mut s = ready_state();
        s.connection.home_logged_in_as = Some("alice".into());
        s.tab = DashTab::Home;
        assert!(matches!(
            page_overlay_kind(&s),
            Some(PageOverlayKind::TosReconsent)
        ));
        for tab in [DashTab::Settings, DashTab::Exit] {
            s.tab = tab;
            assert!(!matches!(
                page_overlay_kind(&s),
                Some(PageOverlayKind::TosReconsent)
            ));
        }
    }

    #[test]
    fn agree_hit_exists_only_when_ready() {
        let mut s = ready_state();
        let view = view_of(&s);
        assert!(has_hit(&view, WidgetId::TosReconsentAgree));
        assert!(has_hit(&view, WidgetId::TosReconsentClose));

        for phase in [
            TosPhase::Pending,
            TosPhase::Loading,
            TosPhase::Accepting,
            TosPhase::Failed,
        ] {
            let p = s.room.tos_reconsent.as_mut().expect("prompt");
            p.phase = phase;
            let view = view_of(&s);
            assert!(
                !has_hit(&view, WidgetId::TosReconsentAgree),
                "no agree hit while {phase:?}"
            );
            assert!(has_hit(&view, WidgetId::TosReconsentClose), "close stays");
        }
    }

    #[test]
    fn close_stays_reachable_on_narrow_layouts() {
        let agree = Rect::new(10.0, 200.0, 220.0, 48.0);
        // Wide: beside Agree.
        let wide = close_rect(agree, 600.0);
        assert!(wide.x >= agree.x + agree.w && (wide.y - agree.y).abs() < 1e-3);
        // Narrow: stacked below, never zero-sized or overlapping Agree.
        for inner_w in [0.0, 120.0, 250.0, 300.0] {
            let c = close_rect(agree, inner_w);
            assert!(c.w > 0.0 && c.h > 0.0, "inner_w={inner_w}");
            let overlaps = c.x < agree.x + agree.w
                && c.x + c.w > agree.x
                && c.y < agree.y + agree.h
                && c.y + c.h > agree.y;
            assert!(!overlaps, "inner_w={inner_w}");
        }
    }

    #[test]
    fn overlay_kind_prefers_the_prompt_when_logged_in() {
        let mut s = ready_state();
        s.connection.home_logged_in_as = Some("alice".into());
        assert_eq!(page_overlay_kind(&s), Some(PageOverlayKind::TosReconsent));
        s.room.tos_reconsent = None;
        assert_ne!(page_overlay_kind(&s), Some(PageOverlayKind::TosReconsent));
    }
}
