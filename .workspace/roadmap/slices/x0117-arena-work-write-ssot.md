---
id: x0117
slug: arena-work-write-ssot
status: done
---

# x0117 — Arena Work 書き正本化（移行）

> **ID:** `x0117` · **slug:** `arena-work-write-ssot` · **status:** `planned` · **area:** `[shared-sim, host-server]` · **depends_on:** `[x0116, x00dc, x00ef]`  
> **開放:** **2027-01-31** 以降（[scene_store_sim_arena.md](../scene_store_sim_arena.md) §9）

目標: 既定 `EpochXpbd` で XPBD / hierarchy が SimArena **Work** を書き、`sync_dirty_sheet_to_arena_work` が毎 publish 必須でなくなる。sheet は投影または段階 dual-write に落とす。

根拠: [scene_store_sim_arena.md](../scene_store_sim_arena.md) §9.2–9.3 · improvement-plan P2-1 後続

---

## 保証する / しない（枠）

| 保証する | 保証しない |
|:---|:---|
| Work への直接書きが実行面の書き正；sheet→arena 全 dirty 写しが既定必須でない | Ring3 読取切替（x0118）；sheet / `sim_pages` 削除（x0119） |
| 先祖返りゼロ・TELEPORT 寿命の既存契約を維持 | rapier / AVBD |

## 完了条件（枠）

1. 既定 path で publish 時の `sync_dirty_sheet_to_arena_work` が必須ステップでない（メトリクス行数が常時フル dirty 写しにならない）。
2. Carry-Over / TELEPORT / hierarchy 否定系が緑。
3. grab `holder_slot` 権威が二重化していない。

## やらない

- Ring3 が Arena Published を読む切替（x0118）
- EpochSheet / `sim_pages` 削除

← [目次](../README.md) · [x0116](x0116-sheet-arena-sync-metrics.md) · [§9](../scene_store_sim_arena.md)
