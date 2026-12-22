---
id: s-977
slug: responsive-picker
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-976, s-965, s-966]
---

# s-977 — 接続先一覧の段階表示とスクロール対応（responsive-picker）

> 対応 Issue: [#977](https://github.com/FRICK-ELDY/alchemy/issues/977)

**届ける結果（体感 1 文）:** 小さなウィンドウでも接続先履歴をスクロールして安全に選び直せ、直接入力や詳細 4 欄・運営不一致リセットも迷わず使える。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3・§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（B. 画面に合わせる）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| プリセット・履歴・直接入力・詳細 4 欄を段階表示し、高さ不足で履歴を切り捨てずスクロール可能にする | 連合（Federation）の本実装 |
| 直接入力を開くまで開発用アドレスを主役にせず、削除ボタンと接続ボタンの誤発火を防ぐ | 履歴の保存上限や接続先の信頼判定・平文警告契約の変更 |
| [s-965](s-965-client-operator-state-isolation.md) の運営不一致バナー・明示リセットとリモート平文確認を維持する | 接続ステータス・再試行の詳細化（[s-993](s-993-connection-status.md)） |

## 完了条件

- [ ] 長いホスト名・複数履歴・詳細 4 欄・IME・運営不一致の明示リセット・平文確認を小窓および広幅で同時に扱える
- [ ] 削除操作で接続が誤発火しないこと、戻る操作だけで設定が変わらないことをテストで固定する
- [ ] 連合の未実装画面を主導線から外しつつ、既存の接続先保存・適用契約が維持されていることを確認する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #977`

## 主変更境界

- `client/app/src/system_ui/dash/worlds/step1.rs`
- `client/app/src/system_ui/{connection,pointer}.rs`
- `client/app/src/prefs/operator/`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-976](s-976-responsive-welcome.md) · 次: [s-978](s-978-responsive-auth.md)
