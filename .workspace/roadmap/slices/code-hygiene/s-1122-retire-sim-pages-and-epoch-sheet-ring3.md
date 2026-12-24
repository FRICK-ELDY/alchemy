---
id: s-1122
slug: retire-sim-pages-and-epoch-sheet-ring3
status: planned
area: [shared-sim, host-server, app]
retires: [shared-sim/sim_pages, host-server/sync_dirty_sheet_to_arena_work]
---

# s-1122 — `SimArena` Ring3 出版一本化と `sim_pages` / `EpochSheet` 二重化引退

> 対応 Issue: [#1122](https://github.com/FRICK-ELDY/alchemy/issues/1122)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [scene_store_sim_arena.md](../../scene_store_sim_arena.md) §9 · [x0116](../x0116-sheet-arena-sync-metrics.md)

**届ける結果（体感 1 文）:** 60Hz 計算・30Hz デルタ配信・GPU 補間がすべて `SimArena` 実行面を唯一の正本として動き、毎 tick の `EpochSheet → Arena` 写しコストと旧 `sim_pages` 並走コードが完全に消える。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| [scene_store_sim_arena.md](../../scene_store_sim_arena.md) §9.2 の 4 条件を満たした上で、XPBD / hierarchy の書き込み正本を `SimArena` Work 面へ、Ring3（GPU 補間・30Hz dirty 配送）の読み取り正本を Arena `Published` 由来へ一本化し、`sync_dirty_sheet_to_arena_work` を除去する | 2 階層座標のセル原点 `f64` 契約の放棄（セル原点は `f64`、セル相対実行列は `f32` を維持） |
| 2-Frame Dirty Carry-Over による先祖返りゼロ、`STATE_TELEPORT_THIS_TICK` による生成／親子変更／瞬間移動時の GPU 即スナップ、`holder_slot` による単一掴み権威を維持する | `SoftLease` 編集ロック仕様の変更や新規外部クレート追加 |
| 旧 `client/shared-sim/src/sim_pages/` および不要になった `mvcc` 互換アダプタを削除し、コードベース上の参照をゼロにする | `SceneStore`（Ring 1 疎正本）の削除や、`PROTOCOL_PIN` の破壊的変更 |

## 引退条件と目標レビュー期日

- **引退対象**: `shared-sim/sim_pages`（`client/shared-sim/src/sim_pages/`）、`host-server/sync_dirty_sheet_to_arena_work`（`EpochSheet` Ring3 正本二重化）
- **引退条件（[scene_store_sim_arena.md](../../scene_store_sim_arena.md) §9.2 準拠 — 4 条件すべて達成まで削除しない）**:
  1. Ring3（GPU 補間・30Hz dirty 配送）が `SimArena` `Published`（または同等の実行面 SSoT）を読み、`EpochSheet` Arc が Ring3 正本でないこと。
  2. 既定 `EpochXpbd` で `sync_dirty_sheet_to_arena_work` が不要であり、Work 面への直接書き込みが正本であること。
  3. 先祖返りゼロ・`TELEPORT_THIS_TICK` 即スナップ・階層伝播・idle barrier の既存否定系テストが Arena 一本化経路で全緑であること。
  4. `holder_slot` / 物理掴み権威が二重化していないこと。
- **目標レビュー期日**: **`2027-03-31`**（なお旧採番 `x0117`〜`x0119` は移行枠として閉じているが実削除が未了のため、本スライス `s-1122` を実装・削除の正本とする。期日までに条件未達なら `scene_store_sim_arena.md` §9 に延期理由と新期日を明記する）。

## 完了条件

1. `client/host-server/src/sim/epoch/` で XPBD・階層伝播・`SimPatch` 合流が `SimArena` Work 面を直接更新し、`sync_dirty_sheet_to_arena_work` を完全除去する。
2. `client/host-server/src/network_worker/publish/` および `client/app/src/{bus/frame/,render_wgpu/,sync/}` の Ring3 読み取り経路を `SimArena` `Published` 由来へ一本化する（`TELEPORT_THIS_TICK` フラグの GPU 補間スナップ契約を維持）。
3. `client/shared-sim/src/sim_pages/` および不要な `mvcc` ミラー／アダプタを削除し、`rg "sim_pages|sync_dirty_sheet_to_arena_work"` がソース上で 0 件であることを確認する。
4. 先祖返りゼロ・TELEPORT 即スナップ・掴み権威・Late Join / handover 整合を含む全テスト（`cargo test -p alchemy-shared-sim -p host-server -p client`）および `cargo clippy --all-targets -- -D warnings` が緑である。
5. [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[scene_store_sim_arena.md](../../scene_store_sim_arena.md) §9 を実コードへ同期する。

## 主変更境界

- `client/shared-sim/src/sim_pages/`（削除）・`client/shared-sim/src/sim_arena/`・`client/shared-sim/src/bridge/`・`client/shared-sim/src/delta_codec/`
- `client/host-server/src/sim/{epoch/,mvcc.rs}`・`client/host-server/src/network_worker/publish/`
- `client/app/src/{bus/frame/,sync/mvcc_mirror.rs,render_wgpu/}`
- `.workspace/0_doc/architecture/current/{10_client_app.md,11_host_server.md,12_shared_sim.md}`・`.workspace/roadmap/scene_store_sim_arena.md`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
