//! Dash chrome + session-enter overlay paint (x00ff / x011a).
//!
//! Guarantees: Room-tab heal stays single-site inside build_chrome_view;
//! G0 card/control on interactive chrome + Enter modal shell (x0131);
//! Synced is control idle (not Accent CTA · x0134);
//! Step1/Federation use translucent dim wash (not opaque SHELL_FILL · x0135).
//! Step1/Sign in show bottom tabs with Home〜Settings locked (x0139).
//! Non-guarantees: full chrome art redesign; idle transparent tab borders;
//! edge-to-edge BAR / progress / status strips stay flat.

use super::*;
pub(crate) fn build_chrome_view(out: &mut AdaptedLayout, state: &mut DashState) {
    if !state.open {
        out.clear();
        return;
    }
    // Single heal site for stale Room (x00b6). Desktop↔XR chrome dirty is
    // SystemUi::rebuild's job - this path only keeps body + bottom highlight aligned.
    if state.tab == DashTab::Room && !state.room_tab_allowed() {
        state.tab = DashTab::Home;
        state.room_sub_tab = RoomSubTab::Settings;
    }

    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    // PageViewBuilder::new clears `out`.
    let mut view = PageViewBuilder::new(out);

    // Full-canvas backdrop. Step1 / Federation: translucent dim so the floating
    // shell can read as glass over the scene (G0 · x0135). Other shells keep opaque BG.
    let canvas = Rect::new(0.0, 0.0, w, h);
    if matches!(
        state.shell,
        OnboardingShell::Step1Operator | OnboardingShell::Step1FederationStub
    ) {
        view.push_rect(canvas, STEP1_SCENE_DIM);
    } else {
        view.push_rect(canvas, BG);
    }

    debug_assert_eq!(facet_of(WidgetId::Mic), FacetId::Chrome);
    debug_assert!(DashRoot::official_facets().contains(&FacetId::Chrome));
    // Edge-to-edge strip: flat so BG does not peek at corners (x0131).
    view.push_rect(Rect::new(0.0, 0.0, w, TOP_H), BAR);
    let icon = 28.0_f32;
    let mut x = 12.0_f32;
    let iy = (TOP_H - icon) * 0.5;

    if let Some(name) = state.home_logged_in_as.as_ref() {
        let name_w = (name.chars().count() as f32 * 9.0 + 8.0).clamp(48.0, 140.0);
        view.push_label(Rect::new(x, 14.0, name_w, 18.0), name.clone(), TEXT, 1.2);
        x += name_w + 6.0;
        let logout_w = 88.0;
        let logout = Rect::new(x, 8.0, logout_w, TOP_H - 16.0);
        view.push_control(logout, state.interact(WidgetId::ChromeLogout, BTN_DANGER));
        view.push_label(
            Rect::new(logout.x + 10.0, 14.0, logout_w - 20.0, 18.0),
            "Logout",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::ChromeLogout, logout);
        x += logout_w + 12.0;
    } else {
        let login_w = 128.0;
        let login = Rect::new(x, 8.0, login_w, TOP_H - 16.0);
        view.push_control(login, state.interact(WidgetId::ChromeLoginRegister, ACCENT));
        view.push_label(
            Rect::new(login.x + 8.0, 14.0, login_w - 16.0, 18.0),
            "Login / Register",
            TEXT,
            1.0,
        );
        view.register_hit(WidgetId::ChromeLoginRegister, login);
        x += login_w + 12.0;
    }

    for (name, id) in [
        ("mic", WidgetId::Mic),
        ("mic_off", WidgetId::MicOff),
        ("volume_up", WidgetId::Volume),
        ("hearing", WidgetId::Hearing),
    ] {
        let r = Rect::new(x, iy, icon, icon);
        if state.hover == Some(id) || state.pressed == Some(id) {
            view.push_control(r, state.interact(id, ICON_HOT));
        }
        view.push_icon(r, name);
        view.register_hit(id, r);
        x += icon + 8.0;
    }

    // Decorative volume level — not an interactive control (flat · x0131).
    let bar_x = x + 8.0;
    let bar_w = 120.0_f32.min(w * 0.15);
    view.push_rect(
        Rect::new(bar_x, TOP_H * 0.35, bar_w, TOP_H * 0.3),
        Color::rgba(0.15, 0.55, 0.25, 1.0),
    );

    let time_w = 110.0;
    let fps_w = 90.0;
    let sync_w = 100.0;
    let close_w = 150.0;
    let right = w - 12.0;
    let close_x = right - close_w;
    let sync_x = close_x - 12.0 - sync_w;
    let fps_x = sync_x - 12.0 - fps_w;
    let time_x = fps_x - 12.0 - time_w;

    view.push_label(
        Rect::new(time_x, 12.0, time_w, 20.0),
        state.time_label.clone(),
        TEXT,
        2.0,
    );
    view.push_label(
        Rect::new(fps_x, 12.0, fps_w, 20.0),
        state.fps_label.clone(),
        TEXT,
        2.0,
    );

    // Status chip — glass control, not Accent CTA (x0134).
    let sync_r = Rect::new(sync_x, 8.0, sync_w, TOP_H - 16.0);
    view.push_control(sync_r, state.interact(WidgetId::SyncBadge, BTN));
    view.push_icon(
        Rect::new(sync_x + 6.0, iy, icon * 0.75, icon * 0.75),
        "sync",
    );
    view.push_label(
        Rect::new(sync_x + 28.0, 14.0, sync_w - 32.0, 18.0),
        "Synced",
        TEXT,
        2.0,
    );
    view.register_hit(WidgetId::SyncBadge, sync_r);

    let close_r = Rect::new(close_x, 8.0, close_w - 36.0, TOP_H - 16.0);
    view.push_control(close_r, state.interact(WidgetId::CloseSession, CLOSE_BTN));
    view.push_label(
        Rect::new(close_x + 8.0, 14.0, close_w - 50.0, 18.0),
        "Close session",
        MUTED,
        1.0,
    );
    view.register_hit(WidgetId::CloseSession, close_r);

    let x_r = Rect::new(w - 36.0, 8.0, 28.0, TOP_H - 16.0);
    view.push_control(x_r, state.interact(WidgetId::CloseSession, DANGER));
    view.push_icon(Rect::new(w - 32.0, iy, icon * 0.7, icon * 0.7), "close");
    view.register_hit(WidgetId::CloseSession, x_r);

    let show_bottom_tabs = state.shell.shows_bottom_tabs();
    let tabs_locked = state.shell.locks_nav_tabs();
    let by = if show_bottom_tabs { h - BOTTOM_H } else { h };

    if show_bottom_tabs {
        // Edge-to-edge strip: flat (same as top BAR · x0131).
        view.push_rect(Rect::new(0.0, by, w, BOTTOM_H), BAR);

        let tab_w = 72.0;
        let gap = 8.0;
        let tabs_total = tab_w * 5.0 + gap * 4.0;
        let tab0_x = (w - tabs_total) * 0.5;

        let draw_tab = |view: &mut PageViewBuilder<'_>,
                        x: f32,
                        tab: DashTab,
                        id: WidgetId,
                        icon: &'static str,
                        label: &str,
                        active_color: Color,
                        locked: bool| {
            let r = Rect::new(x, by + 8.0, tab_w, BOTTOM_H - 16.0);
            if locked {
                // Visual-only: muted gray, no hit (Server / Sign in · x0139).
                view.push_rect(r, Color::rgba(0.14, 0.15, 0.18, 0.55));
                view.push_icon(
                    Rect::new(x + (tab_w - 32.0) * 0.5, by + 12.0, 32.0, 32.0),
                    icon,
                );
                view.push_label(
                    Rect::new(x + 4.0, by + 46.0, tab_w - 8.0, 14.0),
                    label,
                    MUTED,
                    1.0,
                );
                return;
            }
            let hot = state.hover == Some(id) || state.pressed == Some(id);
            let emphasized = state.tab == tab || hot;
            // Always emit a hit-sized rect so AdaptedHit ⊆ paint (x00ff). Idle is
            // fully transparent so we do not stack α on the bottom strip — keep
            // flat `push_rect` (no border) for α=0 (x0131).
            let base = if state.tab == tab {
                active_color
            } else if hot {
                ICON_HOT
            } else {
                Color::rgba(0.0, 0.0, 0.0, 0.0)
            };
            let fill = if emphasized {
                state.interact(id, base)
            } else {
                base
            };
            if emphasized {
                view.push_control(r, fill);
            } else {
                view.push_rect(r, fill);
            }
            view.push_icon(
                Rect::new(x + (tab_w - 32.0) * 0.5, by + 12.0, 32.0, 32.0),
                icon,
            );
            view.push_label(
                Rect::new(x + 4.0, by + 46.0, tab_w - 8.0, 14.0),
                label,
                TEXT,
                1.0,
            );
            view.register_hit(id, r);
        };

        draw_tab(
            &mut view,
            tab0_x,
            DashTab::Home,
            WidgetId::TabHome,
            "home",
            FacetId::Home.label(),
            Color::rgba(0.18, 0.28, 0.42, 0.95),
            tabs_locked,
        );
        draw_tab(
            &mut view,
            tab0_x + tab_w + gap,
            DashTab::Inventory,
            WidgetId::TabInventory,
            "inventory_2",
            FacetId::Inventory.label(),
            Color::rgba(0.16, 0.30, 0.26, 0.95),
            tabs_locked,
        );
        draw_tab(
            &mut view,
            tab0_x + (tab_w + gap) * 2.0,
            DashTab::Room,
            WidgetId::TabRoom,
            "sync",
            FacetId::Room.label(),
            Color::rgba(0.16, 0.28, 0.30, 0.95),
            tabs_locked,
        );
        draw_tab(
            &mut view,
            tab0_x + (tab_w + gap) * 3.0,
            DashTab::Settings,
            WidgetId::TabSettings,
            "settings",
            FacetId::Settings.label(),
            Color::rgba(0.20, 0.22, 0.28, 0.95),
            tabs_locked,
        );
        draw_tab(
            &mut view,
            tab0_x + (tab_w + gap) * 4.0,
            DashTab::Exit,
            WidgetId::TabExit,
            "power",
            FacetId::Exit.label(),
            TAB_ON,
            false,
        );
    }

    // Enter modal last: covers hub/session chrome until first frame or Cancel.
    if state.session_enter_active {
        push_session_enter_overlay(&mut view, state, w, h);
    }
}

/// Modal covering Create/Join/Host until first host frame (or Cancel).
fn push_session_enter_overlay(view: &mut PageViewBuilder<'_>, state: &DashState, w: f32, h: f32) {
    view.push_rect(
        Rect::new(0.0, 0.0, w, h),
        Color::rgba(0.02, 0.03, 0.05, 0.88),
    );
    view.register_hit(WidgetId::SessionEnterBlocker, Rect::new(0.0, 0.0, w, h));

    let pw = (w * 0.62).clamp(360.0, 640.0);
    let ph = (h * 0.55).clamp(260.0, 420.0);
    let px = (w - pw) * 0.5;
    let py = (h - ph) * 0.42;
    let panel = Rect::new(px, py, pw, ph);
    view.push_card(panel, CARD);

    let pad = 20.0;
    view.push_label(
        Rect::new(px + pad, py + 16.0, pw - pad * 2.0, 24.0),
        if state.session_enter_title.is_empty() {
            "Entering world..."
        } else {
            state.session_enter_title.as_str()
        },
        TEXT,
        1.6,
    );
    view.push_label(
        Rect::new(px + pad, py + 44.0, pw - pad * 2.0, 16.0),
        format!("room {}", state.home_room_id),
        MUTED,
        1.0,
    );

    // Progress track/fill are displays, not controls. Narrow fill_w must stay flat —
    // control radius ≫ half-size degenerates `sd_rounded_box` (x0131 review).
    let track = Rect::new(px + pad, py + 78.0, pw - pad * 2.0, 14.0);
    view.push_rect(track, Color::rgba(0.08, 0.09, 0.12, 1.0));
    let progress = state.session_enter_progress.clamp(0.0, 1.0);
    if progress > 0.0 {
        let fill_w = (track.w * progress).max(2.0);
        view.push_rect(
            Rect::new(track.x, track.y, fill_w, track.h),
            Color::rgba(0.40, 0.55, 0.95, 1.0),
        );
    }
    view.push_label(
        Rect::new(px + pad, py + 98.0, pw - pad * 2.0, 14.0),
        format!(
            "{:.0}%",
            state.session_enter_progress.clamp(0.0, 1.0) * 100.0
        ),
        MUTED,
        0.95,
    );

    let log_top = py + 122.0;
    let log_h = ph - 122.0 - 56.0;
    // Nested inside modal card — flat fill avoids stacked borders (x0131).
    view.push_rect(
        Rect::new(px + pad, log_top, pw - pad * 2.0, log_h),
        Color::rgba(0.07, 0.08, 0.10, 1.0),
    );
    let mut ly = log_top + 8.0;
    let line_h = 16.0;
    let max_lines = ((log_h - 12.0) / line_h).floor() as usize;
    let start = state
        .session_enter_logs
        .len()
        .saturating_sub(max_lines.max(1));
    for line in state.session_enter_logs.iter().skip(start) {
        view.push_label(
            Rect::new(px + pad + 8.0, ly, pw - pad * 2.0 - 16.0, line_h),
            line.clone(),
            MUTED,
            0.95,
        );
        ly += line_h;
    }

    let cancel = Rect::new(px + pad, py + ph - 44.0, 140.0, 32.0);
    view.push_control(
        cancel,
        state.interact(WidgetId::SessionEnterCancel, BTN_DANGER),
    );
    view.push_label(
        Rect::new(cancel.x + 18.0, cancel.y + 8.0, 104.0, 16.0),
        "Cancel",
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::SessionEnterCancel, cancel);
}
