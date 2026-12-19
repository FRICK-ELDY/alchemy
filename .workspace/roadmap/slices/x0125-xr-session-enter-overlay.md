---
id: x0125
slug: xr-session-enter-overlay
status: done
---

# x0125 — PCVR XR Session Enter オーバーレイ同期

> **ID:** `x0125` · **slug:** `xr-session-enter-overlay` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0123]`  
> **優先度:** PCVR 体感（Start 中のロード可視化）

体感 1 文: PCVR で Start（ホスト起動〜初 Frame）中、HMD の Dash に Desktop と同じ enter 進捗オーバーレイが出る。

根拠: x0123 Create/Start 委譲後の体感ギャップ · Desktop `begin_enter_ui` / chrome `push_session_enter_overlay`

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Desktop 権威の `session_enter_active` / `progress` / `title` / `logs` が SharedDash chrome 経由で XR に latch され、既存 enter overlay が描画される | Quest standalone；XR スレッドでの enter 進捗生成 |
| XR push が Desktop の enter SoT を SharedDash 上で潰さない（x0123 worlds_* と同型） | enter wait Instant（heartbeat）の完全同期 |
| Cancel は既存 `SessionEnterCancel` → Leave 委譲（x00d5 / x0123） | Join/HostRescue 以外の新規 HTTP 経路 |

---

## 設計（要点）

```
Desktop begin_enter_ui / EnterProgress
  ─chrome push─► SharedDash session_enter_*
  ─XR apply latch─► local DashState → push_session_enter_overlay
```

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | SharedDash session_enter_* + latch / 非 clobber | **done** |
| 2 | 単体テスト | **done** |

## 完了条件

1. Desktop Start 中に XR Dash で進捗バー・タイトル・ログ・Cancel が見える。
2. XR chrome push で Desktop enter 状態が SharedDash 上で false に戻らない。
3. Cancel は既存 Leave 委譲のまま。

← [目次](../README.md) · [x0123](x0123-xr-pcvr-organizing-host.md)
