---
id: x00fc
slug: ui-home-exit-view-f4
status: done
---

# x00fc — Dash UI 土台 F4.2（Home / Exit `view`）

> **ID:** `x00fc` · **slug:** `ui-home-exit-view-f4` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00fb, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F4.2**  
> **体感 1 文:** Home と Exit も Settings と同じく、指した場所と見える場所が一致し、時計が動いても本文を組み直さない。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §10 · §13 F4 · [x00fb](x00fb-ui-settings-view-f4.md) · [dash_single_board_plan.md](../dash_single_board_plan.md) P3・P4 · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F4」とは別物。** 本スライスは **foundation F4 の第 2 ページ組**（Home 本文 + Exit）。アダプタ削除はしない。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `DashTab::Home` 本文（ログイン／登録、サインイン後の Home、Create world）と `DashTab::Exit` 本文が `AdaptedLayout` overlay になる。Step2Auth も Home overlay | MainHub（Participation / Organizing）、Room、Inventory、Step1 オペレータ選択（→ F4.3+） |
| chrome（タブ・時計・FPS・Logout）は `LayoutTree` のまま。描画経路は 1 本 | `paint_adapter` 削除 |
| Settings / Home / Exit は **同じ overlay スロット**（同時に 2 本文 overlay を重ねない） | ページごとの独立 overlay スタック |
| `session_enter_active` 中はページ overlay を出さない（enter modal が最前面） | enter modal の `view` 化 |
| Desktop は overlay の paint / hit を in-place 画素スナップ（x00fa / x00fb と同じ口） | MSDF グリフのサブピクセル位置 |
| 時計 / FPS ではページ overlay を組み直さない（x00fb S2 を Home / Exit にも適用） | hover 色の prim 部分更新（InteractionState 本線は後続） |
| Home のテキスト欄は既存 IME 契約を維持（`accepts_text_input`・Commit / Preedit） | CJK 字形品質（→ T2） |
| overlay の各ヒット矩形が、同じ overlay 内の少なくとも 1 つの paint prim 矩形と一致する | ui-core `UiBuilder` への全面載せ替え（`PageViewBuilder` は可） |
| 新規依存クレートを追加しない | LOD1（→ F5） |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | `settings_view` → `page_view` 一般化。`page_overlay_kind` / `build_page_view`（**done**） |
| **S2** | Exit 本文を `build_exit_view` へ。tree 側の Exit 描画を止める（**done**） |
| **S3** | Home 本文（login / signed-in / create / Step2）を `build_home_view` へ。IME WidgetId 維持（**done**） |
| **S4** | ヒット＝描画テスト（Home・Exit）。enter 優先の回帰。時計 tick で epoch が増えないこと（**done**） |
| **S5** | roadmap の次を **F4.3（MainHub / Room / Inventory）** にする（→ [x00fd](x00fd-ui-mainhub-room-inventory-f4.md) **done**） |

## 完了条件

1. Home タブ（Dash 本文として出るとき）と Exit タブで overlay が Some。Settings タブでは従来どおり Settings overlay。同時に複数本文 overlay は無い。
2. `session_enter_active` 中は overlay が None。Cancel がヒットできる。
3. Home のフォーカス欄で `WindowEvent::Ime::Commit` が入る既存テストが Green。
4. Home / Exit overlay のすべての `AdaptedHit.rect` が、同 overlay のどれかの `PaintPrim.rect` と等しい。
5. `set_time_now` / `tick_fps` がラベルを更新しても、開いているページ overlay の epoch は増えない。
6. 関連 `cargo test -p client` Green。roadmap / feel / foundation の「次の着手」が **F4.3** を指す。

## 触ったファイル

- `client/app/src/system_ui/{dash,mod}.rs`（`PageViewBuilder`・`build_home_view` / `build_exit_view`・`page_view`）
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x00fb](x00fb-ui-settings-view-f4.md)
