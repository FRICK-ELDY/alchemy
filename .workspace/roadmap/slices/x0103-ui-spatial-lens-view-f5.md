---
id: x0103
slug: ui-spatial-lens-view-f5
status: done
---

# x0103 — Spatial Lens AdaptedLayout view（foundation F5.1）

> **ID:** `x0103` · **slug:** `ui-spatial-lens-view-f5` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00ff, x0100, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F5.1**  
> **体感 1 文:** Hierarchy / Inspector の板も、指した場所と見える場所が Dash と同じ view→pack 経路から出る。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §8 · §13 F5 · [feel_edit_experience.md](../feel_edit_experience.md) · [dash_single_board_plan.md](../dash_single_board_plan.md)

> **LOD1 は本スライス外（F5.2）。** 真の `UiBuilder` スタック載せ替えもしない。現行 Dash と同じ **AdaptedLayout / AdaptedViewBuilder** に寄せる。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `build_lens_view` → `AdaptedLayout` → pack で Header/Prim を出す | LOD1 ベイク（→ F5.2） |
| Hierarchy / Inspector / SoftLease chrome が現行と同等に描ける | 真の `UiBuilder` スタック・座標なし layout |
| DirectNumber フィールドと `binding_id`（既存 `INSPECT_FIELD_*` / hierarchy） | CJK Lens ラベル |
| paint key = `binding_id`（Decor ラベルは 0）。本番入力は `pick_panel` | AdaptedHit 入力配線・hover 色の prim 部分更新 |
| `pack_personal_lens` の GpuUiPrim 直書きを本番経路から外す | `pack_demo_panel` のデモ用途温存可 |
| 新規依存クレートを追加しない | ネット揮発スクラブ / Grab 離し Commit・XR への Personal Lens 新規配線 |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | 本スライス発行・`DrawMeta` DirectNumber / glass payload・`pack_paint_to_gpu` 拡張（**done**） |
| **S2** | `build_lens_view`（canvas y-down）・`pack_personal_lens` thin wrapper（**done**） |
| **S3** | 契約テスト（paint key=`binding_id`・DirectNumber・MSDF binding=0・Y 回帰）・Desktop 配線維持（**done**） |
| **S4** | roadmap の次を **F5.2 LOD1** へ（**done**） |

## 完了条件

1. Personal Lens 本番 pack が `build_lens_view` → `AdaptedLayout` → `pack_paint_to_gpu` 経由である。
2. DirectNumber（Hierarchy entity / Inspector POS / SoftLease holder）が残る。
3. Interactive paint の `NodeKey` / pack 後 `GpuUiPrim.binding_id` が一致する（本番入力は `pick_panel`；AdaptedHit 非配線）。
4. MSDF 装飾ラベルの `binding_id` は 0。関連 `cargo test -p client` Green。
5. feel / foundation / README の次が **F5.2 LOD1**。

## 触ったファイル

- `client/app/src/system_ui/{paint,dash_panel}.rs`（`LabelText` / DirectNumber pack；layout・facet の `WidgetId::SpatialLens` はレビュー後に撤回）
- `client/app/src/spatial_lens/{extract,mod}.rs`
- `client/ui-core/src/paint.rs`（`PaintKind::DirectNumber`）
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x0102](x0102-ui-xr-ime-candidate-bridge.md)
