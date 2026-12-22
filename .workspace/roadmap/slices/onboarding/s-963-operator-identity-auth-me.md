---
id: s-963
slug: operator-identity-auth-me
status: planned
area: [auth, docs]
---

# s-963 — `auth-server` の運営設定と `GET /api/v1/auth/me` 拡張

> 対応 Issue: [#963](https://github.com/FRICK-ELDY/alchemy/issues/963)

**届ける結果（体感 1 文）:** `auth-server` が運営 ID・表示名・代表ドメインを検証付きで保持し、`GET /api/v1/auth/me` の認証済み応答で接続先運営の自己申告情報を返せる。

根拠: [federation-identity-plan.md](../../memo/federation-identity-plan.md)（§1・§2.1・§3.1・§6.1）· [federation-identity-slice-plan.md](../../memo/federation-identity-slice-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 運営設定（`OPERATOR_ID`＝UUID、`OPERATOR_DISPLAY_NAME`＝非空の表示名、`OPERATOR_HANDLE_DOMAIN`＝代表ドメイン）を起動時に読み込み、下記の規則に反する値、または 3 項目のうち一部だけの設定では**起動を失敗させる**（fail-fast）。 | 機械的な DNS / ドメイン所有権の自動確認、公認フラグ（`verified` 等）の付与 |
| `OPERATOR_HANDLE_DOMAIN` の規則：小文字 ASCII、ラベルは `a-z` `0-9` `-` のみ、2 ラベル以上、各ラベルは `-` で始まらず終わらない、全長 253 文字以下。次を拒否する：スキーム（`://` を含む）、末尾 `/`、ポート（`:`）、大文字、IP アドレス、先頭ラベルが `auth`・`world`・`assets`・`relay`・`www` のもの。 | サーバー永続データ側の `operator_id` 照合（`federation-identity-plan` §2.1 の起動時照合）。本計画群では未割当で、[slice 計画 §3](../../memo/federation-identity-slice-plan.md#3-本計画全体の非保証p2-以降へ先送り) に後続課題として記録する |
| 3 項目がすべて未設定の場合は既存のローカル開発・テストを従来どおり起動し、`GET /api/v1/auth/me` 応答の `operator` **キーを省略**する（`null` は返さない）。 | 公開ユーザー検索 API、認証不要の接続前メタデータ `GET /api/v1/operator`（[s-966](s-966-pre-connect-operator-verification.md)） |
| 運営設定が有効な場合、`GET /api/v1/auth/me` の認証済み JSON 応答に `operator: %{operator_id, display_name, handle_domain}` を追加する（既存フィールドは変えない）。 | Client 側の `/me` 取得・表示（[s-964](s-964-client-affiliation-display.md)）、新規依存パッケージの追加 |
| 既存の JWT 発行者 `jwt_issuer`（`alchemy-auth`）および認証・トークン検証契約を変更しない。 | |

## 完了条件

- [ ] `auth-server/lib/auth/operator.ex`（新設）に運営設定の読み込みと検証（UUID 形式、上記ドメイン規則、非空表示名、片欠け拒否）を実装し、`@moduledoc` に保証・非保証を明記する
- [ ] `auth-server/config/config.exs` / `auth-server/config/runtime.exs` で 3 つの環境変数を読み込める。未設定時は従来どおり起動する
- [ ] 不正設定（UUID 不正、大文字・スキーム・ポート・末尾 `/`・IP・禁止先頭ラベルを含むドメイン、片欠け）で起動が失敗することを設定テストで固定する
- [ ] `AuthWeb.AuthController.me/2` が設定ありのとき `operator: %{operator_id, display_name, handle_domain}` を返し、未設定時は `operator` キーを含めない（既存フォーマット互換）
- [ ] コントローラテストで、正常設定・未設定・認証なし 401 の各ケースを固定する
- [ ] [`auth-server.md`](../../../0_doc/architecture/auth-server.md)（保証表）・[`04_auth_server.md`](../../../0_doc/architecture/current/04_auth_server.md)（現行コード地図）・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) を同一 PR で更新する
- [ ] `mix format`・`mix test`・CI チェックがすべて通り、完了 PR で本スライスの `status` を `done` にし PR 本文に `Closes #963` を記載する

## 主変更境界

- `auth-server/lib/auth/operator.ex`（新設）
- `auth-server/config/{config.exs,runtime.exs}`
- `auth-server/lib/auth_web/controllers/auth_controller.ex`
- `auth-server/test/auth/operator_test.exs`・`auth-server/test/auth_web/controllers/auth_controller_test.exs`
- [`auth-server.md`](../../../0_doc/architecture/auth-server.md)・[`04_auth_server.md`](../../../0_doc/architecture/current/04_auth_server.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [スライス計画書](../../memo/federation-identity-slice-plan.md) · 次: [s-964](s-964-client-affiliation-display.md)
