---
id: x0146
slug: world-content-rating-gate
status: done
---

# x0146 — world 3段階レーティング門番（カタログ＋入室）

> **ID:** `x0146` · **slug:** `world-content-rating-gate` · **status:** `done` · **area:** `[world, docs]` · **depends_on:** `[x0144, x0145]`

体感 1 文: minor は成人交流・NSFW 部屋が一覧に出ず、直叩き入室も 403 になる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · [x0144](x0144-zoning-wire-enums.md) · [x0145](x0145-auth-age-tier-jwt.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Room に `content_rating`（`all_ages` / `adult_social` / `nsfw`、既定 `all_ages`） | 連合リモートカタログ／`FederationPolicy` |
| JWT `age_tier == minor` のカタログから `adult_social` / `nsfw` をサーバー側で除外 | `allow_p2p` / ダイレクト P2P |
| Room Token / Allocation で minor × 成人レーティングを **403** 遮断（Hard AccessGate）。作成・show・takeover・handover / accept も同一述語で遮断 | 接続メタデータ監査ログ（90日） |
| world が JWT `age_tier` を **fail-closed**（`"adult"` 以外・欠落・匿名は minor）で読む | handover 被指名者の tier 検査・minor owner の owner-only 設定系・レーティング自体の秘匿（handover / accept は ACL 前に判定） |
| 申告ベース `age_tier` に基づく一貫適用（実年齢証明は非保証） | クライアント UI フィルタ（x0148）・昇格時退室（x0147） |
| | JWT `"minor"` を厳密な「13–17のみ」と解釈すること（x0145: 旧 under-13 行も `"minor"` になりうる） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | schema / migration / catalog filter / AccessGate + テスト | **done** |

## 完了条件

1. 既存 Room は既定 `all_ages` で動く。
2. minor JWT のカタログに `adult_social` / `nsfw` が出ない。
3. minor が成人レーティング部屋へ Token / Allocation を要求すると 403。
4. adult は全レーティングへ入室可能（作成・更新経路は最小で足りる）。
5. trust-boundary / world 保証表に申告ベースと門番を追記する。

## 実装メモ

- `age_tier` は auth JWT クレームを world が読む。**`"adult"` 以外（欠落・未知・匿名・`"minor"`）は fail-closed で minor**（`World.AgeTier`）。
- 門番は単一述語 `World.ContentRating.authorize/2`。適用点: `POST /rooms`（作成）・`GET /rooms`（SQL バケット内除外＋ACL 段で再確認）・`GET /rooms/:id`・`POST /rooms/:id/tokens`（Allocation 同梱）・`POST /rooms/:id/takeover`・`POST /rooms/:id/handover`・`POST /rooms/:id/handover/accept`（show / Token / takeover は visibility ACL の後に判定）。拒否は 403 `content_rating_forbidden`、作成の不正値は 422 `invalid_content_rating`。owner も免除しない。
- レーティング**更新** API は本スライスに置かない（x0147 の昇格操作が担う）。作成時指定のみ。
- handover の被指名者（nominate target）の tier は検査しない（accept と host Token 発行で遮断）。

## 触ったファイル

- `world-server/lib/world/content_rating.ex` · `age_tier.ex` · `rooms.ex` · `rooms/room.ex` · `rooms/catalog.ex`
- `world-server/lib/world_web/controllers/room_controller.ex` · `fallback_controller.ex`
- `world-server/priv/repo/migrations/20261206030000_rooms_x0146_content_rating.exs`
- テスト: `test/world/content_rating_test.exs` · `test/world_web/controllers/room_content_rating_test.exs` · `test/support/auth_helpers.ex`
- 文書: [world-server.md](../../0_doc/architecture/world-server.md) · [trust-boundary.md](../../0_doc/architecture/trust-boundary.md)

## 後続

- [x0147](x0147-world-rating-promote-evict.md) 途中昇格時の minor 退室
- [x0148](x0148-client-minor-zoning-ui.md) client UI
- [x014b](x014b-world-voice-p2p-gate.md) world 音声経路門番（`allow_p2p: false`）
- [x014c](x014c-world-connection-audit-log.md) 接続メタデータ監査ログ（90日自動パージ）

← [目次](../README.md) · [x0145](x0145-auth-age-tier-jwt.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
