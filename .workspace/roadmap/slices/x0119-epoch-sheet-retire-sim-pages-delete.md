---
id: x0119
slug: epoch-sheet-retire-sim-pages-delete
status: done
---

# x0119 — EpochSheet 引退 + sim_pages 削除（移行）

> **ID:** `x0119` · **slug:** `epoch-sheet-retire-sim-pages-delete` · **status:** `planned` · **area:** `[shared-sim, host-server, docs]` · **depends_on:** `[x0118]`  
> **期日:** **2027-03-31** delete-or-reaffirm（[scene_store_sim_arena.md](../scene_store_sim_arena.md) §9.1）

目標: §9.2 引退条件をすべて満たしたうえで EpochSheet を Ring3 / 実行面正本から外し（縮小または削除）、参照ゼロの `sim_pages` を削除するか、正本に明示延期を書く。

根拠: [scene_store_sim_arena.md](../scene_store_sim_arena.md) §9 · improvement-plan P2-1 後続

---

## 保証する / しない（枠）

| 保証する | 保証しない |
|:---|:---|
| §9.2 四条件を満たしてから sheet を引退；`sim_pages` は既定 path 参照ゼロで削除、または 2027-03-31 に延期理由を §9 へ再掲 | 条件未達での強制削除；学習資産の無条件廃棄 |
| 削除後も Scene Store（疎）と Sim Arena（密）の二層が SSoT | MVCC ページ CoW 本線復帰 |

## 完了条件（枠）

1. §9.2 がコード／テストで満たされていることのチェックリストが本スライスに残る。
2. `sim_pages` 削除または §9.1 の明示延期更新。
3. CI rust Green；既定 backend が `sim_pages` にリンクしない。

## やらない

- 条件未達での削除
- rapier / AVBD 導入

← [目次](../README.md) · [x0118](x0118-arena-ring3-published-read.md) · [§9](../scene_store_sim_arena.md)
