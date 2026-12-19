---
id: x0131
slug: dash-g0-glass-followthrough
status: done
---

# x0131 — Dash G0 ガラス横展開（push_field / Settings Conn / chrome）

> **ID:** `x0131` · **slug:** `dash-g0-glass-followthrough` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0130]`  
> **優先度:** x0130 の非対称解消＋接続先 Settings／クロームの同語彙化

体感 1 文: Home 入力・Settings Connection profile・クロームのボタン／タブ（active・hot）／Enter モーダル板が Step1 と同じ G0 角丸＋縁で見える（全幅 BAR は flat）。

根拠: [x0130](x0130-step1-g0-glass-cards.md) · [feel_edit_experience.md](../feel_edit_experience.md) §4.4 G0

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `push_field` が `control_payload` を使う | Settings の Laser / Hierarchy / Server Operator 全面の一括配線 |
| Settings **Connection profile** の Switch 行・Edit 欄・Use/Apply が card/control | G1 blur；Accent ティール化；Home 全ボタンの網羅必須 |
| chrome の Login/Logout/Synced/Close／タブ（active・hot）／Enter モーダル板＋Cancel が card または control | 全幅 BAR・進捗 track/fill・緑ステータス帯・log 内面（flat）；透明 idle タブの縁 |

---

## 設計（要点）

* x0130 の `push_card` / `push_control` を再利用。新規 paint API は足さない
* chrome 全画面 BG・edge-to-edge BAR は flat（角で BG が覗かない）
* 可変幅／非インタラクティブ表示（進捗 fill、緑レベル帯、log 面）は flat — control 半径が half-size を超える縮退を避ける
* idle タブ（α=0）は縁が出ないよう `push_rect` のまま

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | push_field + Settings Conn | **done** |
| 2 | chrome 配線 | **done** |
| 3 | 単体 + clippy | **done** |

## 完了条件

1. Home `push_field`・Settings Connection・chrome 主要コントロールの meta に card/control payload がある。
2. Laser/Hierarchy 全面・Accent 変更・blur を導入しない。
3. 関連テスト + `clippy -D warnings` Green。

## 触ったファイル

- `client/app/src/system_ui/dash/mod.rs` — `push_field` → `push_control`
- `client/app/src/system_ui/dash/settings.rs` — Connection profile card/control
- `client/app/src/system_ui/dash/chrome.rs` — BAR / ボタン / Enter モーダル
- `client/app/src/system_ui/mod.rs` — 断言

← [目次](../README.md) · [x0130](x0130-step1-g0-glass-cards.md)
