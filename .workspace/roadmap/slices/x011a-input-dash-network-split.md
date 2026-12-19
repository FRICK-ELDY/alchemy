---
id: x011a
slug: input-dash-network-split
status: done
---

# x011a — system_ui / desktop 入力経路切り出し + dash/network 次段分割（P2-2）

> **ID:** `x011a` · **slug:** `input-dash-network-split` · **status:** `done` · **area:** `[client, host-server, docs]` · **depends_on:** `[x010c, x010d]`  
> **優先度:** improvement-plan 2026-12-02 **P2-2**

目標: 入力経路を保証単位で切り出し（`keyboard_sink` / `ime` / `focus` + Desktop `ime_flow`）、x010c が残した dash 次単位（`state` / `chrome` / `home`）と network 次単位（`subscription` / `coordinator`）を挙動不変で分割する。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P2-2 · [opus-specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/opus/opus-specific-weaknesses-2026-12-02.md) · [gpt-specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/gpt/gpt-specific-weaknesses-2026-12-02.md) · [x010c](x010c-dash-sim-network-split.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| XR KB → Direct / IME queue の分岐が `keyboard_sink` 純関数に集約され、単体で秘密欄否定を固定できる | P0-1 の前景 HWND ゲートや秘密欄直接入力の**再設計**（x010d 済み） |
| Desktop IME poll / allow / discard 通知が `ime_flow` にあり、`desktop/mod.rs` は呼び出し側に留まる | macOS/Linux XR IME パリティ；TSF 以外の入力経路 |
| `dash/{state,chrome,home}.rs` があり、公開 `DashState` / `build_*` 到達性は分割前と同等 | Dash UI 見た目の再設計；`dash/mod.rs` の tests 細分割 |
| `network_worker/{types,coordinator}.rs` と client `bus/frame/subscription`（interest Moore）が分割され、公開 spawn / plan API は現状と同等 | ワイヤ契約変更；cell/lod 配信アルゴリズム変更；`bus/frame.rs` の apply 本体さらなる細分割 |
| `cargo test -p client` / `cargo test -p host-server` Green | 新規 E2E |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 + improvement-plan 完了条件 | **done** |
| 1 | `system_ui/{keyboard_sink,ime,focus}` + `desktop/ime_flow` | **done** |
| 2 | `dash/{state,chrome,home}` | **done** |
| 3 | `network_worker/{types,coordinator}` + `bus/frame` interest → `subscription` | **done** |
| 4 | 単体 Green + P2-2 closed | **done** |

## 完了条件

1. `client/app/src/system_ui/{keyboard_sink,ime,focus}.rs` があり、KB 経路の秘密欄否定が純関数テストで固定されている。
2. `client/app/src/surface/desktop/ime_flow.rs` が IME poll / allow sync を持つ。
3. `client/app/src/system_ui/dash/{state,chrome,home}.rs` がある。
4. `client/host-server/src/network_worker/{types,coordinator}.rs` と client interest subscription モジュールがある。
5. `cargo test -p client` / `cargo test -p host-server` Green。
6. improvement-plan P2-2 が **完了（x011a）** 表記。

## やらない

- 認証・署名・fail-closed の緩和
- 新規依存追加
- SendInput / 秘密欄の仕様変更（x010d の保証を崩さない）
- sim/mod.rs の追加分割（別帯）

← [目次](../README.md) · [x010c](x010c-dash-sim-network-split.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
