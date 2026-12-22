---
id: s-966
slug: pre-connect-operator-verification
status: planned
area: [auth, world, assets, client, docs]
surface: [desktop, vr]
depends_on: [s-963, s-965]
---

# s-966 — 接続前運営確認 `GET /api/v1/operator` と資格送信前ゲート

> 対応 Issue: [#966](https://github.com/FRICK-ELDY/alchemy/issues/966)

**届ける結果（体感 1 文）:** 保存済み資格を送る前に、接続先の Auth と World が同じ運営 ID を名乗っているかを確かめられる。不一致や未確認の接続先には自動で資格を送らず、通常のサービス障害とは区別して案内する。

根拠: [federation-identity-plan.md](../../memo/federation-identity-plan.md)（§2.1・§3.2・§6.4）· [federation-identity-slice-plan.md](../../memo/federation-identity-slice-plan.md)（Slice 4）

---

## 公開応答の契約

`GET /api/v1/operator`（認証不要・既存の公開 API と同じレート制限の対象）

| 状態 | HTTP | 応答 |
|:---|:---|:---|
| 運営設定あり | `200` | `{"schema_version": 1, "operator_id": "…", "display_name": "…", "handle_domain": "…"}` のみ |
| 運営設定なし | `404` | `{"errors": {"code": "operator_not_configured", "detail": "operator not configured"}}` |
| 内部エラー | `500` | 既存の共通エラー応答。内部情報は含めない |
| レート制限超過 | `429` | 既存の共通応答 |

応答にユーザー一覧・内部サービス URL・秘密情報・`verified` 等の公認フラグを含めない。エンドポイントを持たない**旧サーバー**は `code` を持たない汎用の `404` を返すため、Client は `operator_not_configured` の有無にかかわらず、どの `404` も「未確認」として扱う。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `auth-server` と `world-server` が上記の公開応答を返す。`assets-server` は同じエンドポイントを公開するが、本スライスの Client 照合の対象は Auth と World のみ（Assets との対応は登録台帳による後続課題）。 | 機械的な DNS / ドメイン所有権の自動検証、`/.well-known/` の公網標準登録、WebFinger |
| Client は、初回自動接続・Remember Me の自動復元・接続切替のとき、**保存済み資格を送る前**に Auth と World の `GET /api/v1/operator` を取得して照合する。照合が成立するのは、両者の `operator_id` が一致し、保存済みの `operator_id` と一致し、`schema_version` が既知（`1`）のときだけ。 | 手動ログインを待たせること。手動ログインは照合結果を待たず、既存の認証判定に従う。 |
| 照合が成立しないとき、自動再送は行わず、下記の 3 区分で案内する。障害の場合は資格を削除せず、次回の起動または接続時に再照合する。 | 外部 JWT 受入れ・OIDC 認可コードフロー・案内の連合・訪問（P2 以降） |
| 応答が任意の URL やリダイレクトを示しても Client は追従しない。資格は許可済みの接続先にだけ送る。 | 既存の `jwt_issuer`（`alchemy-auth` / `alchemy-world`）・`HostAttestation`・`ManifestSeal` の発行者変更、新規依存パッケージの追加 |

### 照合不成立時の 3 区分

- **不一致**：Auth と World の `operator_id` の食い違い、保存済み `operator_id` との食い違い、未知の `schema_version`
- **未確認**：`404`（`operator_not_configured`・旧サーバーの汎用 `404` を含む）、および保存済み `operator_id` が未記録の旧プロファイルに対する `200`（自動再送せず利用者の確認を求める）
- **障害**：接続不能・タイムアウト 3 秒・`5xx`・`429`

## 完了条件

- [ ] `auth-server`・`world-server`・`assets-server` で運営設定を読み込み（[s-963](s-963-operator-identity-auth-me.md) の規則を共有）、`GET /api/v1/operator` を上記の契約どおりに実装する。未設定時は `404`、設定時は 4 項目のみを返す
- [ ] コントローラテストで、応答項目に内部 URL・秘密情報・公認フラグが含まれないこと、未設定時の `404`、レート制限時の `429` を固定する
- [ ] Client に接続前照合モジュール（`client/app/src/api/operator.rs`、新設）を実装し、自動復元・自動接続・切替で保存済み資格を送る前に照合する。手動ログイン経路は照合を待たない
- [ ] 自動テストで次を固定する：
  - 不一致：Auth と World の `operator_id` の食い違い、保存済み `operator_id` との食い違い、未知の `schema_version`
  - 未確認：`operator_not_configured` の `404`、旧サーバーの汎用 `404`、保存済み `operator_id` 未記録の旧プロファイルに対する `200`
  - 障害：タイムアウト・`5xx`・接続不能・`429`（不一致と区別して案内し、資格を削除しない）
  - 応答 URL への追従拒否
- [ ] Elixir 側（`mix format`・`mix test`）と Rust 側（500 行以下・`cargo fmt`・`clippy --all-targets -D warnings`・関連テスト）がすべて通る
- [ ] 次を同一 PR で更新する：[`auth-server.md`](../../../0_doc/architecture/auth-server.md)・[`world-server.md`](../../../0_doc/architecture/world-server.md)・[`assets-server.md`](../../../0_doc/architecture/assets-server.md)（保証表）、[`client.md`](../../../0_doc/architecture/client.md)、[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)、現行コード地図（`04_auth_server.md`・`05_assets_server.md`・`06_world_server.md`・`10_client_app.md`）
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #966` を記載する

## 主変更境界

- `auth-server/lib/auth_web/{router.ex,controllers/operator_controller.ex}`・`auth-server/lib/auth/operator.ex`（[s-963](s-963-operator-identity-auth-me.md) で新設）
- `world-server/lib/world/operator.ex`・`world-server/lib/world_web/{router.ex,controllers/operator_controller.ex}`・`world-server/config/{config.exs,runtime.exs}`
- `assets-server/lib/assets/operator.ex`・`assets-server/lib/assets_web/{router.ex,controllers/operator_controller.ex}`・`assets-server/config/{config.exs,runtime.exs}`
- `client/app/src/api/operator.rs`（新設）・`client/app/src/surface/desktop/session_flow/`・`client/app/src/prefs/operator/`
- 上記の architecture 文書（公開応答の契約を含む）

← [スライス計画書](../../memo/federation-identity-slice-plan.md) · 前: [s-965](s-965-client-operator-state-isolation.md)
