---
id: s-1053
slug: unity-liltoon-import-mapper
status: done
area: [client, shared-sim, docs]
surface: [desktop, vr]
depends_on: [s-1046]
---

# s-1053 — Unity / VRChat lilToon・VRM MToon パラメータ自動マッパーと GLB インポート結線

> 対応 Issue: [#1053](https://github.com/FRICK-ELDY/alchemy/issues/1053)

**届ける結果（体感 1 文）:** Unity / VRChat（lilToon プロパティ群）および VRM（`VRMC_materials_mtoon`）のマテリアル定義を、決定論的かつ fail-closed に Alchemy の `LilToonMaterial`＋`Texture2D` 構成へ自動マッピングしてアバターやメッシュを取り込める。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 14）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/client-core/src/liltoon_import/`（`#![forbid(unsafe_code)]`・WASM 互換・Pure Rust）で、lilToon の代表プロパティ群（`_Color`, `_MainTex`, `_BumpMap`, `_BumpScale`, `_UseShadow`, `_ShadowColor`, `_ShadowBorder`, `_ShadowBlur`, `_ShadowStrength`, `_ShadowStrengthMask`, `_Shadow2ndColor`, `_Shadow2ndBorder`, `_Shadow2ndBlur`, `_AsUnlit`, `_UseRim`, `_RimColor`, `_RimFresnelPower`, `_RimBorder`, `_RimBlur`, `_UseMatCap`, `_MatCapTex`, `_MatCapColor`, `_MatCapBlendMode`, `_UseEmission`, `_EmissionColor`, `_EmissionMap`, `_OutlineColor`, `_OutlineWidth`, `_OutlineWidthMask`, `_AlphaMask`, `_Cutoff`, `_Cull` 等）および VRM 1.0 `VRMC_materials_mtoon` 拡張を Alchemy `LilToonMaterial` 初期値＋テクスチャ参照表へ決定論的に変換する | Unity `.unitypackage` バイナリ展開・Unity HLSL シェーダーの直接実行・NDMF / Modular Avatar ビルド時プラグイン実行 |
| 未知プロパティ・未対応機能（Fur / Refraction / Gem / AudioLink 等）はクラッシュせず診断警告として記録しつつ無視（fail-closed）し、範囲外・非有限数値は `LilToonMaterial` / `MaterialToonUniform::sanitized()` の安全境界へクランプする | 全 VRChat サードパーティシェーダー（Poiyomi / UTS 等）の完全自動変換 |
| `client/app/src/mesh/glb_decode.rs` の GLB 読込経路に拡張メタデータ抽出フック（`AssetDecodeBudget` 遵守・サイズ上限チェック付き）を結線し、インポート済みメッシュ／アバターのマテリアル生成に利用できる | SkinnedMesh / BlendShape / Humanoid IK ランタイム（別系統：アバターアニメーション基盤） |

## 完了条件

- [x] `client/client-core/src/liltoon_import/` に lilToon プロパティマップおよび `VRMC_materials_mtoon` 拡張からの純粋変換関数と変換診断構造体（未対応キー一覧・クランプ記録）が実装されている
- [x] 実アバター相当の lilToon プリセット（Opaque / Cutout / Transparent・1影/2影・MatCap・リム・アウトライン）および VRM MToon フィクスチャからの変換結果が `LilToonMaterial` フィールド契約と完全一致する単体テストが緑
- [x] 欠損テクスチャ・未知キー・巨大 JSON・`NaN` / `±Inf` / 負の幅を含む敵対的入力が `AssetDecodeBudget` と fail-closed クランプで安全に処理されるテストが緑
- [x] `client/app/src/mesh/glb_decode.rs` で拡張マテリアルメタデータ抽出が既存 GLB 読込テストを破壊せずに通る
- [x] `architecture/current/10_client_app.md` を同一 PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/client-core/src/liltoon_import/{mod,contract,export,gltf_base,sanitize,json_parse,unity_liltoon,unity_liltoon_effects,vrm_mtoon,tests}.rs` · `client/client-core/src/lib.rs`
- `client/app/src/mesh/{glb_decode,mod,tests}.rs`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1046](s-1046-liltoon-alpha-cull-outline.md)
