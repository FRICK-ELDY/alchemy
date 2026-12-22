---
id: s-964
slug: client-affiliation-display
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-963]
---

# s-964 — Client の `/me` 取得・固定試料テスト・Home 所属表示

> 対応 Issue: [#964](https://github.com/FRICK-ELDY/alchemy/issues/964)

**届ける結果（体感 1 文）:** 同じ PC で A/B の `@alice@a.example` と `@alice@b.example` を順にログインしたとき、Home 画面（狭い画面含む）で「どこの、だれ」かが一目で分かり、遅い応答・旧サーバー・未設定でも誤表示しない。

根拠: [federation-identity-plan.md](../../memo/federation-identity-plan.md)（§1・§2.2・§3.1・§6.1–6.2）· [federation-identity-slice-plan.md](../../memo/federation-identity-slice-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 会員の内部識別を `(operator_id, user_id)` の組として表現し、`@` 連結文字列を内部 ID にしない。表示住所 `@username@handle_domain`（比較用は ASCII 小文字）を提供し、狭い幅で省略するときは**ドメイン側を優先して残す**。 | 端末永続化（`OnboardingPrefs` / `RefreshVault`）への `operator_id` 拘束と不一致時の再送停止（[s-965](s-965-client-operator-state-isolation.md)） |
| 固定試料テスト（[`federation-identity-plan.md`](../../memo/federation-identity-plan.md) §6.2）で、同じ UUID・同じ `username` の A/B の 2 人は `operator_id` が異なれば別人、同一 `operator_id` + `user_id` なら `username` が変わっても同一人として扱われることを固定する。 | 資格送信前の接続先運営確認 `GET /api/v1/operator`（[s-966](s-966-pre-connect-operator-verification.md)） |
| ログインに使った Auth に対してのみ `GET /api/v1/auth/me` を取得し、接続世代（`auth_work_epoch`）と本人 `user_id` が一致するときだけ UI へ反映する。切替・ログアウト開始時に即時クリアし、遅い応答で前の所属を戻さない。 | 部屋内の他参加者への所属表示、`protocol/` ワイヤ形式の変更 |
| 表示ラベルは次のとおり。`handle_domain` の末尾ラベルが `example` の接続先は「ラボ」（[federation-identity-plan](../../memo/federation-identity-plan.md) §1 の実験名ルール）。それ以外の確認済みでない接続先は「自己申告」。`/me` 取得の失敗・旧サーバー・未設定は「所属未確認」と接続先を別表示する。サーバーが返す `verified` 等の公認フラグは無視する。 | 通常のローカルログイン可否の判定変更（既存の認証判定を維持） |
| メールアドレスと `/me` 応答全文を、UI のプロフィール状態・ログ・`Debug` / `Display` 出力に含めない（所属に必要な 3 項目だけを保持する型に写す）。 | 拠点内の既存 `owner_sub` 等の一括移行、新規依存クレートの追加 |
| Home の左プロフィール欄（`system_ui/dash/home/account.rs`）に所属と住所を表示し、左欄が隠れる狭い画面でもメインペイン／アカウント詳細から全文を確認できる。Desktop / XR の `SharedDashLogic` 同期も維持する。 | |

## 完了条件

- [ ] `client/app/src/` に会員内部 ID `(operator_id, user_id)`・所属状態（ラボ／自己申告／所属未確認）・`@username@handle_domain` 整形（ドメイン優先の省略）を実装し、保証・非保証を rustdoc に明記する
- [ ] ユニットテストで次を固定する：同 UUID・同 username でも `operator_id` が異なれば別人、同一運営で改名しても同一人、ドメイン優先の省略、サーバー自己申告 `verified` の無視、末尾 `example` のみ「ラボ」判定
- [ ] ログイン／登録／セッション復元後の `GET /api/v1/auth/me` 取得について、世代・本人 `user_id` の一致ガード、切替・ログアウト時の即時クリア、遅い応答の破棄、取得失敗時の「所属未確認」フォールバックを自動テストで検証する
- [ ] メール・`/me` 全文が状態・ログ・`Debug` / `Display` に現れないことを、所属 3 項目だけを保持する型への変換テストで固定する
- [ ] `system_ui/dash/home/account.rs` と `SharedDashLogic` / `shared_sync.rs` に所属表示を配線し、通常幅と狭い画面（左欄折りたたみ時）の両方で全文確認できることをレイアウトテストで固定する
- [ ] [`client.md`](../../../0_doc/architecture/client.md)（保証表）と [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（現行コード地図）を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストがすべて通る。完了 PR で本スライスの `status` を `done` にし PR 本文に `Closes #964` を記載する

## 主変更境界

- `client/app/src/api/auth/{client.rs,session.rs,tests.rs}` と新設の所属モジュール（例: `client/app/src/api/auth/affiliation.rs`）
- `client/app/src/surface/desktop/session_flow/{auth_actions.rs,auth_poll.rs}`・`hotswitch_flow.rs`
- `client/app/src/system_ui/dash/{home/account.rs,state/model.rs,state/shared_logic.rs,state/shared_sync.rs}`・`system_ui/tests/`
- [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [スライス計画書](../../memo/federation-identity-slice-plan.md) · 前: [s-963](s-963-operator-identity-auth-me.md) · 次: [s-965](s-965-client-operator-state-isolation.md)
