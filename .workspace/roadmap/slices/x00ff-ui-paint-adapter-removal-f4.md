---
id: x00ff
slug: ui-paint-adapter-removal-f4
status: done
---

# x00ff — Dash UI 土台 F4 完了（chrome / enter `view`・`paint_adapter` 削除）

> **ID:** `x00ff` · **slug:** `ui-paint-adapter-removal-f4` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00fd, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F4 完了**  
> **体感 1 文:** Dash の枠（タブ・時計）も入室モーダルも、指した場所と見える場所が同じ経路から出る。ページ用アダプタという二段構えは終わる。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §10 · §13 F4 · [x00fd](x00fd-ui-mainhub-room-inventory-f4.md) · [dash_single_board_plan.md](../dash_single_board_plan.md) P3・P4 · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F4」とは別物。** 本スライスは **foundation F4 完了**（chrome / enter の `view` 化 + Dash 経路から `adapt_layout_tree` を外す + モジュールを `paint` へリネーム）。`context_radial` の LayoutTree 変換は残す。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Dash chrome（タブ・時計・FPS・Login/Logout 等）と enter modal が `AdaptedLayout` 直構築 | `context_radial` の `view` 化・`LayoutTree` 全廃 |
| Dash pack が chrome + page とも `AdaptedLayout`（`adapt_layout_tree` を Dash 経路で呼ばない） | ui-core `UiBuilder` への全面載せ替え |
| hit = paint（chrome / enter 含む Dash）。enter 中は page overlay なし | hover 色の prim 部分更新 |
| Desktop は chrome / page の in-place 画素スナップ（x00fa 契約） | MSDF グリフのサブピクセル位置 |
| 時計 / FPS では page overlay を組み直さない | LOD1（→ F5） |
| `paint_adapter.rs` を `paint.rs` へリネーム。`adapt_layout_tree` は radial 向けに残す | モジュール丸ごとゼロ行削除（pack 型は残る） |
| 新規依存クレートを追加しない | XR IME |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | 本スライス発行・roadmap「次の着手」を x00ff へ |
| **S2** | chrome / enter を `PageViewBuilder` へ移植。`SystemUi` hit を `AdaptedHit` に寄せる |
| **S3** | `dash_panel` の Dash pack を Adapted 入力へ。board（radial）のみ LayoutTree→adapt |
| **S4** | `paint_adapter` → `paint` リネーム・契約テスト・次を F5 / XR IME / radial view 後続へ |

## 完了条件

1. Dash 開時、chrome（± enter）が `AdaptedLayout`。`session_enter_active` 中は page overlay が None で Cancel がヒットできる。
2. Dash pack 経路で `adapt_layout_tree` を呼ばない（radial `pack_board` は可）。
3. chrome / enter のすべての `AdaptedHit.rect` が、同 layout 内のどれかの `PaintPrim.rect` と等しい。
4. `set_time_now` / `tick_fps` がラベルを更新しても、開いているページ overlay の epoch は増えない。
5. モジュール名が `paint`（旧 `paint_adapter`）。関連 `cargo test -p client` Green。roadmap の次が **F5** または **XR IME** / radial view 後続。

## 触ったファイル

- `client/app/src/system_ui/{dash,mod,dash_panel,paint}.rs`（旧 `paint_adapter`）
- `client/app/src/surface/{desktop,xr}/…`（pack シグネチャ追随）
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x00fd](x00fd-ui-mainhub-room-inventory-f4.md)
