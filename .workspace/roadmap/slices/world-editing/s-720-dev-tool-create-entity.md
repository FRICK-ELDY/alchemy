---
id: s-720
slug: dev-tool-create-entity
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-717, s-701]
---

# s-720 — 新規エンティティ作成を Dev Tool へ移譲（任意）

> 対応 Issue: [#720](https://github.com/FRICK-ELDY/alchemy/issues/720)

**届ける結果（体感 1 文）:** Context の「新規エンティティ」が Dev Tool 項目へ移り、Context から外れる。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W6・任意）· [s-701](s-701-dev-tool-tip-open-inspector.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| [s-717](s-717-entity-create-context-inspector.md) の CreateEntity 相当を Dev Tool 項目へ移譲 | Resonite Dev Tool 全機能（Create New ウィザード・Destroy Selected 一式等） |
| Context radial から当該項目を除去 | ProtoFlux / 実行可能ツール |

## 完了条件

- [ ] Dev Tool からルート Empty 作成ができる
- [ ] Context に「新規エンティティ」が残っていない
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-717](s-717-entity-create-context-inspector.md) · [s-701](s-701-dev-tool-tip-open-inspector.md)
