# x0124 — PCVR XR Worlds HTTP 全般委譲

> **ID:** `x0124` · **slug:** `xr-pcvr-worlds-http` · **status:** `planned` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0123]`  
> **優先度:** PCVR 体感（カタログ参加・モデレーションを HMD から）

体感 1 文: PCVR companion で Catalog Refresh / Join / Kick / Takeover / Organizing Host this room も XR UI から Desktop `session_flow` へ委譲できる。

根拠: [x0123](x0123-xr-pcvr-organizing-host.md) の残り Desktop-only ブロック · x007c Worlds

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| PCVR companion で次を XR→Desktop 委譲: `WorldsRefresh` / `JoinRoom` / `WorldsJoinGuest` / `WorldsHostRoom` / `WorldsTakeover` / `RoomKick` | Quest standalone の Worlds HTTP / Organizing |
| 既存 Desktop `session_flow` 門番・Server Operator / auth epoch を再利用 | XR スレッド上の HTTP/Zenoh |
| カタログ行選択・kick 対象など必要なペイロードを SharedDash または peer queue で Desktop に渡す | Organizing「My worlds」Host CTA のスタブ解除そのもの（別 Slice 可） |

---

## 設計（要点）

```
XR UiAction ─PresentationGate / peer queue─► Desktop session_flow
SharedDash (selection / kick sub / …) ─pull before take─► Desktop
```

x0123 と同型。Host this room は Organizing スタブ解除と揃える。

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | Refresh / Join / JoinGuest 委譲 | planned |
| 2 | Takeover / Kick / HostRoom 委譲 | planned |
| 3 | 単体 + 回帰 | planned |

## 完了条件

1. PCVR companion で上記 UiAction が Desktop-only メッセージではなく Desktop 実行に届く。
2. Server Operator / auth 門番が Desktop 単独操作と同等。
3. standalone Organizing / Worlds HTTP を約束しない。

← [目次](../README.md) · [x0123](x0123-xr-pcvr-organizing-host.md)
