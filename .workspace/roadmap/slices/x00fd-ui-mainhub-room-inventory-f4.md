---
id: x00fd
slug: ui-mainhub-room-inventory-f4
status: done
---

# x00fd — Dash UI 土台 F4.3（MainHub / Room / Inventory / Step1 `view`）

> **ID:** `x00fd` · **slug:** `ui-mainhub-room-inventory-f4` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00fc, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F4.3**  
> **体感 1 文:** 残っていた Dash 本文（MainHub・Room・Inventory・Step1）も、指した場所と見える場所が一致し、時計が動いても本文を組み直さない。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §10 · §13 F4 · [x00fc](x00fc-ui-home-exit-view-f4.md) · [dash_single_board_plan.md](../dash_single_board_plan.md) P3・P4 · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F4」とは別物。** 本スライスは **foundation F4 の第 3 ページ組**。アダプタ削除は全ページ後（次は enter modal 等の残件確認→削除）。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| MainHub（Participation / Organizing）、Room、Inventory、Step1 オペレータ選択、Federation stub が `AdaptedLayout` overlay になる | enter modal の `view` 化・chrome の `view` 化 |
| chrome（タブ・時計・FPS・Logout）は `LayoutTree` のまま。描画経路は 1 本 | `paint_adapter` 削除（全ページ＋残 chrome/enter 整理後） |
| すべてのページ本文は **同じ overlay スロット**（同時に 2 本文 overlay を重ねない） | ページごとの独立 overlay スタック |
| `session_enter_active` 中はページ overlay を出さない | enter modal 自体の `view` 化 |
| Desktop は overlay の paint / hit を in-place 画素スナップ（x00fa 契約） | MSDF グリフのサブピクセル位置 |
| 時計 / FPS ではページ overlay を組み直さない | hover 色の prim 部分更新 |
| Step1 Custom URL 欄は `custom_host_focus` で IME / テキスト入力が通る | CJK 字形品質（→ T2） |
| overlay の各ヒット矩形が、同じ overlay 内の少なくとも 1 つの paint prim 矩形と一致する | ui-core `UiBuilder` への全面載せ替え |
| 新規依存クレートを追加しない | LOD1（→ F5） |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | `PageOverlayKind` に MainHub / Room / Inventory / Step1 / Federation を追加。`page_overlay_kind` / `build_page_view` 配線 |
| **S2** | LayoutTree 本文ビルダを `PageViewBuilder` へ移植。tree 側の当該本文描画を止める |
| **S3** | ヒット＝描画・時計 dirty skip・enter 優先の回帰テスト |
| **S4** | roadmap の次を **アダプタ削除（F4 完了）または F5 / T2** にする |

## 完了条件

1. MainHub / Room / Inventory / Step1（および Federation stub）で overlay が Some。Settings / Home / Exit も従来どおり。同時に複数本文 overlay は無い。
2. `session_enter_active` 中は overlay が None。Cancel がヒットできる。
3. MainHub / Room / Inventory overlay のすべての `AdaptedHit.rect` が、同 overlay のどれかの `PaintPrim.rect` と等しい。
4. `set_time_now` / `tick_fps` がラベルを更新しても、開いているページ overlay の epoch は増えない。
5. 関連 `cargo test -p client` Green。roadmap / feel / foundation の「次の着手」が **アダプタ削除（F4 完了）または F5 / T2** を指す。

## 触ったファイル

- `client/app/src/system_ui/{dash,mod,paint_adapter}.rs`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x00fc](x00fc-ui-home-exit-view-f4.md)
