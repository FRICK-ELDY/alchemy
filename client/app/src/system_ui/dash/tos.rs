//! Terms-of-Service re-consent page (x014a).
//!
//! Shown when world answered `tos_reconsent_required`. The only agree hit is registered while the
//! prompt is [`TosPhase::Ready`], so a click can never consent to a version that is not on screen.

use super::*;
use crate::tos_gate::{TosPhase, TosPrompt};

/// Label for the agree button: reflects why it is (not) pressable.
fn agree_label(prompt: &TosPrompt) -> &'static str {
    match prompt.phase {
        TosPhase::Ready => "I agree",
        TosPhase::Accepting => "Sending...",
        TosPhase::Pending | TosPhase::Loading => "Loading...",
        TosPhase::Failed => "Unavailable",
    }
}

pub(crate) fn build_tos_reconsent_view(out: &mut AdaptedLayout, state: &DashState) {
    let Some(prompt) = state.tos_reconsent.as_ref() else {
        return;
    };
    let body = page_body_rect(state);
    let (cx, cy0, cw, ch) = (body.x, body.y, body.w, body.h);
    let mut view = PageViewBuilder::new(out);
    let panel = Rect::new(cx, cy0, cw, ch.min(420.0));
    view.push_center_board(state, panel);
    view.with_clip(panel, |view| {
        let inner_w = (cw - 48.0).max(120.0);
        view.push_label(
            Rect::new(cx + 24.0, cy0 + 16.0, inner_w, 24.0),
            "Terms of Service updated",
            TEXT,
            2.5,
        );
        if !prompt.notice.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, cy0 + 52.0, inner_w, 20.0),
                &prompt.notice,
                MUTED,
                1.2,
            );
        }
        if let Some(info) = prompt.info.as_ref() {
            view.push_label(
                Rect::new(cx + 24.0, cy0 + 88.0, inner_w, 22.0),
                format!("Version: {}", info.tos_version),
                TEXT,
                1.5,
            );
            view.push_label(
                Rect::new(cx + 24.0, cy0 + 116.0, inner_w, 22.0),
                format!("Read: {}", info.tos_url),
                ACCENT,
                1.2,
            );
        }
        view.push_label(
            Rect::new(cx + 24.0, cy0 + 152.0, inner_w, 36.0),
            "Agreeing records consent to the version shown above only. Then join the room again.",
            MUTED,
            1.0,
        );

        let btn_y = cy0 + 204.0;
        let agree_w = inner_w.min(220.0);
        let agree = Rect::new(cx + 24.0, btn_y, agree_w, 48.0);
        let can_accept = prompt.can_accept();
        let agree_base = if can_accept { ACCENT } else { BTN };
        view.push_control(
            agree,
            state.interact(WidgetId::TosReconsentAgree, agree_base),
        );
        view.push_label(
            Rect::new(agree.x + 16.0, btn_y + 14.0, agree_w - 32.0, 22.0),
            agree_label(prompt),
            TEXT,
            2.0,
        );
        if can_accept {
            view.register_hit(WidgetId::TosReconsentAgree, agree);
        }

        let close_w = (inner_w - agree_w - 12.0).clamp(0.0, 160.0);
        if close_w >= 60.0 {
            let close = Rect::new(agree.x + agree_w + 12.0, btn_y, close_w, 48.0);
            view.push_control(close, state.interact(WidgetId::TosReconsentClose, BTN));
            view.push_label(
                Rect::new(close.x + 16.0, btn_y + 14.0, close_w - 32.0, 22.0),
                "Not now",
                TEXT,
                2.0,
            );
            view.register_hit(WidgetId::TosReconsentClose, close);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tos_gate::TosInfo;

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
        s.tos_reconsent = Some(p);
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
            let p = s.tos_reconsent.as_mut().expect("prompt");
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
    fn overlay_kind_prefers_the_prompt_when_logged_in() {
        let mut s = ready_state();
        s.home_logged_in_as = Some("alice".into());
        assert_eq!(page_overlay_kind(&s), Some(PageOverlayKind::TosReconsent));
        s.tos_reconsent = None;
        assert_ne!(page_overlay_kind(&s), Some(PageOverlayKind::TosReconsent));
    }
}
