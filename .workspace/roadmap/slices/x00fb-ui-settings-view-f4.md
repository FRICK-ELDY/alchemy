---
id: x00fb
slug: ui-settings-view-f4
status: done
---

# x00fb — Dash UI 土台 F4.1（Settings `view`・dirty・ヒット＝描画）

> **ID:** `x00fb` · **slug:** `ui-settings-view-f4` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00fa, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F4.1**  
> **体感 1 文:** Settings を指したとき、当たる場所と見える場所が同じになり、時計や FPS が動いても Settings 本文を毎フレーム組み直さない。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §10 · §11 · §13 F4 · [dash_single_board_plan.md](../dash_single_board_plan.md) P3・P4 · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F4」とは別物。** 本スライスは **foundation F4 の第 1 ページ**（Settings）のみ。Home / Exit は [x00fc](x00fc-ui-home-exit-view-f4.md)。アダプタ削除は全ページ後。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Settings 本文が `LayoutTree` ではなく `build_settings_view` → [`AdaptedLayout`](../../client/app/src/system_ui/paint_adapter.rs) で PaintList / ヒットを出す | Home / Room / Inventory / Exit / onboarding の `view` 移植（→ F4.2+） |
| chrome（タブ・時計・FPS）は当面 `LayoutTree`。描画は `paint_adapter` で 1 本のまま | `paint_adapter` 削除 |
| `session_enter_active` 中は Settings overlay を出さない（enter modal が描画・ヒットとも最前面） | enter modal 自体の `view` 化 |
| Desktop は Settings overlay の paint / hit を **in-place** 画素スナップ（x00fa 契約） | MSDF グリフのサブピクセル位置 |
| 時計・FPS 更新では **Settings overlay を組み直さない**（chrome の tree だけ） | hover / press の色だけを prim 部分更新（InteractionState 本線は後続） |
| Settings の各ヒット矩形が、同じ overlay 内の少なくとも 1 つの paint prim 矩形と一致する | ui-core `UiBuilder` への全面載せ替え（手書き `SettingsViewBuilder` は本スライス許容） |
| 新規依存クレートを追加しない | CJK / `rustybuzz`（→ T2）・LOD1（→ F5） |

---

## すでに入っているもの

Settings overlay・enter 優先・Desktop in-place snap は F3 後続の修正として **main に入済**。本スライスはそれを F4.1 として固定し、dirty とヒット＝描画テストを足す。

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | Settings 本文 = `AdaptedLayout` overlay。chrome は `LayoutTree`。enter 中は overlay なし。Desktop は overlay を in-place スナップ（**landed**） |
| **S2** | 時計 / FPS 経路は tree のみ再構築。Settings overlay は状態が変わらない限り保持（**done**） |
| **S3** | Settings ヒット矩形＝ overlay 内 paint 矩形のテスト。enter 優先の回帰は維持（**done**） |
| **S4** | roadmap の次を **F4.2（Home / Exit `view`）** にする。アダプタ削除は全ページ後 |

## 完了条件

1. Settings タブ開放中、`SystemUi::settings_overlay()` が Some。他タブ・enter 中は None。
2. `set_time_now` / `tick_fps` がラベルを更新しても、Settings overlay の prim / hit 列は組み直されない（同一内容を保持）。
3. Settings overlay のすべての `AdaptedHit.rect` が、同 overlay のどれかの `PaintPrim.rect` と等しい。
4. Settings から session enter したとき Cancel がヒットできる（既存回帰）。
5. 関連 `cargo test -p client` Green。roadmap / feel / foundation の「次の着手」が **F4.2（Home / Exit）** を指す。

## 触ったファイル

- `client/app/src/system_ui/mod.rs`（chrome-only rebuild・epoch・テスト）
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md)
