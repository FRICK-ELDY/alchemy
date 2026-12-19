---
id: x0100
slug: ui-context-radial-view
status: done
---

# x0100 — context_radial `view` 化（AdaptedLayout 直構築）

> **ID:** `x0100` · **slug:** `ui-context-radial-view` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00ff, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / radial view 後続**  
> **体感 1 文:** Context 輪も Dash と同じく、見た目が AdaptedLayout から一発で出る（LayoutTree→adapt の二段構えが終わる）。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §10 · [x00ff](x00ff-ui-paint-adapter-removal-f4.md) · [dash_single_board_plan.md](../dash_single_board_plan.md) · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F4」とは別物。** 本スライスは foundation F4 完了後の **radial 残件**。F5 / XR IME は保証しない。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `rebuild_layout` → `build_context_view(out: &mut AdaptedLayout, …)`（幾何・色・ラベル・クロスヘア同等） | 極座標 Arc と描画 AABB の一致（`AdaptedHit` は足さない） |
| Desktop / XR の保持が `AdaptedLayout` | `LayoutTree` / `adapt_layout_tree` の型・テスト用関数の削除 |
| `pack_board` が `&AdaptedLayout` を受け、`adapt_layout_tree` を呼ばない | F5（LOD1 / UiBuilder 全面載せ替え） |
| 極座標 `hit_zone` / release-to-click / leave-pad は不変 | XR IME・サブメニュー階層 |
| 新規依存クレートを追加しない | hover 色の prim 部分更新（pointer 毎 dirty → 全再構築は現状どおり） |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | 本スライス発行・roadmap「次の着手」を x0100 へ |
| **S2** | `build_context_view` + クロスヘア等の契約テスト |
| **S3** | `pack_board` / Desktop / XR を Adapted 入力へ。本番から adapt 除去 |
| **S4** | コメント・roadmap 完了反映・`cargo test -p client` |

## 完了条件

1. radial open 時、描画入力が `AdaptedLayout`（LayoutTree 経由なし）。
2. `pack_board` が `adapt_layout_tree` を呼ばない。
3. Save の release-to-click・leave-close・クロスヘア描画の既存／更新テストが Green。
4. 関連 `cargo test -p client` Green。
5. feel / foundation / README の次が **F5** または **XR IME**（radial view 残件なし）。

## 触ったファイル

- `client/app/src/context_radial/mod.rs`
- `client/app/src/system_ui/{dash_panel,paint,dash,mod}.rs`
- `client/app/src/surface/{desktop,xr}/…`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x00ff](x00ff-ui-paint-adapter-removal-f4.md)
