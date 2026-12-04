//! Dash chrome + session-enter overlay paint (x00ff / x011a).
//!
//! Guarantees: Room-tab heal stays single-site inside build_chrome_view;
//! G0 card/control on interactive chrome + Enter modal shell (x0131);
//! Step1/Federation use translucent dim wash (not opaque SHELL_FILL · x0135).
//! Step1/Sign in show bottom tabs with Home〜Settings locked (x0139).
//! Top chrome omits Synced / Close session / × (x0140).
//! Bottom tabs are icon+name row at TOP_H; clock is centered (x0141).
//! Locked shells paint mock 7-tab strip with Tier-1 MSDF icons (x0141).
//! Step1/Sign in: floating inset + rounded chrome bars (x0142).
//! Non-guarantees: full chrome art redesign; idle transparent tab borders;
//! MainHub/Dash edge-to-edge BAR stay flat; top mic MSDF.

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
    // Float chrome shells (Step1 / Sign in): translucent dim so rounded bars
    // and center board can read as glass (x0135 / x0142).
    if state.shell.float_chrome_bars() {
        view.push_rect(canvas, STEP1_SCENE_DIM);
    } else {
        view.push_rect(canvas, BG);
    }

    debug_assert_eq!(facet_of(WidgetId::Mic), FacetId::Chrome);
    debug_assert!(DashRoot::official_facets().contains(&FacetId::Chrome));

    let float_bars = state.shell.float_chrome_bars();
    let edge = if float_bars { CHROME_EDGE } else { 0.0 };
    let top_bar = Rect::new(edge, edge, (w - 2.0 * edge).max(1.0), TOP_H);
    if float_bars {
        view.push_card(top_bar, BAR);
    } else {
        // Edge-to-edge strip: flat so BG does not peek at corners (x0131).
        view.push_rect(top_bar, BAR);
    }
    let icon = 28.0_f32;
    let mut x = top_bar.x + 12.0;
    let iy = top_bar.y + (TOP_H - icon) * 0.5;
    let label_y = top_bar.y + 12.0;
    let ctrl_y = top_bar.y + 8.0;

    if let Some(name) = state.home_logged_in_as.as_ref() {
        let name_w = (name.chars().count() as f32 * 9.0 + 8.0).clamp(48.0, 140.0);
        view.push_label(
            Rect::new(x, label_y + 2.0, name_w, 18.0),
            name.clone(),
            TEXT,
            1.2,
        );
        x += name_w + 6.0;
        let logout_w = 88.0;
        let logout = Rect::new(x, ctrl_y, logout_w, TOP_H - 16.0);
        view.push_control(logout, state.interact(WidgetId::ChromeLogout, BTN_DANGER));
        view.push_label(
            Rect::new(logout.x + 10.0, label_y + 2.0, logout_w - 20.0, 18.0),
            "Logout",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::ChromeLogout, logout);
        x += logout_w + 12.0;
    } else {
        let login_w = 128.0;
        let login = Rect::new(x, ctrl_y, login_w, TOP_H - 16.0);
        view.push_control(login, state.interact(WidgetId::ChromeLoginRegister, ACCENT));
        view.push_label(
            Rect::new(login.x + 8.0, label_y + 2.0, login_w - 16.0, 18.0),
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

    // Clock prefers bar center. Shrink decorative volume so center fits when
    // possible; only clamp against interactive left chrome + FPS (x0141 / x0142).
    let time_w = 110.0;
    let fps_w = 90.0;
    let right = top_bar.x + top_bar.w - 12.0;
    let fps_x = right - fps_w;
    let ideal_time_x = top_bar.x + (top_bar.w - time_w) * 0.5;
    let left_interactive_end = x;
    let vol_x = left_interactive_end + 8.0;
    let bar_w_desired = 120.0_f32.min(top_bar.w * 0.15);
    let bar_w = bar_w_desired.min((ideal_time_x - 16.0 - vol_x).max(0.0));
    if bar_w > 1.0 {
        // Decorative volume level — not an interactive control (flat · x0131).
        view.push_rect(
            Rect::new(vol_x, top_bar.y + TOP_H * 0.35, bar_w, TOP_H * 0.3),
            Color::rgba(0.15, 0.55, 0.25, 1.0),
        );
    }
    let left_guard = left_interactive_end + 16.0;
    let right_guard = fps_x - 12.0;
    let max_time_x = (right_guard - time_w).max(left_guard);
    let time_x = ideal_time_x.clamp(left_guard, max_time_x);

    view.push_label(
        Rect::new(time_x, label_y, time_w, 20.0),
        state.time_label.clone(),
        TEXT,
        2.0,
    );
    view.push_label(
        Rect::new(fps_x, label_y, fps_w, 20.0),
        state.fps_label.clone(),
        TEXT,
        2.0,
    );

    let show_bottom_tabs = state.shell.shows_bottom_tabs();
    let tabs_locked = state.shell.locks_nav_tabs();
    let by = if show_bottom_tabs {
        h - edge - BOTTOM_H
    } else {
        h
    };

    if show_bottom_tabs {
        let bottom_bar = Rect::new(edge, by, (w - 2.0 * edge).max(1.0), BOTTOM_H);
        if float_bars {
            view.push_card(bottom_bar, BAR);
        } else {
            // Edge-to-edge strip: flat (same as top BAR · x0131). Height = TOP_H (x0141).
            view.push_rect(bottom_bar, BAR);
        }

        // Icon + name in one row. Locked shells paint mock 7-tab strip (x0141).
        let mock_locked = [
            ("home", "Home"),
            ("public", "Worlds"),
            ("inventory_2", "Inventory"),
            ("wifi", "Streaming"),
            ("shop", "My Shop"),
            ("market", "Market"),
        ];
        let tab_n = if tabs_locked {
            (mock_locked.len() + 1) as f32
        } else {
            5.0
        };
        let tab_w = if tabs_locked { 96.0 } else { 100.0 };
        let gap = if tabs_locked { 6.0 } else { 10.0 };
        let icon_s = 20.0;
        let pad_x = 6.0;
        let tabs_total = tab_w * tab_n + gap * (tab_n - 1.0);
        let tab0_x = bottom_bar.x + (bottom_bar.w - tabs_total) * 0.5;

        let paint_locked =
            |view: &mut PageViewBuilder<'_>, x: f32, icon: &'static str, label: &str| {
                let r = Rect::new(x, by + 4.0, tab_w, BOTTOM_H - 8.0);
                let icon_r = Rect::new(x + pad_x, by + (BOTTOM_H - icon_s) * 0.5, icon_s, icon_s);
                let label_r = Rect::new(
                    x + pad_x + icon_s + 5.0,
                    by + (BOTTOM_H - 16.0) * 0.5,
                    (tab_w - pad_x - icon_s - 12.0).max(20.0),
                    16.0,
                );
                view.push_rect(r, Color::rgba(0.14, 0.15, 0.18, 0.55));
                view.push_icon_colored(icon_r, icon, MUTED);
                view.push_label(label_r, label, MUTED, 1.0);
            };

        let draw_tab = |view: &mut PageViewBuilder<'_>,
                        x: f32,
                        tab: DashTab,
                        id: WidgetId,
                        icon: &'static str,
                        label: &str,
                        active_color: Color,
                        label_color: Color| {
            let r = Rect::new(x, by + 4.0, tab_w, BOTTOM_H - 8.0);
            let icon_r = Rect::new(x + pad_x, by + (BOTTOM_H - icon_s) * 0.5, icon_s, icon_s);
            let label_r = Rect::new(
                x + pad_x + icon_s + 5.0,
                by + (BOTTOM_H - 16.0) * 0.5,
                (tab_w - pad_x - icon_s - 12.0).max(20.0),
                16.0,
            );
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
            view.push_icon(icon_r, icon);
            view.push_label(label_r, label, label_color, 1.0);
            view.register_hit(id, r);
        };

        if tabs_locked {
            // Mock strip (visual-only · x0141): Home Worlds Inventory Streaming My Shop Market + Exit.
            for (i, (icon, label)) in mock_locked.iter().enumerate() {
                paint_locked(&mut view, tab0_x + (tab_w + gap) * i as f32, icon, label);
            }
            draw_tab(
                &mut view,
                tab0_x + (tab_w + gap) * mock_locked.len() as f32,
                DashTab::Exit,
                WidgetId::TabExit,
                "power",
                FacetId::Exit.label(),
                TAB_ON,
                DANGER,
            );
        } else {
            draw_tab(
                &mut view,
                tab0_x,
                DashTab::Home,
                WidgetId::TabHome,
                "home",
                FacetId::Home.label(),
                Color::rgba(0.18, 0.28, 0.42, 0.95),
                TEXT,
            );
            draw_tab(
                &mut view,
                tab0_x + tab_w + gap,
                DashTab::Inventory,
                WidgetId::TabInventory,
                "inventory_2",
                FacetId::Inventory.label(),
                Color::rgba(0.16, 0.30, 0.26, 0.95),
                TEXT,
            );
            draw_tab(
                &mut view,
                tab0_x + (tab_w + gap) * 2.0,
                DashTab::Room,
                WidgetId::TabRoom,
                "public",
                FacetId::Room.label(),
                Color::rgba(0.16, 0.28, 0.30, 0.95),
                TEXT,
            );
            draw_tab(
                &mut view,
                tab0_x + (tab_w + gap) * 3.0,
                DashTab::Settings,
                WidgetId::TabSettings,
                "settings",
                FacetId::Settings.label(),
                Color::rgba(0.20, 0.22, 0.28, 0.95),
                TEXT,
            );
            draw_tab(
                &mut view,
                tab0_x + (tab_w + gap) * 4.0,
                DashTab::Exit,
                WidgetId::TabExit,
                "power",
                FacetId::Exit.label(),
                TAB_ON,
                DANGER,
            );
        }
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
