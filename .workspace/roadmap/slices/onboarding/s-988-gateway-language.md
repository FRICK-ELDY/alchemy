---
id: s-988
slug: gateway-language
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-978, s-987]
---

# s-988 — 入口画面の JA/EN 言語切替実用化（gateway-language）

> 対応 Issue: [#988](https://github.com/FRICK-ELDY/alchemy/issues/988)

**届ける結果（体感 1 文）:** JA / EN ボタンを切り替えると Welcome・接続先・認証・警告・庭の操作説明の文言が実際に切り替わり、再起動後も選択が維持される。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（D. 読みやすさと設定）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Welcome・接続先・認証・警告・庭の操作説明で JA / EN の文言切替を実用化し、選択を端末設定へ永続化する | アプリ全画面（Inspector / Room / Settings 全域等）の多言語化 |
| ユーザー名・運営名・URL などの固有名や識別子を翻訳しない | 秘密欄（パスワード等）の内容を翻訳・計測へ渡すこと |
| 日本語・英語・混在名・未翻訳時の代替文言で欠字や操作欠落を起こさない | 新規依存パッケージの追加 |

## 完了条件

- [ ] `step1_locale_ja` のモック実装を永続化付きの実言語切替へ置換し、Welcome・接続先・認証・警告・庭の案内文言が JA / EN で切り替わる
- [ ] 再起動後の選択保持、ユーザー名・運営名・URL の非翻訳、混在名・未翻訳フォールバックで欠字やボタン欠落がないことをテストで固定する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #988`

## 主変更境界

- `client/app/src/system_ui/click/step1.rs`
- 入口画面の表示文言・`ui-text` 連携・端末設定

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-978](s-978-responsive-auth.md) / [s-987](s-987-gateway-preferences.md)
