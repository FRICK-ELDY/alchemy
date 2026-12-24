//! MainHub shell and Participation tab (public sessions catalog + Join).

use super::super::home::{build_home_left_pane, home_split_rects, HOME_PANE_PAD};
use super::super::*;
use super::catalog_preview::{self, PUBLIC_ROW_GAP, PUBLIC_ROW_H};
use super::home_copy::{self, paint_catalog_state_card, CardAction};
use super::organizing::build_main_hub_organizing_view;
use crate::system_ui::WorldsCatalogState;

const MAIN_PUBLIC_ROW_IDS: [WidgetId; 8] = [
    WidgetId::MainPublicRow0,
    WidgetId::MainPublicRow1,
    WidgetId::MainPublicRow2,
    WidgetId::MainPublicRow3,
    WidgetId::MainPublicRow4,
    WidgetId::MainPublicRow5,
    WidgetId::MainPublicRow6,
    WidgetId::MainPublicRow7,
];

pub(crate) fn build_main_hub_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let (split, left, main) = home_split_rects(body);
    let main_x = main.x;
    let cy0 = main.y;
    let main_w = main.w;
    let ch = main.h;

    let mut view = PageViewBuilder::new(out);
    if split {
        view.push_center_board(state, left);
        view.with_clip(left, |view| {
            build_home_left_pane(view, state, left);
        });
    }
    view.push_center_board(state, main);
    view.with_clip(main, |view| {
        // Narrow hub: keep logout reachable without the left rail.
        let (hub_y, hub_h) = if !split && state.connection.home_logged_in_as.is_some() {
            let logout_w = 132.0_f32.min(main_w);
            let logout = Rect::new(main_x + main_w - logout_w, cy0 + 2.0, logout_w, 28.0);
            let name_w = (logout.x - main_x - 16.0).max(0.0);
            if name_w >= 40.0 {
                let name = state.connection.home_logged_in_as.as_deref().unwrap_or("");
                view.push_label(
                    Rect::new(main_x + 8.0, cy0 + 4.0, name_w, 18.0),
                    name,
                    TEXT,
                    1.0,
                );
            }
            view.push_rect(logout, state.interact(WidgetId::HomeLogout, BTN_DANGER));
            view.push_label(
                Rect::new(
                    logout.x + 16.0,
                    logout.y + 6.0,
                    (logout_w - 32.0).max(0.0),
                    16.0,
                ),
                "Log out",
                TEXT,
                1.0,
            );
            view.register_hit(WidgetId::HomeLogout, logout);
            let y = cy0 + 36.0;
            (y, (ch - 36.0).max(80.0))
        } else {
            (cy0, ch)
        };
        // Same content inset as the left rail (`HOME_PANE_PAD`).
        let pad = HOME_PANE_PAD;
        let cx = main_x + pad;
        let cy0 = hub_y + pad;
        let cw = (main_w - pad * 2.0).max(1.0);
        let ch = (hub_h - pad * 2.0).max(80.0);
        build_main_hub_view_inner(view, state, cx, cy0, cw, ch);
        if let Some(exhibit) = state.room.federation_visit_confirm.as_ref() {
            super::federation::paint_federation_visit_modal(view, state, main, exhibit);
        }
    });
}

fn build_main_hub_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    view.push_label(
        Rect::new(cx, cy0, cw, 18.0),
        &state.connection.home_status,
        MUTED,
        1.0,
    );
    match &state.connection.home_affiliation {
        crate::api::auth::AffiliationState::Confirmed(member) => {
            let line = format!(
                "所属: {} ({})  {}",
                member.operator.display_name,
                member.badge.label(),
                member.full_handle()
            );
            view.push_label(Rect::new(cx, cy0 + 22.0, cw, 18.0), line, TEXT, 1.0);
        }
        crate::api::auth::AffiliationState::Unconfirmed { endpoint } => {
            let line = format!(
                "{}  接続先: {endpoint}",
                crate::api::auth::AffiliationState::UNCONFIRMED_LABEL
            );
            view.push_label(Rect::new(cx, cy0 + 22.0, cw, 18.0), line, MUTED, 1.0);
        }
        crate::api::auth::AffiliationState::OperatorMismatch {
            endpoint,
            expected_operator_id,
            observed_operator_id,
            ..
        } => {
            let btn_w = 148.0_f32.min(cw * 0.4);
            let label_w = (cw - btn_w - 8.0).max(80.0);
            let line = format!(
                "{} ({endpoint}: {expected_operator_id} != {observed_operator_id})",
                crate::api::auth::AffiliationState::MISMATCH_LABEL
            );
            view.push_label(
                Rect::new(cx, cy0 + 22.0, label_w, 18.0),
                line,
                BTN_DANGER,
                0.95,
            );
            let reset = Rect::new(cx + cw - btn_w, cy0 + 18.0, btn_w, 24.0);
            view.push_rect(
                reset,
                state.interact(WidgetId::OperatorMismatchReset, BTN_DANGER),
            );
            view.push_label(
                Rect::new(
                    reset.x + 8.0,
                    reset.y + 4.0,
                    (reset.w - 16.0).max(0.0),
                    16.0,
                ),
                "確認してリセット",
                TEXT,
                0.9,
            );
            view.register_hit(WidgetId::OperatorMismatchReset, reset);
        }
        crate::api::auth::AffiliationState::Pending => {}
    }

    let locale = state.locale;
    let tab_y = cy0 + 48.0;
    let tab_h = 36.0;
    let tab_gap = 12.0;
    let tab_w = ((cw - tab_gap) * 0.5).max(120.0);
    let part = Rect::new(cx, tab_y, tab_w, tab_h);
    let org = Rect::new(cx + tab_w + tab_gap, tab_y, tab_w, tab_h);
    let part_c = if state.main_hub_tab == MainHubTab::Participation {
        ACCENT
    } else {
        BTN
    };
    let org_c = if !state.server_operator {
        Color::rgba(0.22, 0.23, 0.26, 1.0)
    } else if state.main_hub_tab == MainHubTab::Organizing {
        ACCENT
    } else {
        BTN
    };
    view.push_rect(part, state.interact(WidgetId::MainTabParticipation, part_c));
    view.push_label(
        Rect::new(part.x + 12.0, part.y + 10.0, part.w - 24.0, 16.0),
        home_copy::tab_explore(locale),
        TEXT,
        1.2,
    );
    view.register_hit(WidgetId::MainTabParticipation, part);
    view.push_rect(
        org,
        if state.server_operator {
            state.interact(WidgetId::MainTabOrganizing, org_c)
        } else {
            org_c
        },
    );
    view.push_label(
        Rect::new(org.x + 12.0, org.y + 10.0, org.w - 24.0, 16.0),
        home_copy::tab_create(locale, state.server_operator),
        if state.server_operator { TEXT } else { MUTED },
        1.2,
    );
    // Always hittable so off-state can show the Settings tip.
    view.register_hit(WidgetId::MainTabOrganizing, org);

    let body_y = tab_y + tab_h + 16.0;
    let body_h = (ch - (body_y - cy0)).max(80.0);
    // Gate body even if chrome sync / create-back left Organizing while flag is OFF.
    let hub_tab = if state.server_operator {
        state.main_hub_tab
    } else {
        MainHubTab::Participation
    };
    match hub_tab {
        MainHubTab::Participation => {
            build_main_hub_participation_view(view, state, cx, body_y, cw, body_h);
        }
        MainHubTab::Organizing => {
            build_main_hub_organizing_view(view, state, cx, body_y, cw, body_h);
        }
    }
}

fn build_main_hub_participation_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    ch: f32,
) {
    let locale = state.locale;
    let mut y = y0;

    if let Some(resume_room) = home_copy::active_resume_room(state) {
        let card = Rect::new(cx, y, cw, home_copy::RESUME_CARD_H);
        home_copy::paint_resume_room_card(view, state, card, resume_room);
        y += home_copy::RESUME_CARD_BLOCK_H;
    }

    view.push_label(
        Rect::new(cx, y, (cw - 108.0).max(40.0), 18.0),
        home_copy::heading_public_worlds(locale),
        TEXT,
        1.35,
    );
    let refresh = Rect::new(cx + cw - 100.0, y - 4.0, 100.0, 28.0);
    view.push_rect(refresh, state.interact(WidgetId::MainHubRefresh, BTN));
    view.push_label(
        Rect::new(refresh.x + 12.0, refresh.y + 6.0, 76.0, 16.0),
        home_copy::btn_refresh(locale),
        TEXT,
        1.05,
    );
    view.register_hit(WidgetId::MainHubRefresh, refresh);
    y += 28.0;

    // Keep Join inside the content box so bottom [`HOME_PANE_PAD`] stays clear of the board edge.
    let join_gap = 8.0;
    let join_h = 36.0;
    let has_fed = !state.room.federated_exhibits.is_empty();
    let fed_reserve = if has_fed {
        super::federation::FED_SECTION_H + super::federation::FED_SECTION_GAP
    } else {
        0.0
    };
    let list_h = (ch - (y - y0) - join_gap - join_h - fed_reserve)
        .max(72.0)
        .min(state.worlds_catalog_list_h());
    let list = Rect::new(cx, y, cw, list_h);
    view.push_rect(list, Color::rgba(0.10, 0.11, 0.14, 1.0));

    let pre_room = !state.session_shell_active();
    let allow_create = state.server_operator;
    let mut actions = Vec::with_capacity(3);
    let page_label;
    let rows_interactive;

    // Catalog API already returns visible/joinable rooms only (x007c).
    match &state.room.worlds_catalog_state {
        WorldsCatalogState::AuthExpired => {
            page_label = None;
            rows_interactive = false;
            actions.push(CardAction {
                id: WidgetId::MainHubSignInAgain,
                label: home_copy::btn_sign_in_again(locale),
                base_color: ACCENT,
            });
            if pre_room {
                actions.push(CardAction {
                    id: WidgetId::MainHubTryGarden,
                    label: home_copy::btn_try_garden(locale),
                    base_color: BTN,
                });
            }
            paint_catalog_state_card(
                view,
                state,
                list,
                home_copy::auth_expired_title(locale),
                BTN_DANGER,
                home_copy::auth_expired_hint(locale),
                &actions,
            );
        }
        WorldsCatalogState::Failed => {
            page_label = None;
            rows_interactive = false;
            actions.push(CardAction {
                id: WidgetId::MainHubRetry,
                label: home_copy::btn_retry(locale),
                base_color: ACCENT,
            });
            if pre_room {
                actions.push(CardAction {
                    id: WidgetId::MainHubTryGarden,
                    label: home_copy::btn_try_garden(locale),
                    base_color: BTN,
                });
            }
            if allow_create {
                actions.push(CardAction {
                    id: WidgetId::MainHubCreateWorld,
                    label: home_copy::btn_create_world(locale),
                    base_color: BTN,
                });
            }
            paint_catalog_state_card(
                view,
                state,
                list,
                home_copy::public_failed_title(locale),
                BTN_DANGER,
                home_copy::public_failed_hint(locale),
                &actions,
            );
        }
        WorldsCatalogState::Loading => {
            page_label = None;
            rows_interactive = false;
            if pre_room {
                actions.push(CardAction {
                    id: WidgetId::MainHubTryGarden,
                    label: home_copy::btn_try_garden(locale),
                    base_color: BTN,
                });
            }
            if allow_create {
                actions.push(CardAction {
                    id: WidgetId::MainHubCreateWorld,
                    label: home_copy::btn_create_world(locale),
                    base_color: BTN,
                });
            }
            paint_catalog_state_card(
                view,
                state,
                list,
                home_copy::public_loading_title(locale),
                TEXT,
                home_copy::public_loading_hint(locale),
                &actions,
            );
        }
        WorldsCatalogState::Ready | WorldsCatalogState::Idle
            if state.room.worlds_rooms.is_empty() =>
        {
            page_label = None;
            rows_interactive = false;
            actions.push(CardAction {
                id: WidgetId::MainHubRetry,
                label: home_copy::btn_reload(locale),
                base_color: BTN,
            });
            if pre_room {
                actions.push(CardAction {
                    id: WidgetId::MainHubTryGarden,
                    label: home_copy::btn_try_garden(locale),
                    base_color: BTN,
                });
            }
            if allow_create {
                actions.push(CardAction {
                    id: WidgetId::MainHubCreateWorld,
                    label: home_copy::btn_create_world(locale),
                    base_color: ACCENT,
                });
            }
            paint_catalog_state_card(
                view,
                state,
                list,
                home_copy::public_empty_title(locale),
                TEXT,
                home_copy::public_empty_hint(locale, allow_create),
                &actions,
            );
        }
        WorldsCatalogState::Ready | WorldsCatalogState::Idle => {
            rows_interactive = true;
            let visible = DashState::worlds_catalog_visible_rows(list_h);
            let max_scroll = state.room.worlds_rooms.len().saturating_sub(visible);
            let start = state.room.worlds_catalog_scroll.min(max_scroll);
            let end = (start + visible).min(state.room.worlds_rooms.len());
            view.with_clip(list, |view| {
                for (vis_i, &id) in MAIN_PUBLIC_ROW_IDS.iter().enumerate().take(visible) {
                    let room_i = start + vis_i;
                    let Some(row) = state.room.worlds_rooms.get(room_i) else {
                        break;
                    };
                    let ry = y + 8.0 + vis_i as f32 * (PUBLIC_ROW_H + PUBLIC_ROW_GAP);
                    let r = Rect::new(cx + 8.0, ry, (cw - 16.0).max(0.0), PUBLIC_ROW_H);
                    let selected =
                        state.room.worlds_selected.as_deref() == Some(row.room_id.as_str());
                    catalog_preview::paint_catalog_row(view, state, id, r, row, selected, 1.05);
                }
            });
            page_label = if max_scroll > 0 {
                Some(format!(
                    "{start}-{end}/{n}",
                    start = start + 1,
                    n = state.room.worlds_rooms.len()
                ))
            } else {
                None
            };
        }
    }

    let join_y = y + list_h + join_gap;
    let join = Rect::new(cx, join_y, cw.min(280.0), join_h);
    let join_enabled = rows_interactive
        && state.room.worlds_selected.as_ref().is_some_and(|sel| {
            state
                .room
                .worlds_rooms
                .iter()
                .any(|row| &row.room_id == sel)
        });
    let join_c = if join_enabled { ACCENT } else { BTN };
    view.push_rect(join, state.interact(WidgetId::MainHubJoin, join_c));
    view.push_label(
        Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 16.0),
        home_copy::btn_join(locale),
        if join_enabled { TEXT } else { MUTED },
        1.25,
    );
    if join_enabled {
        view.register_hit(WidgetId::MainHubJoin, join);
    }
    if let Some(page) = page_label.as_ref() {
        let page_w = 88.0;
        view.push_label(
            Rect::new(cx + cw - page_w, join_y + 10.0, page_w, 16.0),
            page,
            MUTED,
            0.9,
        );
    }
    if !state.room.worlds_status.is_empty() {
        let status_w = if page_label.is_some() {
            (cw - join.w - 12.0 - 96.0).max(40.0)
        } else {
            (cw - join.w - 12.0).max(40.0)
        };
        view.push_label(
            Rect::new(cx + join.w + 12.0, join_y + 10.0, status_w, 16.0),
            &state.room.worlds_status,
            MUTED,
            1.0,
        );
    }
    if has_fed {
        let fed_y = join_y + join_h + super::federation::FED_SECTION_GAP;
        let fed_rect = Rect::new(cx, fed_y, cw, super::federation::FED_SECTION_H);
        super::federation::paint_main_hub_federation_section(view, state, fed_rect);
    }
}
