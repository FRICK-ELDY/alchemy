---
id: x0106
slug: epoch-clone-reduction
status: done
---

# x0106 — 既定 Epoch 経路の clone/確保削減（P1-1）

> **ID:** `x0106` · **slug:** `epoch-clone-reduction` · **status:** `done` · **area:** `[shared-sim, host-server, docs]` · **depends_on:** `[x00d8, x00dc, x00ad, x00a4]`  
> **優先度:** improvement-plan 2026-11-18 **P1-1**

目標: 既定 `EpochXpbd` ホットパスの全 `EpochSheet` clone と XPBD 一時 `Vec`/`HashSet` 確保を `clone_from`／scratch 再利用で潰す。MVCC の `tick_page_allocs` と同型の **内部 grow カウンタ**で tick あたり上限を証明し、SceneBudget 4096 / 60 Hz / 16.6 ms の p95 予算を文書化する。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P1-1 · [specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/specific-weaknesses-2026-11-18.md) EpochSheet clone -2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既定 `EpochXpbd` の `step_dt` / `xpbd::step` は、容量安定後 **計測対象 Vec** の backing grow ≤ 0 / tick（1k entity · 500 tick、`EpochHotGrowCounter`） | GlobalAlloc / 全ヒープゼロ（`Arc` 顔・Zenoh・ログは別）；`alloc-probe` クレート |
| **計測対象（正式スコープ）**: sheet `clone_columns_from`；`active_rows`；`constraint_scratch`（user/grab/contact extend）；color remaining/batch/rest/`color_mark`；`topo.constraint_color_batches` / `color_batch_offsets`；LBVH **overlap pairs** scratch；`sub_prev` / `x_before`；host `grab_targets_scratch` | **LBVH `nodes` / radix / level scratch**（x00d8 再利用・`hot_grows` 非対象）；client `epoch_mirror` ingest deep clone；MVCC default 切替（P3-8 凍結） |
| tick 開始・`commit_prev_from_curr`・publish 用面は `clone_columns_from`。publish は可能なら旧 `Arc` を recycle。host は `publish_recycle_misses` で失敗面数を累積 | Ring3 が旧 face を保持中の recycle 失敗→次 tick 再確保（grow に計上）。`FrameBridge::tick` レガシー全 sheet `Clone`（host 本線外） |
| SceneBudget **entries ≤ 4096** を計測天井。権威 tick **60 Hz / 16.6 ms** を host Epoch 物理 **aspirational p95** として文書化。`epoch_step_timing_1024_4096`（`#[ignore]`）は mean を計測；assert 上限 **500 ms** は病理 tripwire のみ（16.6 ms を Enforce しない） | CI wall-clock SLA；16.6 ms Enforce |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `EpochHotGrowCounter` + `EpochSheet::clone_columns_from` | **done** |
| 2 | `step_dt` scratch / Arc recycle + XPBD scratch | **done** |
| 3 | 上限テスト + `#[ignore]` 計測 + 保証表 | **done** |

## 完了条件

1. `commit_prev_from_curr` / tick-start / publish 経路に全 sheet `Clone` が無い（`clone_columns_from` + recycle）。
2. `color_constraints` が per-batch `HashSet::new` を使わない；overlap / active_rows が毎呼び出し `Vec::new` しない。
3. `cargo test -p alchemy-shared-sim --lib` と host-server の grow 上限テストが緑；`epoch_step_timing_1024_4096 --ignored` で計測可能。
4. `client.md` / `sim.rs` / `xpbd.rs` / `spatial.rs` 保証コメントが本 Slice と一致。P1-1 を非保証列から外す。

## 実装メモ

- コード: `client/shared-sim/src/{tape,xpbd,spatial,bridge}.rs` · `client/host-server/src/sim.rs`
- 計測は内部カウンタ（MVCC `tick_page_allocs` 様式）。新規依存・GlobalAlloc は入れない。
- テスト: `epoch_xpbd_1k_entities_500_ticks_hot_grow_bounded`（間隔 < 2r + 静的床で contact/color/overlap を踏む）· `epoch_step_dt_hot_grow_bounded_after_warmup` · `publish_recycle_misses_when_ring3_holds_curr` · `epoch_step_timing_1024_4096`（ignored）
- 本番 recycle 失敗は `PhysicsWorld::publish_recycle_misses`（メトリクス export は未配線；カウンタのみ）
- color scratch は実 capacity 変化のみ計上（speculative `n_rem` reserve は使わない＝過検出なし）
