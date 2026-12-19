---
id: x0118
slug: arena-ring3-published-read
status: done
---

# x0118 — Ring3 が Arena Published を読む（移行）

> **ID:** `x0118` · **slug:** `arena-ring3-published-read` · **status:** `planned` · **area:** `[shared-sim, host-server, app]` · **depends_on:** `[x0117]`  
> **開放:** x0117 **done** 後

目標: `EpochSnapshotPair` / 30Hz dirty 配送の Ring3 正本を Arena **Published**（または同等）にし、sheet Arc を Ring3 SSoT から外す。

根拠: [scene_store_sim_arena.md](../scene_store_sim_arena.md) §9.2 条件 1 · improvement-plan P2-1 後続

---

## 保証する / しない（枠）

| 保証する | 保証しない |
|:---|:---|
| GPU 補間・net dirty が Arena Published 由来；sheet Arc は Ring3 正本でない | EpochSheet 型の完全削除（x0119）；`sim_pages` 削除 |
| 先祖返りゼロ・TELEPORT snap 否定系が Arena 正本経路で緑 | f64 精度を Ring3 で維持すること（Published は f32 列） |

## 完了条件（枠）

1. Ring3 load 経路が Arena Published（または同等 SSoT）を読む。
2. sheet as-is publish が Ring3 必須経路でない。
3. 既存 TELEPORT / idle barrier 否定系が緑。

## やらない

- `sim_pages` ツリー削除（x0119）
- 新規外部クレート

← [目次](../README.md) · [x0117](x0117-arena-work-write-ssot.md) · [§9](../scene_store_sim_arena.md)
