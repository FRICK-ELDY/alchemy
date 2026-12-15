---
id: s-718
slug: procedural-box-authoring-e2e
status: planned
area: [client, shared-sim, host]
surface: [desktop, vr]
depends_on: [s-715, s-716, s-717]
---

# s-718 — プロシージャル Box 積み上げ E2E（手順＋自動テスト）

> 対応 Issue: [#718](https://github.com/FRICK-ELDY/alchemy/issues/718)

**届ける結果（体感 1 文）:** Context 作成 → Attach 6 種 → 見える・掴める、を手順書と自動テストで再現できる。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W4）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §9

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 手動手順を feel または client README に短く記載（Context 作成 → Attach 6 種 → 見える・掴める） | Room Save／再シード後の永続復元（S12） |
| 自動テストで同手順を SceneStore 操作として再現（セッション内 Late Join まで） | Web Guest パリティ、Create Box マクロ置換（[s-719](s-719-create-box-macro.md)） |
| Desktop またはヘッドレス相当で手順どおりの Box が検証可能 | ProtoFlux、Resonite 全コンポーネント |

## 完了条件

- [ ] 手順どおりの Box が Desktop またはヘッドレス相当で検証可能（セッション内）
- [ ] 自動テストが積み上げ経路（Create → Attach 6 種 → 描画・Grab）を固定する
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-715](s-715-procedural-box-runtime-projection.md) · [s-716](s-716-inspector-component-browser.md) · [s-717](s-717-entity-create-context-inspector.md)
