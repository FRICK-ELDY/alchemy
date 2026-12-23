---
id: s-1044
slug: liltoon-texture-slots
status: planned
area: [protocol, shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1042, s-1043]
---

# s-1044 — lilToon テクスチャスロット統合（BaseColor / Normal / ShadowMask / Emission / AlphaMask）

> 対応 Issue: [#1044](https://github.com/FRICK-ELDY/alchemy/issues/1044)

**届ける結果（体感 1 文）:** `LilToonMaterial` の BaseColor・法線マップ（TBN）・影マスク・Emission・AlphaMask スロットに `Texture2D` 参照を割り当てて描画でき、`StaticMesh` の GLB ベースカラーテクスチャも Toon パスで正しく反映される。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 5）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `LilToonMaterial` に 5 つの `ComponentRef { accepts: Some(ComponentRole::Texture) }` スロット（`BaseColorTex`・`NormalTex`・`ShadowMaskTex`・`EmissionTex`・`AlphaMaskTex`）と `NormalScale`・`MainUvScaleOffset`（`F32x4`）を追加する | MatCap テクスチャのブレンドモードと光沢パラメータ（[s-1045](s-1045-liltoon-rim-matcap-specular.md)） |
| `shader_toon.wgsl` と `toon_pipeline.rs` の `@group(1)` BindGroupLayout を拡張し、接空間 TBN 法線展開（`in.tangent` を使用、退化タンジェント時は安全フォールバック）、影強度マスク乗算、Emission マップ加算、AlphaMask 乗算をすべて uniform control flow 内（`discard` より前）でサンプリングする | Opaque / Cutout / Transparent のブレンド状態切替（[s-1046](s-1046-liltoon-alpha-cull-outline.md)） |
| 未設定・未ロード・無効参照の各スロットは 1×1 白または 1×1 平坦法線フォールバックへ安全に解決し、`StaticMesh` が GLB 内蔵 `baseColorTexture` を持つ場合は Toon パスでも `toon_default_bg` 固定にせずバインドする | 2nd UV チャンネルやマルチテクスチャ UV アニメーション（UV スクロールは後続または Dual-AST 側で表現） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`known.rs` に lilToon テクスチャ参照・UV スケール／オフセット・法線スケールフィールドが追加され、検証テストが緑
- [ ] `toon_pipeline.rs` と `shader_toon.wgsl` の `@group(1)` レイアウトが全スロット対応で一致し、BindGroup キャッシュが毎フレーム再生成を行わない
- [ ] `draw_prepare.rs` / `draw_pass.rs` で `StaticMesh` GLB ベースカラーテクスチャおよび `Texture2D` 参照が Toon パスへ正しくバインドされるテストが緑
- [ ] 未設定・破損・無効化 `Texture2D` 参照時の 1×1 デフォルトフォールバックおよび退化タンジェント時の非 NaN 検証テストが緑
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/known.rs`
- `client/shared-sim/src/scene_store/components/assets/materials/lil_toon.rs`
- `client/app/src/material/` · `client/app/src/scene/gpu/{toon_pipeline.rs,draw_prepare.rs,draw_pass.rs}`
- `client/app/src/shader_toon.wgsl`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1042](s-1042-texture2d-asset-and-gpu-cache.md) · [s-1043](s-1043-liltoon-material-core-lighting.md) · [s-1045](s-1045-liltoon-rim-matcap-specular.md)
