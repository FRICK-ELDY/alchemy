---
id: x0148
slug: client-minor-zoning-ui
status: done
---

# x0148 — client 未成年ゾーニング UI

> **ID:** `x0148` · **slug:** `client-minor-zoning-ui` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x0145, x0146]`

体感 1 文: minor には成人ゾーンが UI に出ない。成人は作成時にレーティングを選べる（最小）。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · [x0145](x0145-auth-age-tier-jwt.md) · [x0146](x0146-world-content-rating-gate.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| JWT の `age_tier` を UI が読む（既存 `jwt_sub` と同様の非検証クレーム読取で可） | サーバー門番の代替（SSoT は world AccessGate） |
| minor 向けに `adult_social` / `nsfw` をカタログ／作成 UI から出さない | DSP リミッター・パーソナルスペース・0秒ミュート |
| adult 向けに部屋作成（または更新）で `content_rating` を最小選択できる | P2P ロック UI・通報 UI・60秒リングバッファ |
| 申告ベース区分である旨をクライアント保証表に書く | 実年齢証明 UI |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | JWT 読取 + カタログ／作成 UI + テスト | **done** |

## 完了条件

1. minor セッションで成人レーティング部屋が UI 一覧に出ない（サーバー除外と二重でも可）。
2. adult は作成時にレーティングを選べ、world に送られる。
3. UI を迂回しても world が拒否する（x0146）前提を文書／テストで明示する。

## 実装メモ

- `age_tier` は `jwt_sub::age_tier_unverified`（署名未検証・`"adult"` 以外は **fail-closed で minor**）。述語は `content_rating.rs`（`AgeTier` / `ContentRating::allowed_for`）— world `World.ContentRating` と同表。
- カタログ: `list_rooms` 後に `retain_rooms_for_tier`（`content_rating` 欠落＝`all_ages`、**未知値は全 tier に出さない**＝world `authorize/2` と同じ fail-closed）。world の SQL 除外（x0146）との二重。
- 作成 UI: Home create panel の **adult かつログイン中のみ** `Content rating` 選択（`HomeRating*`）を表示。minor は選択肢なし・送信は常に `clamp_for(token tier)`。選択は Create パネルを開くたび・Login / Register / 起動時に `all_ages` へリセットし、パネルが開いていない経路（Settings Advanced Start）と Worlds Host / Rescue / Takeover は常に `all_ages` を送る（Host 系は UI 状態を読まない）。
- Desktop↔XR: `home_content_rating` は form 同期（後勝ち）で受信側が自 tier で再 clamp。`viewer_age_tier` は**トークンを持つ Desktop のみが書き**（`worlds_*` と同型）、XR は latch するだけ・Desktop は peer の tier を採用しない。
- UI tier はログイン / 起動時に確定し、サイレント token refresh では再読込しない（送信・カタログ絞り込みは毎回 token で再評価）。
- `POST /rooms` に `content_rating` を載せるのは**新規作成時のみ**。既存 Room（409）のレーティング変更は本スライス外（x0147 昇格 API は UI 未配線）。
- UI を迂回しても world が 403 を返す（x0146）。UI は門番ではない。

## 触ったファイル

- `client/app/src/content_rating.rs`（新規）· `jwt_sub.rs` · `world_api.rs` · `main.rs`
- `client/app/src/surface/desktop/session_flow.rs` · `mod.rs`
- `client/app/src/system_ui/layout.rs` · `facet.rs` · `mod.rs` · `dash/state.rs` · `dash/home.rs` · `dash/mod.rs`
- 文書: [trust-boundary.md](../../0_doc/architecture/trust-boundary.md)

## 後続

- [x0152](x0152-client-personal-space-and-voice-ui.md) パーソナルスペース減衰連動＋音声・ミュート・minor ロック UI
- [x0154](x0154-client-voice-report-ui-and-wan-e2e.md) 当事者音声通報 UI＋WAN E2E

← [目次](../README.md) · [x0145](x0145-auth-age-tier-jwt.md) · [x0146](x0146-world-content-rating-gate.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
