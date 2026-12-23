---
id: s-1046
slug: liltoon-alpha-cull-outline
status: planned
area: [protocol, shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1045]
---

# s-1046 — lilToon 透過モード（Opaque / Cutout / Transparent）・カリング・アウトライン拡張

> 対応 Issue: [#1046](https://github.com/FRICK-ELDY/alchemy/issues/1046)

**届ける結果（体感 1 文）:** `LilToonMaterial` で描画モード（Opaque / Cutout / Transparent）・カリング（Back / Front / Off）・アルファカットオフ・アウトライン（幅マスク・距離補正・色乗算）を切り替えられ、不透明→透過の順で破綻なく描画される。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 7）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `LilToonMaterial` に `RenderMode`（`0=Opaque / 1=Cutout / 2=Transparent`）、`CullMode`（`0=Back / 1=Front / 2=Off`）、`AlphaCutoff`（`0.0..=1.0`）、およびアウトライン拡張（`OutlineColor`・`OutlineWidth`・`OutlineDistanceScale`・`OutlineBaseColorMix`・`OutlineWidthMaskTex` 参照）を追加する | 前髪／瞳のステンシル抜き（Stencil マスク多段パス）や Order-Independent Transparency (OIT) |
| `toon_pipeline.rs` に `(RenderMode, CullMode)` の静的パイプラインバリアント表を用意し、`draw_prepare.rs` / `draw_pass.rs` で **Opaque / Cutout パス（深度書込 ON）→ Transparent パス（深度書込 OFF・カメラ距離降順ソート・`ALPHA_BLENDING`）** の描画順を保証する | 透過オブジェクト単位のサブメッシュ三角形ソート |
| `shader_toon.wgsl` で Cutout 時の `alpha < cutoff` 棄却をテクスチャサンプリング後に実行し、アウトライン幅が `0.0`（かつ co-editing presence 非アクティブ）時はアウトラインドローコール自体をスキップする | 毎フレームのパイプライン再生成（起動時に全バリアント構築済み） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`known.rs` に `RenderMode` / `CullMode` / `AlphaCutoff` / アウトライン拡張フィールドが追加され、fail-closed 検証テストが緑
- [ ] `toon_pipeline.rs` が `(RenderMode, CullMode)` バリアント（Opaque / Cutout / Transparent × Back / Front / Off）を構築し、`draw_prepare.rs` / `draw_pass.rs` で不透明→透過の距離降順描画順テストが緑
- [ ] アウトライン幅 0 かつ presence 非アクティブ時のアウトラインドローコールスキップ、距離補正クランプ（最大幅 `MAX_OUTLINE_WIDTH` 遵守）、`AlphaCutoff` の境界テストが緑
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/known.rs`
- `client/client-core/src/material.rs`
- `client/shared-sim/src/scene_store/components/assets/materials/lil_toon.rs`
- `client/app/src/scene/gpu/{toon_pipeline.rs,draw_prepare.rs,draw_pass.rs}` · `client/app/src/shader_toon.wgsl`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1045](s-1045-liltoon-rim-matcap-specular.md) · [s-1053](s-1053-unity-liltoon-import-mapper.md)
