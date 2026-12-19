---
id: x0143
slug: lock-strip-prune
status: done
---

# x0143 — Step1/Sign in 下バーを共通5タブで無効表示

> **ID:** `x0143` · **slug:** `lock-strip-prune` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0142]`

体感 1 文: Server 選択と Sign in の下バーは通常と同じナビになり、`Exit` 以外はグレーアウトして押せない（当時は 5 タブ。**後続**で Settings は上バー歯車へ移り、下バーは Home/Inventory/Room/Exit）。

根拠: ユーザー要望 · [x0142](x0142-chrome-float-gaps.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `Step1Operator` / `Step1FederationStub` / `Step2Auth` の locked strip から `Worlds` / `Streaming` / `My Shop` / `Market` を描かない | MainHub / Dash の実タブ構成変更 |
| locked 下バーは `Home` / `Inventory` / `Room` / `Exit` を描く（**後続**: Settings は上バー右端歯車へ移設。locked 時は MUTED・非ヒットのまま） | ラベルの font metrics 自体の調整 |
| `Home` / `Inventory` / `Room`（＋上バー Settings 歯車）は `MUTED`・非ヒット、`Exit` はヒットを残す | |
| 下バーラベル rect を縦中央寄りにする | 上バーラベル配置の再設計 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | chrome / テスト | done |

## 完了条件

1. Server / Sign in 下バーに `Worlds` / `Streaming` / `My Shop` / `Market` が出ない。
2. `Home` / `Inventory` / `Room` / `Settings` は押せず、`Exit` は押せる。
3. clippy / 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/chrome.rs`
- `client/app/src/system_ui/mod.rs`
- `client/ui-core/src/builder.rs`（locked tab strip / 非ヒット）
- `.workspace/roadmap/slices/x0143-lock-strip-prune.md`

← [目次](../README.md) · [x0142](x0142-chrome-float-gaps.md)
