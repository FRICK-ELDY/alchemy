---
id: x0134
slug: accent-cta-discipline
status: done
---

# x0134 — Accent CTA 規律（ベタ塗り抑制）

> **ID:** `x0134` · **slug:** `accent-cta-discipline` · **status:** `done` · **area:** `[client, ui-core, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0133]`  
> **優先度:** ティール Accent 後のガラス感ギャップ（フラット CTA 過多）

体感 1 文: Connect／Login だけ強いティールで、フィールド全選択や Synced はガラス寄りのトーンに戻る。

根拠: x0133 後スクショ · [x0133](x0133-theme-accent-teal.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Dash テキスト欄の select-all／フォーカスが `FIELD_SELECT`／`FIELD_FOCUS`（Accent CTA 塗りではない） | Settings トグル／タブ選択の全面見直し |
| Synced バッジが control idle（BTN）になり Accent CTA と分離 | アイコン atlas；ステッパー；G1 blur |
| Connect／Login 等の明示 CTA は `ACCENT` のまま | 全画面のモックピクセル一致 |

---

## 設計（要点）

* `Color::with_alpha` + `legacy::FIELD_SELECT` = `accent.with_alpha(0.38)`（RGB は Accent SSoT）
* Dash フィールド（Step1／Settings Conn／Home `push_field`）の select-all → `FIELD_SELECT`
* Room Kick フォーカス塗り → `FIELD_FOCUS`（Accent ベタをやめる）
* chrome `SyncBadge` → `BTN`
* 選択カード縁（`SELECT_RING`）・Connect CTA は触らない

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | FIELD_SELECT + Dash／chrome 配線 | **done** |
| 2 | 単体 Green | **done** |

## 完了条件

1. select-all 時にホスト欄が不透明ティール一色にならない。
2. Synced が Connect／Login と同色の Accent 塗りにならない。
3. ui-core／glass／clippy Green。

## 触ったファイル

- `client/ui-core/src/color.rs` / `theme.rs` — `with_alpha` / `FIELD_SELECT`
- `client/app/src/spatial_lens/glass.rs` — re-export
- `client/app/src/system_ui/dash/{mod,chrome,worlds,settings,room}.rs`

← [目次](../README.md) · [x0133](x0133-theme-accent-teal.md)
