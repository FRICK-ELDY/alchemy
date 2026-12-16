---
id: s-719
slug: create-box-macro
status: planned
area: [client, shared-sim, host]
surface: [desktop, vr]
depends_on: [s-718, s-728]
---

# s-719 — Create Box マクロをコンポーネント積み上げに置換

> 対応 Issue: [#719](https://github.com/FRICK-ELDY/alchemy/issues/719)

**届ける結果（体感 1 文）:** 旧 Create Box ショートカットが Empty＋6 Kind Attach 連鎖になり、見える・掴める正道と一本化する。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W5）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §6.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 旧 `INSPECT_ACTION_CREATE_BOX` 相当を Empty + 6 Kind Attach へ置換 | 同一 Proposal 原子化／SpawnPrefab 式 local remap（別スライス） |
| Create Commit の `new_entity_id` 待ち → Attach 連鎖（未採番 ID へ同一 Proposal で Attach しない） | クイック作成以外のプリセット一式（Sphere 等） |
| 置換後の Create Box が [s-728](s-728-procedural-box-live-grab-host-sync.md) と同水準で掴める | 深い物理 Kind 拡張（[s-729](s-729-physics-component-ssot.md)）；Inspector POS／Epoch 即時保証 |

## 完了条件

- [ ] Create Box が積み上げ経路と同等のコンポーネント構成になるテスト
- [ ] ホスト採番 ID 待ち連鎖が文書化されている
- [ ] 置換後に Desktop Live で見える・掴めることを確認（s-728 前提）
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 前提

**[s-728](s-728-procedural-box-live-grab-host-sync.md) 完了後に着手。** 新経路の Live Grab が閉じる前にマクロ置換すると、動いていた旧ショートカットを壊す。

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-718](s-718-procedural-box-authoring-e2e.md) · [s-728](s-728-procedural-box-live-grab-host-sync.md)
