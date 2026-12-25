//! Home / MainHub destination copy and catalog state card helpers (s-989).
//!
//! Guarantees:
//! - Provides deterministic JA/EN copy for Home destinations ("Explore worlds", "Create worlds",
//!   "Try the garden", "Refresh", "Retry", "Sign in again") via `translate_or_fallback`.
//! - Distinguishes loading, empty, failure, and auth-expired catalog states visually and exposes
//!   only permitted next actions (`server_operator`, pre-room garden gate, auth state).
//! - Lays out action buttons inside the card without overlap on both wide and narrow viewports.
//!
//! Non-guarantees:
//! - Rich world metadata/thumbnails (s-991+) or automatic room join without explicit click.

use super::super::gateway_i18n::translate_or_fallback;
use super::super::*;
use crate::prefs::operator::GatewayLocale;

#[inline]
fn tr(locale: GatewayLocale, ja: &'static str, en: &'static str) -> &'static str {
    translate_or_fallback(locale, ja, en)
}

pub(crate) fn tab_explore(locale: GatewayLocale) -> &'static str {
    tr(locale, "みんなの世界を探す", "Explore worlds")
}

pub(crate) fn tab_create(locale: GatewayLocale, server_operator: bool) -> &'static str {
    if server_operator {
        tr(locale, "世界をつくる", "Create worlds")
    } else {
        tr(locale, "世界をつくる (設定)", "Create worlds (Settings)")
    }
}

pub(crate) fn heading_public_worlds(locale: GatewayLocale) -> &'static str {
    tr(locale, "公開ワールド", "Public worlds")
}

pub(crate) fn heading_my_worlds(locale: GatewayLocale) -> &'static str {
    tr(locale, "自分のワールド", "My worlds")
}

pub(crate) fn btn_refresh(locale: GatewayLocale) -> &'static str {
    tr(locale, "更新", "Refresh")
}

pub(crate) fn btn_retry(locale: GatewayLocale) -> &'static str {
    tr(locale, "再試行", "Retry")
}

pub(crate) fn btn_reload(locale: GatewayLocale) -> &'static str {
    tr(locale, "再読み込み", "Reload")
}

pub(crate) fn btn_try_garden(locale: GatewayLocale) -> &'static str {
    tr(locale, "庭で試す", "Try the garden")
}

pub(crate) fn btn_create_world(locale: GatewayLocale) -> &'static str {
    tr(locale, "世界をつくる", "Create world")
}

pub(crate) fn btn_sign_in_again(locale: GatewayLocale) -> &'static str {
    tr(locale, "再サインイン", "Sign in again")
}

pub(crate) fn btn_join(locale: GatewayLocale) -> &'static str {
    tr(locale, "入室する", "Join")
}

pub(crate) fn btn_host(locale: GatewayLocale) -> &'static str {
    tr(locale, "ホストする", "Host this room")
}

pub(crate) fn btn_create_world_sub(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "グリッド空間・テンプレートから作成",
        "Grid space and templates",
    )
}

pub(crate) fn public_loading_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "公開ワールドを読み込み中...",
        "Loading public worlds...",
    )
}

pub(crate) fn public_loading_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "読み込みを待つか、端末内の庭で試せます。",
        "Please wait, or try the local garden while loading.",
    )
}

pub(crate) fn public_empty_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "公開中のワールドはありません",
        "No public worlds right now",
    )
}

pub(crate) fn public_empty_hint(locale: GatewayLocale, server_operator: bool) -> &'static str {
    if server_operator {
        tr(
            locale,
            "再読み込みするか、庭で試す・新しく世界をつくれます。",
            "Reload, try the garden, or create a new world.",
        )
    } else {
        tr(
            locale,
            "再読み込みするか、庭で試せます。作成は設定の主催機能で有効化できます。",
            "Reload or try the garden. Enable Server Operator in Settings to create.",
        )
    }
}

pub(crate) fn public_failed_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "公開ワールドを取得できませんでした",
        "Could not load public worlds",
    )
}

pub(crate) fn public_failed_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "接続を確認して再試行するか、庭で試せます。",
        "Check your connection and retry, or try the garden.",
    )
}

pub(crate) fn my_worlds_loading_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "自分のワールドを読み込み中...",
        "Loading your worlds...",
    )
}

pub(crate) fn my_worlds_loading_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "読み込み完了まで待つか、庭で試せます。",
        "Please wait, or try the local garden.",
    )
}

pub(crate) fn my_worlds_empty_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "まだ自分のワールドはありません",
        "No owned worlds yet",
    )
}

pub(crate) fn my_worlds_empty_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "下のボタンから新しくつくるか、庭で試せます。",
        "Create a new world below, or try the garden.",
    )
}

pub(crate) fn my_worlds_failed_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "自分のワールドを取得できませんでした",
        "Could not load your worlds",
    )
}

pub(crate) fn my_worlds_failed_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "再試行するか、下のボタンから新規作成・庭で試せます。",
        "Retry, create a new world below, or try the garden.",
    )
}

pub(crate) fn auth_expired_title(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "サインインの有効期限が切れました",
        "Sign-in expired",
    )
}

pub(crate) fn auth_expired_hint(locale: GatewayLocale) -> &'static str {
    tr(
        locale,
        "もう一度サインインしてワールド一覧を読み込んでください。",
        "Sign in again to reload worlds and join or host sessions.",
    )
}

pub(crate) fn home_explore_cta(locale: GatewayLocale) -> &'static str {
    tr(locale, "みんなの世界を探す", "Explore worlds")
}

pub(crate) fn home_create_cta(locale: GatewayLocale, server_operator: bool) -> &'static str {
    if server_operator {
        tr(locale, "世界をつくる", "Create world")
    } else {
        tr(locale, "世界をつくる (設定)", "Create world (Settings)")
    }
}

pub(crate) fn resume_title(locale: GatewayLocale) -> &'static str {
    tr(locale, "前回の続きを楽しむ", "Continue where you left off")
}

pub(crate) fn btn_resume(locale: GatewayLocale) -> &'static str {
    tr(locale, "戻って入室", "Resume")
}

/// Height of the verified Home resume card (s-990).
pub(in super::super) const RESUME_CARD_H: f32 = 54.0;
/// Total vertical block reserved by the resume card + gap above the catalog header (s-990).
pub(in super::super) const RESUME_CARD_BLOCK_H: f32 = RESUME_CARD_H + 8.0;

/// Defense-in-depth UI gate for the "Continue where you left off" card (s-990).
///
/// Returns `Some(room_id)` strictly when signed in, operator+member affiliation is confirmed,
/// not currently inside a room, catalog is `Ready`, and the resume room exists in `worlds_rooms`.
pub(crate) fn active_resume_room(state: &DashState) -> Option<&str> {
    if state.connection.home_logged_in_as.is_none()
        || state
            .connection
            .home_affiliation
            .confirmed_member_scope()
            .is_none()
        || state.session_shell_active()
        || state.room.worlds_catalog_state != crate::system_ui::WorldsCatalogState::Ready
    {
        return None;
    }
    let room_id = state
        .room
        .home_resume_room
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    state
        .room
        .worlds_rooms
        .iter()
        .any(|row| row.room_id == room_id)
        .then_some(room_id)
}

/// Paint the verified "Continue where you left off" resume banner with explicit Join CTA (s-990).
pub(in super::super) fn paint_resume_room_card(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    card: Rect,
    room_id: &str,
) {
    let locale = state.locale;
    view.push_rect(card, Color::rgba(0.14, 0.17, 0.23, 1.0));
    view.with_clip(card, |view| {
        let pad_x = 12.0;
        let pad_y = 8.0;
        let gap = 10.0;
        let inner_w = (card.w - pad_x * 2.0).max(1.0);
        let btn_w = 132.0_f32.min((inner_w * 0.42).max(84.0)).min(inner_w);
        let btn_h = (card.h - pad_y * 2.0).clamp(24.0, 34.0);
        let btn_x = card.x + card.w - pad_x - btn_w;
        let btn_y = card.y + (card.h - btn_h) * 0.5;
        let text_w = (btn_x - (card.x + pad_x) - gap).max(1.0);

        view.push_label(
            Rect::new(card.x + pad_x, card.y + pad_y, text_w, 18.0),
            resume_title(locale),
            TEXT,
            1.1,
        );
        let subtitle = super::catalog_preview::format_resume_room_subtitle(state, room_id, text_w);
        view.push_label(
            Rect::new(card.x + pad_x, card.y + pad_y + 20.0, text_w, 16.0),
            subtitle,
            MUTED,
            1.0,
        );

        let btn = Rect::new(btn_x, btn_y, btn_w, btn_h);
        view.push_rect(btn, state.interact(WidgetId::MainHubResumeRoom, ACCENT));
        view.push_label(
            Rect::new(
                btn.x + 8.0,
                btn.y + (btn.h - 16.0).max(0.0) * 0.5,
                (btn.w - 16.0).max(0.0),
                16.0,
            ),
            btn_resume(locale),
            TEXT,
            1.05,
        );
        view.register_hit(WidgetId::MainHubResumeRoom, btn);
    });
}

/// One action button rendered inside a catalog state card.
#[derive(Clone, Copy)]
pub(super) struct CardAction {
    pub id: WidgetId,
    pub label: &'static str,
    pub base_color: Color,
}

/// Paint a catalog state card (title, hint, and responsive row(s) of next-step action buttons).
pub(super) fn paint_catalog_state_card(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    card: Rect,
    title: &str,
    title_color: Color,
    hint: &str,
    actions: &[CardAction],
) {
    view.with_clip(card, |view| {
        let pad = 12.0;
        let iw = (card.w - pad * 2.0).max(1.0);
        let x = card.x + pad;
        let y = card.y + pad;

        view.push_label(Rect::new(x, y, iw, 20.0), title, title_color, 1.2);
        view.push_label(Rect::new(x, y + 24.0, iw, 18.0), hint, MUTED, 1.0);

        if actions.is_empty() {
            return;
        }

        let gap = 8.0;
        let btn_y = y + 52.0;
        let avail_h = (card.y + card.h - btn_y - 8.0).max(0.0);
        if avail_h < 16.0 {
            return;
        }
        let n = actions.len();
        let single_row_w = (iw - gap * (n.saturating_sub(1) as f32)) / (n as f32);
        let row_gap = 6.0;
        let use_two_rows = n >= 3 && single_row_w < 112.0 && avail_h >= 18.0 * 2.0 + row_gap;

        if !use_two_rows {
            let btn_w = single_row_w.clamp(1.0, 184.0);
            let btn_h = avail_h.min(32.0);
            for (i, act) in actions.iter().enumerate() {
                let bx = x + (i as f32) * (btn_w + gap);
                let r = Rect::new(bx, btn_y, btn_w, btn_h);
                view.push_rect(r, state.interact(act.id, act.base_color));
                view.push_label(
                    Rect::new(
                        r.x + 8.0,
                        r.y + (r.h - 16.0) * 0.5,
                        (r.w - 16.0).max(0.0),
                        16.0,
                    ),
                    act.label,
                    TEXT,
                    1.0,
                );
                view.register_hit(act.id, r);
            }
        } else {
            // Two-row stack (2 on top, remainder below) so narrow viewports never overlap buttons.
            let top_w = ((iw - gap) * 0.5).max(1.0);
            let row_h = ((avail_h - row_gap) * 0.5).clamp(18.0, 30.0);
            for (i, act) in actions.iter().enumerate() {
                let (bx, by, bw) = if i < 2 {
                    (x + (i as f32) * (top_w + gap), btn_y, top_w)
                } else {
                    let rem = (n - 2).max(1);
                    let bot_w = ((iw - gap * ((rem - 1) as f32)) / (rem as f32)).max(1.0);
                    (
                        x + ((i - 2) as f32) * (bot_w + gap),
                        btn_y + row_h + row_gap,
                        bot_w,
                    )
                };
                let r = Rect::new(bx, by, bw, row_h);
                view.push_rect(r, state.interact(act.id, act.base_color));
                view.push_label(
                    Rect::new(
                        r.x + 8.0,
                        r.y + (r.h - 16.0).max(0.0) * 0.5,
                        (r.w - 16.0).max(0.0),
                        16.0,
                    ),
                    act.label,
                    TEXT,
                    0.95,
                );
                view.register_hit(act.id, r);
            }
        }
    });
}
