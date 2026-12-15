---
id: s-716
slug: inspector-component-browser
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-714]
---

# s-716 — Inspector コンポーネントブラウザ（カテゴリ付き追加）

> 対応 Issue: [#716](https://github.com/FRICK-ELDY/alchemy/issues/716)

**届ける結果（体感 1 文）:** 右ペインの「コンポーネントを追加」から、レジストリ駆動のカテゴリ→Kind 一覧で Attach できる。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W2）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §4 / §6.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 右ペイン下部を **「コンポーネントを追加」** に統一（`+ Material` / `+ Light` 直置きはブラウザ経由） | Resonite 全カテゴリ・Hidden・プラグイン |
| カテゴリ → Kind 一覧（レジストリ駆動。World/Light・Uncategorized/Logic・Assets/Material＝PBS Metallic を含む） | 新 Kind の実行投影（[s-715](s-715-procedural-box-runtime-projection.md)） |
| 選択で既存 `InspectorAction::AttachComponent` 経路へ | World に UIX Slot を生やすブラウザ |
| Zero-String / binding_id 規約を維持；空カテゴリを表示しない | Web Guest パリティ |

## 完了条件

- [ ] extract テスト: ブラウザから各 MVP Kind の AttachAction が発火
- [ ] 空カテゴリを表示しない
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`client/app/src/spatial_lens/`

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-714](s-714-procedural-box-component-registry.md)
