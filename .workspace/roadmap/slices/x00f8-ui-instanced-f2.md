---
id: x00f8
slug: ui-instanced-f2
status: done
---

# x00f8 — Dash UI 土台 F2（共通インスタンス描画）

> **ID:** `x00f8` · **slug:** `ui-instanced-f2` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00f7, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F2**  
> **体感 1 文:** Desktop も XR も同じ空間パネルのインスタンス描画になり、角丸・ガラス板が効き、開いているだけで毎フレーム 2MB を流さなくなる。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §3・§8・§10・§13 F2 · [dash_single_board_plan.md](../dash_single_board_plan.md) P1〜P6 · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F2」（AvatarRig 等）とは別物。** 本スライスは **foundation F2**（UI 描画一本化）のみ。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Dash と Spatial Lens が **同じ** 1 prim = 1 quad インスタンスパイプライン（LOD0 / LOD2）を使う | LOD1 ベイク（→ F5）・画素一致 Desktop 仕上げ（→ F3） |
| `GpuUiPrim` / `GpuPanelHeader` のデータ形は維持（`extract.rs` がそのまま動く） | `extract.rs` の UiBuilder 移設（→ F5） |
| 旧 `LayoutTree` / `DrawCmd` → PaintList の薄いアダプタで既存 Dash ページが新描画器に流れる | ページの `view` 全面移植・アダプタ削除（→ F4） |
| 旧 CPU Canvas 経路の **削除**（`rasterize_cpu` / `ui_overlay.wgsl` / `upload_ui_canvas`）。新旧同時描画期間なし（P2） | 5x7 ビットマップ廃止・本格シェーピング（→ F2.5 / `ui-text`） |
| Spatial Lens の `fs_uber_sdf` **画素ごと全 prim ループ廃止**（P5） | hit.rs の Dash 共有（→ F3）・IME（→ F3 / T2） |
| dirty でないフレーム: インスタンスバッファへの **転送ゼロ**（pose 用 Header 更新は可） | Quest 級 GPU の実測完了条件化（§11 どおり目標値扱い） |
| 新規依存クレートを追加しない（既存 wgpu / bytemuck 等の範囲） | `ui-text` 新設・MSDF/ラスタアトラス本線・ユーザーフォント（UF） |
| | Web Surface デモ（→ W1、F2+F2.5 前提） |

---

## ステップ分け（実装順序）

1 スライス・1 PR でもよいが、**マージ可能な境界は次の 4 段**。各段の終わりで「Dual 描画が残っていないこと」を確認する（途中で Desktop=overlay / XR=板+CPU の並存を戻さない）。

| Step | 名前 | やること | 完了の見た目 / 検証 | 触る主な場所 |
|:---|:---|:---|:---|:---|
| **S1** | Instanced pipeline | ✅ **done** — `instanced_prim.wgsl` + `SpatialLensGpu` が 1 prim = 1 quad（LOD0 / LOD2）。**パネル単位 color→直後 depth shell**・**view-space Z** back-to-front（半透明 α 優先; depth shell は最終深度封じ。BTF 下ではパネル間 FS Early-Z 節約は非保証） | naga + 契約テスト Green。Lens draw は新経路のみ | `spatial_lens/shaders/instanced_prim.wgsl`、`gpu.rs` |
| **S2** | Layout adapter | ✅ **done** — `paint_adapter`: DrawCmd → PaintList + index-aligned `DrawMeta`（**clip 保持**）→ GpuUiPrim + `GpuPrimSpan`。ASCII のみ MSDF、混在/CJK は placeholder。Icon は GlyphRun；`close` のみ IconId、他 PNG 名は MUTED 矩形仮置き。ヒット入力は `LayoutTree::hit_test`。Rect 半径 0 | `cargo test -p client paint_adapter` Green | `system_ui/paint_adapter.rs` |
| **S3** | Dash cutover | ✅ **done** — Desktop/XR とも頭前空間板＋`dash_panel`→`SpatialLensGpu`。マウス/レーザーは板 UV→`LayoutTree::hit_test`。`rasterize_cpu`・`UiGpu`・`ui_overlay.wgsl`・`upload_ui_canvas`/`draw_dash` **削除**（Dual なし）。Canvas 固定 960×540 | 描画経路 1 本。毎フレーム 2MB `write_texture` なし | `system_ui/{mod,dash_panel,paint_adapter}.rs`、`surface/desktop`、`surface/xr/{wgpu_session,wgpu_overlays}` |
| **S4** | Dirty / partial upload | ✅ **done** — `SpatialLensGpu::upload` が Header/Prim の CPU ミラー比較で **変化なし → `write_buffer` ゼロ**。少数スロット変更は contiguous run の **partial**（run 過多／**strict majority** dirty=`dirty*2 > n` は Full；半分ちょうどは Partial）。`uber_sdf.wgsl` / `fs_uber_sdf` **削除**。CPU layout/paint スキップは F4 `view` まで非保証 | `plan_prim_upload` / `decide_upload` 単体 + naga/契約。リポジトリに uber ソースなし | `spatial_lens/gpu.rs`、`shaders/` |

### 順序の理由

```mermaid
flowchart LR
    S1["S1: 共通パイプライン"] --> S2["S2: アダプタ"]
    S2 --> S3["S3: Dash 切替 + CPU Canvas 削除"]
    S1 --> S4["S4: dirty + Lens 旧経路削除"]
    S3 --> S4
```

- S1 を先に置き、**切替前に描画器だけを立てる**（x00f6 の「板＋CPU を同時に足す」失敗を繰り返さない）
- S3 で Dash を切る瞬間に旧経路を消す（P2）。フラグで Dual を残さない
- S4 で P4（dirty）と Lens の P5 を閉じ、スライス全体の DoD を満たす

### 置いてよい仮置き / 置いてはいけないもの

| 仮置き可（F2 内） | 禁止 |
|:---|:---|
| Label → Tier-1 ASCII MSDF / 非 ASCII は矩形。未マップ Icon → MUTED 矩形（PNG アトラスは後続） | 新旧 Canvas の並存・feature フラグ Dual |
| `ui-wgpu` を `spatial_lens/gpu` 内に暫定同居（クレート分割は同スライスでも可） | 画素ごと全 prim ループの「最適化版」温存 |
| Desktop を画面空間正射影のパネルとして描く（画素スナップ厳密は F3） | `view` ページ全面書き換えを本スライスに混ぜる |

---

## 完了条件

1. Dash（Desktop・XR）の描画がインスタンスパイプラインのみ。`rasterize_cpu` / `ui_overlay.wgsl` / `upload_ui_canvas` がリポジトリに残っていない。
2. Spatial Lens が同じパイプライン。`fs_uber_sdf` の「パネル内で全 prim を画素ループ」実装が削除されている。
3. dirty でないフレームでインスタンスバッファへの転送が走らない（契約テストまたは明確なゲート）。
4. LayoutTree → PaintList アダプタのテストが Green。既存 Dash 操作（開く・タブ・ヒット）が破綻しない。
5. 新規依存クレートなし。関連 `cargo test -p client`（および触ったクレート）Green。
6. roadmap / feel / foundation の「次の着手」が **F2.5**（または明示した次）を指す。

---

## 触る予定のファイル

- `client/app/src/spatial_lens/{gpu,shaders,prim,mod}.rs` — 共通インスタンス化・旧 uber ループ削除
- `client/ui-wgpu/`（新設する場合）または上記への暫定同居
- `client/app/src/system_ui/{gpu,mod,layout}.rs` — アダプタ・CPU Canvas 削除
- `client/app/src/surface/desktop/` · `surface/xr/{wgpu_session,wgpu_overlays}.rs` — 切替
- `client/ui-core/` — PrimRange / dirty 契約の補強（必要なら）
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md) / Lens 正本

---

## 後続（本スライス外）

| 次 | 内容 |
|:---|:---|
| F2.5 | `ui-text` T1・同梱フォント・5x7 廃止 |
| F3 | Desktop 画素一致・`hit.rs` 共有・IME 受け口 |
| F4 | Settings から `view` 移植 → アダプタ削除 |

← [目次](../README.md) · [foundation](../dash_ui_foundation.md)
