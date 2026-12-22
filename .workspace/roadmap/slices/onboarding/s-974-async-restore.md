---
id: s-974
slug: async-restore
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-973, s-965, s-966]
---

# s-974 — セッション復元の非同期化（async-restore）

> 対応 Issue: [#974](https://github.com/FRICK-ELDY/alchemy/issues/974)

**届ける結果（体感 1 文）:** 認証の復元中でも起動直後に庭や手動操作を使え、遅着した復元結果で入力中のフォームや接続先を奪われない。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3・§4）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（A. 待たせない起動）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 対話起動の Remember Me 復元を UI と並行実行し、通信保留中でもメニューと庭を操作可能にする | 起動時の自動 Join |
| 保存済み資格の自動送信前に [s-965](s-965-client-operator-state-isolation.md)（運営者境界）と [s-966](s-966-pre-connect-operator-verification.md)（接続前照合）を維持し、未確認・不一致・障害を区別する | CI / silent 起動（`AUTH_USER` / `ALCHEMY_AUTH_TOKEN`）の失敗契約変更 |
| 手動入力・接続変更・ログアウト・終了時は世代と接続先を照合し、古い復元結果の UI 遷移および認証状態・Vault・設定への保存副作用をすべて拒否する | 新規依存パッケージの追加 |

## 完了条件

- [ ] `main.rs` の対話起動復元を非同期ワーカーへ移し、UI に「サインインを確認中」を表示しつつ手動操作を受け付ける
- [ ] 正常・未確認・不一致・障害・Vault 空・手動ログイン／接続変更との競合を自動テストで固定し、遅着による画面遷移や資格上書きが起きないことを確認する
- [ ] 通信を 10 秒保留した状態でも応答前に操作でき、通常の復元成功時は Home へ進み、CI / silent 起動の失敗契約が変わらないことを確認する
- [ ] [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #974`

## 主変更境界

- `client/app/src/main.rs`
- `client/app/src/api/`・`client/app/src/prefs/operator/`
- `client/app/src/surface/desktop/session_flow/`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-973](s-973-async-world-keys.md)
