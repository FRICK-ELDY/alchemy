---
id: x0116
slug: sheet-arena-sync-metrics
status: done
---

# x0116 — EpochSheet 引退条件 / sim_pages 期日 / Sheet→Arena 写しコスト（P2-1）

> **ID:** `x0116` · **slug:** `sheet-arena-sync-metrics` · **status:** `done` · **area:** `[docs, host-server, shared-sim]` · **depends_on:** `[x00dc, x0106]`  
> **優先度:** improvement-plan 2026-12-02 **P2-1**

目標: 品質正本に EpochSheet 引退条件・`sim_pages` 削除期日・SimArena Ring3 化スライス列を固定し、並走コスト `sync_dirty_sheet_to_arena_work` を全 tick 壁時計（#321）と**別**の HostMetrics で出す。Ring3 本体・sheet/`sim_pages` 削除は後続。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P2-1 · [scene_store_sim_arena.md](../scene_store_sim_arena.md) §9 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 正本 §9 に引退条件・2027-01-31 / 2027-03-31 期日・x0117–x0119 列がある | Ring3 正本化コード（x0117–x0118）；EpochSheet / `sim_pages` 削除（x0119） |
| 既定 publish 経路の Sheet→Arena 写しが `alchemy_host_sheet_arena_sync_duration_us` + `…_rows_total` で全 tick duration と分離観測できる | OTLP；16.6 ms Enforce；idle skip 時の非ゼロ duration |
| `sync_dirty_sheet_to_arena_work` が書いた dirty 行数を返す | Arena 面を Ring3 に overlay する |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | 正本 §9 + x0117–x0119 planned | **done** |
| 2 | sync 行数 + HostMetrics 別ヒスト/rows + main observe | **done** |
| 3 | improvement-plan P2-1 closed | **done** |

## 完了条件

1. [scene_store_sim_arena.md](../scene_store_sim_arena.md) §9 に引退条件・期日・x0117–x0119 がある。
2. `/metrics`（または TimingLog `tick_timing`）に sheet→arena sync が全 tick と別で出る。
3. improvement-plan P2-1 が **完了（x0116）** 表記。

## やらない

- x0117–x0119 の実装本体
- XPBD / grab / hierarchy の Arena 直接書き
- 新規 Cargo 依存

← [目次](../README.md) · [scene_store_sim_arena §9](../scene_store_sim_arena.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
