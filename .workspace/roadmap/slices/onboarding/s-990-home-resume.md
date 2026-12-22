---
id: s-990
slug: home-resume
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-989, s-965]
---

# s-990 — 運営・会員境界内の「前回の続きを楽しむ」（home-resume）

> 対応 Issue: [#990](https://github.com/FRICK-ELDY/alchemy/issues/990)

**届ける結果（体感 1 文）:** 前回入室したワールドが現在も入室可能な場合にだけ Home に「前回の続きを楽しむ」が現れ、別ユーザーや別運営と混線せず明示操作で戻れる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（E. 再訪時の Home）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 入室成立時だけ、現在の `(operator_id, user_id)` 境界内に最小の部屋参照を保存する | 起動時の自動 Join（常に明示操作でのみ Join） |
| 再訪時に現在のカタログ一覧で可視性・存在を確認できた場合だけ「前回の続きを楽しむ」を表示する | 認証情報・Room Token・秘密情報の履歴保存 |
| 別運営の同名ユーザー・同名部屋・権限消失・削除済み・未確認・ログアウト時に前回履歴を漏らさない | サーバー側の履歴同期 API |

## 完了条件

- [ ] 入室成立時の最小参照保存と、再訪時の現在一覧との照合による「前回の続きを楽しむ」表示・明示 Join を実装する
- [ ] 別運営の同名ユーザー・同名部屋・権限消失・削除済み・未確認・ログアウトで履歴が漏れないこと、認証情報や Room Token が保存されないことをテストで固定する
- [ ] [`client.md`](../../../0_doc/architecture/client.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) を必要に応じて同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #990`

## 主変更境界

- `client/app/src/prefs/operator/`
- `client/app/src/surface/desktop/session_flow/`・Home UI

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-989](s-989-home-destinations.md) / [s-965](s-965-client-operator-state-isolation.md)
