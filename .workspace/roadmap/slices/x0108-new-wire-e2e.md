---
id: x0108
slug: new-wire-e2e
status: done
---

# x0108 — 新ワイヤ経路の E2E（P1-4）

> **ID:** `x0108` · **slug:** `new-wire-e2e` · **status:** `done` · **area:** `[e2e, client, docs]` · **depends_on:** `[x00c6, x00c7, x0087, x00b5, x0107]`  
> **優先度:** improvement-plan 2026-11-18 **P1-4**

目標: WAN / hermetic E2E が既定 cell 本線と新 ACL キーを検査する。e2e-probe は Moore cell を購読し、trust-probe WAN は guest cell put 不達と `sim_state` 購読拒否を否定系で閉じる。SpawnTicket 二重 claim は hermetic で閉じ、ACL×検査タグをスクリプトで突合する。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P1-4 · [specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/specific-weaknesses-2026-11-18.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| e2e-probe が origin Moore ≤27 の `frame_cell_key` で封緘 Frame を受信 | lod / edit の深い機能 E2E；GUI |
| WAN: guest `frame/cell/*` put が peer に不達；guest が `sim_state` を受信しない（ACL omit） | `put.wait` / `declare_subscriber.wait` が ACL drop で必ず Err |
| hermetic: 同一 SpawnTicket の 2 回目 `authorize_and_claim` → `spawn_ticket_invalid`（HTTP 403 は world 統合テスト） | Zenoh inventory spawn 経路の E2E |
| `.scripts/check-wan-acl-e2e-coverage.sh` が cell/lod/edit/sim_state と probe タグを突合 | production `config.wan.json5` の自動同期 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | e2e-probe Moore cell | **done** |
| 2 | trust-probe WAN 否定系 | **done** |
| 3 | SpawnTicket hermetic + ACL 突合 + smoke 文言 | **done** |

## 完了条件

1. hermetic e2e-probe が Moore cell 封緘 Frame を必須アサート。
2. WAN trust-probe が guest cell put 不達 + sim_state 購読拒否。
3. SpawnTicket 二重 claim が Compose 上で閉じる。
4. ACL×E2E 突合スクリプトが smoke / WAN smoke から実行される。
