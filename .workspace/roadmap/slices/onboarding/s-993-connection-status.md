---
id: s-993
slug: connection-status
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-977, s-974]
---

# s-993 — 接続処理中・失敗・再試行の明確化（connection-status）

> 対応 Issue: [#993](https://github.com/FRICK-ELDY/alchemy/issues/993)

**届ける結果（体感 1 文）:** 選択した接続先で処理中・応答なし・運営照合のどれが起きているかが分かり、失敗しても安全に再試行や切替ができる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（E. 再訪時の Home）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 選択した接続先での処理中・応答なし・再試行と [s-966](s-966-pre-connect-operator-verification.md) の運営照合結果を分離表示し、既存の `list_row_ex` 等を活用する | 履歴全件への自動バックグラウンド問い合わせ |
| `/health` を「全機能正常」やオンライン人数の根拠にせず、不明をオフラインと決めつけない | オンライン人数・フレンド数の公開（別途公開契約が決まるまで非表示） |
| 遅延・切替・再試行時に古い結果が現在の接続先表示へ混ざらない | |

## 完了条件

- [ ] 処理中・応答なし・再試行・運営照合結果（不一致／未確認／障害）を区別して表示し、再試行・別接続先への切替ができる
- [ ] 遅延応答・接続切替・再試行で古い状態が混線しないこと、不明状態をオフラインと誤表示しないことをテストで固定する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #993`

## 主変更境界

- `client/app/src/system_ui/dash/worlds/step1.rs`・接続状態管理
- `client/ui-core/src/builder/list_row.rs`（必要時）

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-977](s-977-responsive-picker.md) / [s-974](s-974-async-restore.md)
