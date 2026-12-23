---
id: s-1043
slug: liltoon-material-core-lighting
status: planned
area: [protocol, shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-1041]
---

# s-1043 — `LilToonMaterial` コンポーネントと基本ライティング（1影・2影・光源制御）

> 対応 Issue: [#1043](https://github.com/FRICK-ELDY/alchemy/issues/1043)

**届ける結果（体感 1 文）:** 標準 Toon として `LilToonMaterial` コンポーネントをアタッチし、BaseColor・1影／2影（色・境界・ぼかし・強度）・AsUnlit・環境光／逆光制御・Emission を Inspector からリアルタイム編集できる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 4）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::LilToonMaterial = 39`（帯域 `3900..=3999`、`ComponentRole::Material`、`Assets / Materials`、タイトル `"lilToon"`）を登録し、BaseColor・`Shader Ref`・1影（色・強度・境界・ぼかし）・2影（色・強度・境界・ぼかし）・光源制御（`AsUnlit`・環境光寄与・光源色制限・影への主光源色適用）・Emission を SceneStore フィールドとして公開する | テクスチャスロット参照・法線マップ展開（[s-1044](s-1044-liltoon-texture-slots.md)） |
| `client/client-core/src/material.rs` の `MaterialToonUniform` を 16 バイトアライン準拠で拡張し、全フィールドの `sanitized()` が非有限値（`NaN` / `±Inf`）および範囲外値を fail-closed クランプして GPU シェーディングで `NaN` を出さない | リムライト拡張・MatCap ブレンド・光沢（[s-1045](s-1045-liltoon-rim-matcap-specular.md)） |
| `client/app/src/shader_toon.wgsl` を lilToon コア仕様（1影/2影の 2 段ランプ・`AsUnlit` ブレンド・環境光／最小輝度クランプ・`FrameLights` 共通契約）へクリーンルーム再実装し、`MaterialTableCpu` で `LilToonMaterial` の pending / draft スクラブを PSO 再ビルドなしで即時反映する | Opaque / Cutout / Transparent 切替とカリング・アウトライン拡張（[s-1046](s-1046-liltoon-alpha-cull-outline.md)）、Unity HLSL の直接流用 |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs}` に `LILTOON_*` 基本フィールド（帯域 `3900..=3920`）が登録され、検証テストが緑
- [ ] `client/shared-sim/src/scene_store/components/assets/materials/lil_toon.rs` に `LILTOON_MATERIAL_COMPONENT_SPEC` と `MaterialAssetView::LilToon` が実装され、wire encode/decode・境界値バリデーション・`MeshRenderer.Material` 解決テストが緑
- [ ] `client/client-core/src/material.rs` の `MaterialToonUniform` レイアウト（`size_of % 16 == 0`・全 `offset_of!` が `shader_toon.wgsl` と完全一致）および `sanitized()` 境界値テストが緑
- [ ] `client/app/src/material/` で `LilToonMaterial` の 1影／2影・`AsUnlit`・Emission の committed / pending / draft スクラブ反映テストが緑
- [ ] `architecture/current/07_protocol.md`・`10_client_app.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/client-core/src/material.rs`
- `client/shared-sim/src/scene_store/components/{roles.rs,catalog.rs,assets/materials/lil_toon.rs}`
- `client/shared-sim/src/scene_store/projection/asset_views.rs`
- `client/app/src/material/{mod.rs,tests.rs}` · `client/app/src/shader_toon.wgsl`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1041](s-1041-shader-role-and-root-ref.md) · [s-1044](s-1044-liltoon-texture-slots.md)
