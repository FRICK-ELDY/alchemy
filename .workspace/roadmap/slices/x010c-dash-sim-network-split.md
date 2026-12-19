---
id: x010c
slug: dash-sim-network-split
status: done
---

# x010c — dash / sim / network_worker 分割（P2-4）

> **ID:** `x010c` · **slug:** `dash-sim-network-split` · **status:** `done` · **area:** `[client, host, docs]` · **depends_on:** `[x00d0, x00c0, x00c2, x00c7, x0107]`  
> **優先度:** improvement-plan 2026-11-18 **P2-4**

目標: `dash.rs` / `sim.rs` / `network_worker.rs` を保証単位でファイル分割する（挙動不変）。タブ単位 dash・`sim/{epoch,mvcc,grab,resume}`・純関数 cell 差分計画＋`publish/{room,cell,lod}`。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P2-4 · [opus-specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/opus/opus-specific-weaknesses-2026-11-18.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `system_ui` の `dash::*` 公開 re-export・`build_*` 可視性は分割前と同等 | UI 見た目の再設計；`system_ui/mod.rs` / `desktop/*` の追加分割 |
| タブ view（worlds/room/inventory/settings）+ `metrics` 純関数の切り出し | **`dash/mod.rs` のさらなる細分割**（`DashState` / chrome / Home / tests は ~3k 行のまま。次単位は下表） |
| `PhysicsWorld` / `network_worker` 公開型・`plan_*` は既存パスから到達可能 | ワイヤ契約変更；MVCC default 切替；cell 配信アルゴリズム変更 |
| `cargo test -p client` / `-p host-server` で既存単体が Green | 新規 E2E |

### dash 残件（本 Slice 非保証・次の分割単位）

| 次ファイル案 | 内容 |
|:---|:---|
| `state.rs` | enums / `DashState` / `SharedDash*` |
| `chrome.rs` | `build_chrome_view` + enter overlay（Room tab heal 副作用） |
| `home.rs` | `build_home_*` / `build_exit_view` |
| （tests） | `mod tests` を関心別へ移すのは任意 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `dash/` タブ分割 + `metrics` 純関数 | **done** |
| 2 | `sim/{epoch,mvcc,grab,resume}` | **done** |
| 3 | `network_worker/publish/{room,cell,lod}` + `plan_cell_roster_diff` | **done** |
| 4 | 単体 Green + improvement-plan P2-4 closed | **done** |

## 完了条件

1. `client/app/src/system_ui/dash/{mod,metrics,worlds,room,inventory,settings}.rs` があり、公開 API が現状と同等。
2. `client/host-server/src/sim/{mod,epoch,mvcc,grab,resume}.rs` があり、`PhysicsWorld` 公開面が現状と同等。
3. `client/host-server/src/network_worker/publish/{room,cell,lod}.rs` があり、cell/lod 占有差分は純関数（`plan_cell_roster_diff`）経由。
4. `cargo test -p client` / `cargo test -p host-server` Green。
5. improvement-plan P2-4 が **完了（x010c）** 表記。

## やらない

- 認証・署名・fail-closed の緩和
- 新規依存追加
- cell 配信アルゴリズム変更（回復は x0107）

← [目次](../README.md) · [x010b](x010b-assets-ci-build-hermetic.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-11-18.md)
