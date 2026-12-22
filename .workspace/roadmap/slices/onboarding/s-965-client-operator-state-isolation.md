---
id: s-965
slug: client-operator-state-isolation
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-964]
---

# s-965 — Client 端末状態の運営境界分離と運営 ID 不一致の事後検知

> 対応 Issue: [#965](https://github.com/FRICK-ELDY/alchemy/issues/965)

**届ける結果（体感 1 文）:** 同一 Client で A→B→A の接続先切替・Remember Me 再起動・同じ URL の運営差し替えを行っても、資格情報・履歴・プロフィールが混線せず、保存された運営 ID と食い違う `/me` 応答を受けたあとは自動再送が止まる。

根拠: [federation-identity-plan.md](../../memo/federation-identity-plan.md)（§3.1.4・§4・§6.3）· [federation-identity-slice-plan.md](../../memo/federation-identity-slice-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 端末の保存状態（`OnboardingPrefs`・`ConnectionProfile`・`RefreshVault` の資格、接続履歴、本人プロフィール、最近の部屋、権限キャッシュ、ブロック、ボイス設定）を棚卸しし、資格を許可した接続先（`auth_url` 等）**と**確認済みの `operator_id` の組に拘束する。 | **資格送信前**の運営照合（`GET /api/v1/operator`、[s-966](s-966-pre-connect-operator-verification.md)）。本スライスの検知は、資格を送ったあとに取得した `/me` 応答による**事後検知**である。 |
| 保存済みの `operator_id` と、ログイン・復元後の `/me` で得た `operator_id` が食い違ったとき、その資格の自動再送を止め、旧データへの再関連付けを行わず、利用者に確認を求める（Client は表示名の変更として受け入れない）。 | サーバー側（World / Assets）の訪問者権限分離、外部 JWT 受入れ（P2 以降） |
| `operator_id` が記録されていない古い履歴・プロファイルは「未確認」として扱い、表示名・メールアドレスの一致で自動移行・自動結合しない。 | 2 拠点 Docker ラボの Compose / スクリプト（`federation-lab-plan.md` 側） |
| 同一 Client での A→B→A 切替・ログアウト・再起動・同名部屋で、本人プロフィール・Remember Me・最近の部屋・ルーム状態・ボイス設定・ブロック一覧が別運営の接続先へ残留しない。 | 新規依存クレートの追加、既存の認証・署名検証の緩和 |

## 完了条件

- [ ] 端末の保存状態（接続履歴、`ConnectionProfile`、Remember Me、OS 資格情報 `RefreshVault`、本人プロフィール、最近の部屋、権限キャッシュ、ブロック、ボイス設定）の棚卸し表を作り、`operator_id`＋接続先の境界として分離仕様を rustdoc に反映する
- [ ] `ConnectionProfile` / `OnboardingPrefs` に確認済みの `operator_id`（と `handle_domain`）を保持する。`operator_id` を欠く旧形式の prefs JSON は安全にデシリアライズでき、「未確認」として扱われる
- [ ] 保存済み `operator_id` と `/me` で得た `operator_id` の不一致を検知したとき、その接続先の資格の自動再送と旧データへの再関連付けを止め、UI に確認・リセットの導線を表示する
- [ ] 自動テストで次を固定する：A→B→A 切替、Remember Me 再起動、ログアウト後の残留ゼロ、同じ URL で運営 ID が変わったときの事後検知と以後の自動再送停止、同名部屋でのキャッシュ非混線、未確認の旧履歴が自動移行されないこと
- [ ] [`client.md`](../../../0_doc/architecture/client.md)（保証表）・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（現行コード地図）・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストがすべて通る。完了 PR で本スライスの `status` を `done` にし PR 本文に `Closes #965` を記載する

## 主変更境界

- `client/app/src/prefs/operator/{endpoints.rs,store.rs,vault_sync.rs,tests.rs}`
- `client/app/src/api/refresh_vault.rs`
- `client/app/src/surface/desktop/{run.rs,hotswitch_flow.rs,session_flow/}`
- `client/app/src/system_ui/connection.rs`・`system_ui/dash/`
- [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [スライス計画書](../../memo/federation-identity-slice-plan.md) · 前: [s-964](s-964-client-affiliation-display.md) · 次: [s-966](s-966-pre-connect-operator-verification.md)
