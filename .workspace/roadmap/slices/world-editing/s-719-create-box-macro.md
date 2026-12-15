---
id: s-719
slug: create-box-macro
status: planned
area: [client, shared-sim]
surface: [desktop, vr]
depends_on: [s-718]
---

# s-719 — Create Box マクロをコンポーネント積み上げに置換（任意）

> 対応 Issue: [#719](https://github.com/FRICK-ELDY/alchemy/issues/719)

**届ける結果（体感 1 文）:** 旧 Create Box ショートカットが Empty＋6 Kind Attach 連鎖になる。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W5・任意）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 旧 `INSPECT_ACTION_CREATE_BOX` 相当を Empty + 6 Kind Attach へ置換 | 同一 Proposal 原子化／SpawnPrefab 式 local remap（別スライス） |
| Create Commit の `new_entity_id` 待ち → Attach 連鎖（未採番 ID へ同一 Proposal で Attach しない） | クイック作成以外のプリセット一式 |

## 完了条件

- [ ] Create Box が積み上げ経路と同等のコンポーネント構成になるテスト
- [ ] ホスト採番 ID 待ち連鎖が文書化されている
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-718](s-718-procedural-box-authoring-e2e.md)
