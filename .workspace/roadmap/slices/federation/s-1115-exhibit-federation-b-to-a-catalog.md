---
id: s-1115
slug: exhibit-federation-b-to-a-catalog
status: planned
area: [world, app, ci]
surface: [desktop, vr]
depends_on: [s-1070, s-966, s-1101]
---

# s-1115 — 案内の連合（B→A 展示カタログ交換・明示許可台帳・片側即時停止・訪問予行カード）

> 対応 Issue: [#1115](https://github.com/FRICK-ELDY/alchemy/issues/1115)  
> 親計画: [federation-and-relay-rollout-plan.md](../../memo/federation-and-relay-rollout-plan.md) · 参照: [federation-plan.md](../../memo/federation-plan.md) §4.1・§5・§6 · [federation-lab-plan.md](../../memo/federation-lab-plan.md) §5.2

**届ける結果（体感 1 文）:** 運営者 A が明示許可した相手運営 B の公開展示部屋だけが A の MainHub「交流先」欄に表示され、ユーザーは境界確認カードを経て B へ接続切替（訪問の予行）でき、どちらか片側の操作だけで即座に掲載を止められる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server` に運営者手動登録の連合台帳（相手 `operator_id`・承認済み endpoint・独立した `receive_exhibits` / `publish_exhibits` / `suspended` フラグ、既定すべて OFF）と B 側展示エクスポート専用エンドポイント（`public` かつ `all_ages` かつ所有者同意 ON の部屋のみ、最小 JSON・専用 S2S 認証・既存 `/internal/*` やユーザー Bearer 非流用）を実装する | 身元を引き継ぐ訪問（OIDC / 外部 JWT の受入れ、`federation-identity-plan.md` P2+ 範囲）や、WebFinger・自動発見・一般ユーザーからの自由登録 |
| A 側 `world-server` のバックグラウンド定期取得ワーカー（60 秒間隔・TTL 最大 5 分・相手ごと最大 20 件・展開後 64 KiB・3 秒タイムアウト・`redirects(0)`・失敗時バックオフ）により外部案内を `rooms` 本体とは独立したキャッシュで保持し、相手障害時に通常カタログを一切待たせない | 相手部屋への直接入室、自拠点のパスワード／JWT／Refresh Token／部屋鍵の送信、外部画像・アセットの直接取得（`s-1116`） |
| 片側即時停止（A 側 `suspended` / `receive_exhibits=false` で即時非表示、B 側同意解除／`publish_exhibits=false` で次回取得または TTL 経過後に確実に消去）と、A 側クライアント MainHub の「交流先」セクションおよび「ここから先は相手の運営です」確認カード＋接続切替動線を実装する | Zenoh ブリッジ・単一ルームの越境同期・課金／Market 越境 |

## 完了条件

1. `world-server` に連合台帳スキーマ（DB マイグレーションまたは厳格検証済み設定＋管理操作）と、部屋側 `allow_federated_exhibit`（既定 `false`）同意フラグを追加する。非 `public` または非 `all_ages` の部屋は同意フラグが立っていてもエクスポート対象から fail-closed 除外する。
2. B 側展示エクスポート専用 HTTPS/HTTP エンドポイントを実装し、レスポンスに以下のみを含め（所有者 ID・参加者一覧・実ホスト・鍵・部屋本体・アセット URI 一覧・自由記述の長文や未検証 URL を含めない）、専用 S2S 資格情報（既存 `/internal/*` と分離、ログ非出力）で保護する:
   - `operator_id`・`operator_name`・`exhibit_id`・`title`（長さ上限・制御文字サニタイズ）・`entry_endpoint`（承認済み台帳オリジン一致検証）・`content_rating`（`all_ages` 固定）・`updated_at`・`expires_at`。
3. A 側バックグラウンド取得ワーカーと独立キャッシュ（ETS または別テーブル、`rooms` 行へ混入しない）を実装し、64 KiB 超過・20 件超過・不正オリジン・リダイレクト・タイムアウト・期限切れ（TTL ≤ 5 分）を fail-closed 破棄し、相手拠点ダウン中でも通常 `/api/v1/rooms` が遅延しないことをテストで証明する。
4. `client/app` の MainHub に「交流先（外部案内）」セクション（通常カタログと視覚的に分離）と「ここから先は相手の運営です」確認カードを追加し、続行時は相手先へ接続切替（`s-965` の運営状態隔離＋`s-966` / `s-1101` 接続前確認を経由し、自拠点トークン・パスワード・部屋鍵が一切送出されない）で入室予行・帰還できることを検証する。
5. `s-1070` の 2 拠点 Docker ラボ（[federation-lab-plan.md](../../memo/federation-lab-plan.md) §5.2）に Exhibit Federation ON の再現手順と停止検証（A 側即時停止・B 側撤回・B 側ダウン耐性）を追記し、Elixir `mix test` / `mix format`・Rust `cargo test -p client` が緑であり、[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) と [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) を同期する。

## 主変更境界

- `world-server/lib/world/federation/`（台帳・展示エクスポート・定期フェッチャ・独立キャッシュ）
- `world-server/lib/world_web/controllers/`・`world-server/lib/world_web/router.ex`
- `client/app/src/system_ui/dash/worlds/federation.rs`・`client/app/src/api/`（外部案内表示・確認カード・接続切替）
- `docker-compose.dev.federation.yml`・`.scripts/federation-lab.ps1`（`s-1070` ラボの Exhibit ON 検証構成）
- `.workspace/0_doc/architecture/current/{06_world_server.md,10_client_app.md}`・`.workspace/0_doc/architecture/trust-boundary.md`

← [親計画](../../memo/federation-and-relay-rollout-plan.md) · [目次](../../README.md)
