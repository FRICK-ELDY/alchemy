---
id: s-717
slug: entity-create-context-inspector
status: done
area: [client]
surface: [desktop, vr]
depends_on: []
---

# s-717 — Context / Inspector からのエンティティ作成（ルート・子・親）

> 対応 Issue: [#717](https://github.com/FRICK-ELDY/alchemy/issues/717)

**届ける結果（体感 1 文）:** Context からルート Empty を作れ、Inspector から子／親エンティティを作れる（親は 2 Commit＋失敗時は孤児 Empty を Despawn）。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W3）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §6.1 / §6.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ContextItemId` に **新規エンティティ**（ルート `CreateNode(EMPTY, parent=0)`）。将来 Dev Tool 移譲前提の ID 分離 | Dev Tool への移譲実装（[s-720](s-720-dev-tool-create-entity.md)） |
| Inspector **子にエンティティを作成** / **親にエンティティを作成** | 同一 Proposal 原子バッチ、SpawnPrefab 式 local remap |
| 親作成: 2 Commit 連鎖（`CreateNode` → `new_entity_id` → `Reparent`）。Reparent 失敗時は孤児 Empty を **Despawn（Undo 履歴に残さない）** | Save（保持メッシュ blake3）条件との混同；Despawn 自体の host reject |
| 有効条件は既存 Live / SoftLease／権限ゲートに揃える | Web Guest パリティ |

## 完了条件

- [x] Context → ルートに Empty が増える（Live 等、既存 CreateNode と同条件）
- [x] 子作成・親作成（2 Commit）の extract / undo テスト
- [x] Reparent 失敗時に孤児 Empty が Despawn され Undo 履歴に蘇らないテスト（stack discard ヘルパ）
- [x] 親作成後も Hierarchy 選択が意図どおり（Reparent 成功後は新親を選択）
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`context_radial/`、`spatial_lens/extract`、`inspector_edit`

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-720](s-720-dev-tool-create-entity.md)（Create 移譲・本スライスでは触らない）· [s-701](s-701-dev-tool-tip-open-inspector.md)（移譲の前提）
