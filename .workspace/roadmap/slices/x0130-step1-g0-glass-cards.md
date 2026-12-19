---
id: x0130
slug: step1-g0-glass-cards
status: done
---

# x0130 — Step1 に G0 ガラス見た目を配線

> **ID:** `x0130` · **slug:** `step1-g0-glass-cards` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x00ec, x00f8, x0126]`  
> **優先度:** 体験本線 G0 の Dash コンテンツ適用（U0 Dual ではない）

体感 1 文: Step1 の接続先カード／ボタン／入力が角丸＋薄い縁＋内側グラデの G0 ガラス語彙で見える（背景ブラーなし）。

根拠: [feel_edit_experience.md](../feel_edit_experience.md) §4.4 G0 · [x00ec](x00ec-glass-material-g0.md) · [x00f8](x00f8-ui-instanced-f2.md) · [memo/step1-connection-profile.md](../memo/step1-connection-profile.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Step1 の Direct パネル・Connections/Recent 行・Connect/Delete・入力欄・Federation フッターが `card_payload` または `control_payload` + `SHELL_BORDER` で描画される | 上下クローム全面の G0 配線 |
| Desktop Dash の既存 RoundedBox GPU 経路に payload を載せる（U0 Dual 復活なし） | G1 背景ブラー；Theme Accent のティール化 |
| 選択リングをシャープ外側矩形から角丸／縁色表現に寄せる | ヘルス／人数／ステッパー／ロゴ／i18n；Settings Connection 面への横展開必須 |

---

## 設計（要点）

```
AdaptedViewBuilder::push_rect_styled (next_key)
  └─ PageViewDashExt::{push_card, push_card_selected, push_control}
        └─ worlds.rs Step1 のみ差し替え
```

* `push_rect_bound` は binding 固定のため Dash 連続キーと混ぜない
* 色は既存 G0 `CARD_FILL` / `ACCENT` / `FIELD*` / `CONTROL_IDLE`。ローカル `DIRECT_PANEL` / `LIST_ROW` は廃止
* 選択時は `glass::card_selected_payload` + `select_ring_border_packed`（`SELECT_RING.packed()`）。Theme `ROW_SELECT` 塗りとは別語彙（後続で揃えてよい）
* Home `push_field` は意図的に flat のまま（本スライス = Step1 先行）

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `push_rect_styled` + packing テスト | **done** |
| 2 | `push_card` / `push_control` + Step1 配線 | **done** |
| 3 | 単体 Green | **done** |

## 完了条件

1. Step1 の主要パネル／行／ボタン／フィールドの GPU pack に non-zero card/control payload と border が載る。
2. U0 Dual・G1 blur・chrome 全面・Accent 変更を導入しない。
3. 関連 `cargo test`（paint / Step1）が Green。

## 触ったファイル

- `client/app/src/system_ui/paint.rs` — `push_rect_styled` + packing テスト
- `client/app/src/system_ui/dash/mod.rs` — `push_card` / `push_card_selected` / `push_control`
- `client/app/src/system_ui/dash/worlds.rs` — Step1 差し替え
- `client/app/src/system_ui/mod.rs` — Step1 glass payload 断言

← [目次](../README.md) · [x00ec](x00ec-glass-material-g0.md) · [x0126](x0126-step1-frick-public-list.md)
