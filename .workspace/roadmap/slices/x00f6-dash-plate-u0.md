---
id: x00f6
slug: dash-plate-u0
status: done
---

# x00f6 — U0 公式 Dash 板経路（シェル＋Chrome）

> **ID:** `x00f6` · **slug:** `dash-plate-u0` · **status:** `reverted` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x000f, x00ba, x00ec, x00ed]`  
> **優先度:** 体験本線 **U0**（UIX）— **撤回**  
> **体感 1 文（当時）:** XR で公式 Dash を開くと板上に Shell／Chrome が乗る。  
> **撤回理由:** Desktop=overlay／XR=板＋CPU 全面テクスチャ重ねの **Dual** を本番 Dash に直結し、dirty 未ゲート・レイアウト二重化を招いた。VR 顔である Dash を妥協経路にしたため戻す。

差し替え正本: [dash_single_board_plan.md](../dash_single_board_plan.md)

---

## 保証する / しない（撤回後）

| 保証する | 保証しない |
|:---|:---|
| 本スライスの板 Dual 実装はツリーに残さない | ガラス見た目の完成（→ 単一板計画 U-R3） |
| G0 `glass.rs`・Personal Lens Uber-SDF・L2 Laser は残置 | U0.1 本文 prim 化（草稿破棄） |

## 完了条件（撤回）

1. XR から `pack_official_dash` / `plate_chrome` / Dash 用 `SpatialLensGpu` 重ね描画を除去。
2. `spatial_lens/dash_board.rs` 削除。CPU `dash_quad` 単一経路に戻す。
3. roadmap / feel が Dual 再開を本線としない（単一板計画を指す）。

## 教訓（再実施禁止）

- 第二レンダラを足して第一を止めない「過渡」
- XR だけ板・Desktop 後回しによる Dual 固定化
- 毎フレーム pack / 無制限 per-pixel prim を Dash 本文に直結

← [目次](../README.md) · [単一板計画](../dash_single_board_plan.md)
