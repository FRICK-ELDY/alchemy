---
id: x0123
slug: xr-pcvr-organizing-host
status: done
---

# x0123 — PCVR XR Organizing: Create→Start + Host Rescue

> **ID:** `x0123` · **slug:** `xr-pcvr-organizing-host` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0053, x007c, x007f, x00d5, x0101]`  
> **優先度:** PCVR 体感（HMD から部屋を立てる）

体感 1 文: PCVR（OpenXR + Desktop companion）で Create new world → Start、および Waiting の Host Rescue が HMD からでき、HTTP/Zenoh/HostSupervisor は Desktop 正本のまま。

根拠: x007c Worlds / Organizing · x007f XR→Desktop 委譲先例 · x0080「XR 単独 host 起動は非保証」· 後続 [x0124](x0124-xr-pcvr-worlds-http.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| PCVR companion 経路で XR UI の `StartSession` / `WorldsHostRescue` が PresentationGate 経由で Desktop `session_flow` に委譲される | Quest standalone / companion 無し XR での Organizing・host 起動 |
| Create フォーム（`home_room_id` / access / session name / `server_operator`）は SharedDash 経由で Desktop が pull してから Start | XR スレッド上の world HTTP / Zenoh / HostSupervisor |
| Waiting / host-rescue 可否（waiting・can_rescue・nominated・takeover・key_stale）を Desktop→XR peer 同期し、Room CTA が XR に出る | Takeover / Catalog Refresh / Join / Kick / Organizing「Host this room」の実行（→ x0124） |
| Server Operator ゲートは Desktop `session_flow` 再検証のまま | Server Operator 撤廃・fail-open |

---

## 設計（要点）

```
XR Dash (create form) ─push SharedDash─► Desktop force_pull
XR ─PresentationGate start_session_requested─► Desktop start_session
Desktop worlds_* ─SharedDash peers─► XR Room Waiting / Host Rescue CTA
XR ─host_rescue_requested─► Desktop worlds_host_rescue
```

- 定義 = Desktop `session_flow`；実行依頼 = XR UI
- standalone Organizing は本 Slice 対象外（非保証のまま）

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | PresentationGate Start / HostRescue + XR/Desktop 配線 | **done** |
| 2 | session shell peer 同期（waiting / host_rescue 等） | **done** |
| 3 | 単体テスト + 保証表 | **done** |

## 完了条件

1. PCVR companion で Create → Start が HMD から Desktop 経由で host 起動する（Server Operator ON）。
2. Waiting 中に Host Rescue CTA が XR に見え、押下で Desktop `worlds_host_rescue` が走る。
3. Join / Refresh / Kick / Takeover / Host this room は Desktop-only メッセージのまま（x0124）。
4. Quest standalone Organizing を約束しない。

← [目次](../README.md) · [x007c](x007c-worlds-catalog-join-host.md) · [x0124](x0124-xr-pcvr-worlds-http.md)
