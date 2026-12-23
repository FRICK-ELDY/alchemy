# Alchemy メモ — シェーダー Dual-AST 編集基盤と lilToon 標準 Toon 採用 設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-23
* **親本線**: [`../../0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`lighting-materials-dual-ast.md`](lighting-materials-dual-ast.md) · [`dual-ast-kernel-plan.md`](dual-ast-kernel-plan.md) · [`avatar-import-modular-avatar-resonite.md`](avatar-import-modular-avatar-resonite.md)
* **参考**: [lilxyzw/lilToon (MIT License)](https://github.com/lilxyzw/lilToon)

---

## 1. 背景と目的

現行コードベースには R1-3 の最小 Toon 核（`client/app/src/shader_toon.wgsl`・`MaterialToonUniform`）と、`FormulaRoot` / `FormulaNode` の Dual-AST 基盤（[`s-909`](../slices/world-editing/s-909-formula-components-and-typed-ir.md)〜[`s-914`](../slices/world-editing/s-914-formula-spatial-node-wiring-and-pack-unpack.md)）が着地している。一方で、**「シェーダーをテキスト・ノードの両面で自由に編集し、マテリアルコンポーネントに参照として当てはめ、lilToon を標準 Toon シェーダーとして起用する」**体験に向けて、以下のギャップが残っている。

1. **共有マテリアル参照の描画未結線**: `scene_store/projection/draw.rs` の `entity_renderer_view` は `MeshRenderer.Material` のクロスエンティティ `ComponentRef` を解決できるが、`client/app/src/material/mod.rs` の `MaterialTableCpu` がまだ `comp.owner` 単位で直読みしており、別 Entity の共有マテリアル参照が描画に反映されない。
2. **独立した `Shader` / `Texture2D` コンポーネントの不在**: `ComponentRole` に `Shader` / `Texture` がなく、`Material` の `MATERIAL_SHADER` は `0=PBS / 1=Toon` の 2 択固定になっている。
3. **lilToon パラメータ・テクスチャ・透過の不足**: `MaterialToonUniform` の項目（影色・影境界・ぼかし・リム・MatCap・アウトライン等）が SceneStore フィールド化されておらず既定値固定。さらに 2 影・影マスク・法線/Emission/Alpha マップ・MatCap ブレンドモード・光沢・Opaque/Cutout/Transparent・CullMode・GLB ベースカラーテクスチャの Toon 結線が欠けている。
4. **Shader Dual-AST 編集・安全な WGSL 生成・非同期 PSO の不在**: 宣言的 Shader テキスト DSL ⇄ 3D ノードグラフ（`ShaderRoot` / `ShaderNode`）の双方向同期、型検証済み IR からの安全な WGSL 生成、裏スレッドの非同期 PSO ビルド（E1-2）＋フォールバックが未実装。
5. **マテリアル動的パラメータ UI の不在**: 参照先シェーダーが宣言したカスタムパラメータを `Material` 側オーバーライドとして保持し、`SpatialLens` Inspector へ自動投影する仕組みがない。
6. **Unity / VRChat（lilToon）持ち込みマッピングの不在**: アバターやメッシュ持ち込み時に lilToon / VRM MToon プロパティを Alchemy の `LilToonMaterial` へ自動変換する経路がない。

---

## 2. 設計原則（確定方針）

### 2.1 Dual-AST 統一（テキスト DSL ⇄ 3D ノード双方向 → 安全な WGSL 自動生成）

- **1 ノード = 1 子 Slot × Zero-SubSlot 3D インスタンシング**: `Formula`（`s-909`〜`s-914`）と同じ構成を `ShaderRoot` / `ShaderNode` へ展開する。Packed 時は描画・物理・30Hz Frame コスト 0、Unpacked 時は `client/app/src/dual_editor/` の定数 3 ドローコールで 3D 空間表示する。
- **100% 決定論的往復**: 宣言的 Shader テキスト DSL（Pure Rust・ゼロ外部クレート）と `ShaderRoot` 子 Slot 群を完全に往復でき（`parse(format(ast)) == Ok(ast)`）、VR でのノード編集とテキスト／AI によるコード編集を分断なく行き来できる。
- **構造と値の分離＋サンドボックス保証**:
  - 型検証済み Shader IR から `@group(0)`（Uniforms/Epoch）・`@group(1)`（Textures + 動的 Uniform）・`@group(2)`（`FrameLights`）契約および uniform control flow（`discard` 前のテクスチャサンプリング集約）・命令数／サンプル数予算をコンパイラ側で自動保証した WGSL を生成する。
  - シェーダー構造変更時のみ裏スレッドで非同期 PSO ビルド＋BLAKE3 ハッシュキャッシュし、ビルド中・エラー時は標準 PBS / lilToon へフォールバックする。
  - マテリアル側のパラメータ調整は Uniform 更新のみで PSO 再ビルドを一切起こさない。

### 2.2 ライセンス境界（lilToon / MPL-2.0）

- [lilToon](https://github.com/lilxyzw/lilToon) は MIT License の Unity HLSL / ShaderLab 実装である。
- Alchemy（`client/` 配下 MPL-2.0・wgpu WGSL）では Unity HLSL ソースを直接持ち込まず、lilToon のシェーディング仕様・表現モデル・パラメータ体系を WGSL および Dual-AST 標準テンプレートとしてクリーンルーム再実装する。必要に応じて `THIRD_PARTY` / 帰属表記を整理し、新規外部クレート追加は行わない。

### 2.3 コンポーネント Discriminant・`edit_field_id` 割り当て

`protocol/src/edit_field_ids.rs` の `k * 100 ..= k * 100 + 99` 規約に従い、現行最大 `DevTool = 35` に続く `36..=39` および `Material`（`k = 1`）帯域 `100..=199` を割り当てる。

| `ComponentKind` | Discriminant | `ComponentRole` | 帯域 | 主な用途 | 導入スライス |
|:---|---:|:---|:---|:---|:---|
| `Material`（拡張） | `1` | `ComponentRole::Material` | `100..=199` | `MATERIAL_SHADER_REF`（`100`）、動的パラメータオーバーライド（`101..`） | [s-1041](../slices/world-editing/s-1041-shader-role-and-root-ref.md), [s-1050](../slices/world-editing/s-1050-material-dynamic-params-and-inspector-ui.md) |
| `ShaderRoot`（新規） | `36` | `ComponentRole::Shader`（`11`） | `3600..=3699` | シェーダー資産ルート（Mode: PBS / lilToon / DualAST・Unpacked・SchemaVer） | [s-1041](../slices/world-editing/s-1041-shader-role-and-root-ref.md) |
| `ShaderNode`（新規） | `37` | `ComponentRole::Shader`（`11`） | `3700..=3799` | Dual-AST シェーダーノード（1 ノード = 1 子 Slot、型付き複数ポート・param/tex 宣言） | [s-1047](../slices/world-editing/s-1047-shader-node-and-typed-ir.md) |
| `Texture2D`（新規） | `38` | `ComponentRole::Texture`（`12`） | `3800..=3899` | テクスチャ資産（`alch://` URI・色空間・フィルタ／ラップ） | [s-1042](../slices/world-editing/s-1042-texture2d-asset-and-gpu-cache.md) |
| `LilToonMaterial`（新規） | `39` | `ComponentRole::Material`（`2`） | `3900..=3999` | 標準 Toon（lilToon 実用コア）マテリアル（1影/2影・テクスチャ・リム・MatCap・光沢・透過/カリング・Outline） | [s-1043](../slices/world-editing/s-1043-liltoon-material-core-lighting.md)〜[s-1046](../slices/world-editing/s-1046-liltoon-alpha-cull-outline.md) |

---

## 3. 依存関係とスライス一覧（1 PR = 1 スライス、計 14 スライス）

```mermaid
flowchart TB
  S1["s-1040 #1040<br/>S1: MaterialTableCpu 参照解決統合"]
  S2["s-1041 #1041<br/>S2: ComponentRole::Shader & ShaderRoot"]
  S3["s-1042 #1042<br/>S3: Texture2D & GPU キャッシュ"]
  S4["s-1043 #1043<br/>S4: LilToonMaterial 基本核 (1影/2影/光源)"]
  S5["s-1044 #1044<br/>S5: lilToon テクスチャスロット統合"]
  S6["s-1045 #1045<br/>S6: lilToon リム・MatCap・光沢"]
  S7["s-1046 #1046<br/>S7: lilToon 透過・カリング・Outline"]
  S8["s-1047 #1047<br/>S8: ShaderNode & 型付き Shader IR"]
  S9["s-1048 #1048<br/>S9: Shader DSL パーサ/フォーマッタ"]
  S10["s-1049 #1049<br/>S10: IR→WGSL 生成 & 非同期 PSO (E1-2)"]
  S11["s-1050 #1050<br/>S11: Material 動的パラメータ & 自動 Inspector"]
  S12["s-1051 #1051<br/>S12: Shader テキスト双方向 Diff Apply & UI"]
  S13["s-1052 #1052<br/>S13: 3D 空間 Shader ノードエディタ統合"]
  S14["s-1053 #1053<br/>S14: Unity/VRChat lilToon 自動マッピング"]

  S1 --> S2 --> S4
  S3 --> S5
  S4 --> S5 --> S6 --> S7
  S2 --> S8 --> S9 --> S10
  S3 --> S10
  S10 --> S11
  S9 --> S12
  S11 --> S12
  S8 --> S13
  S12 --> S13
  S7 --> S14
```

| 順 | Phase | スライス | Issue | 目的 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | Phase 1: 参照土台・テクスチャ | [s-1040](../slices/world-editing/s-1040-material-renderer-ref-sync.md) | [#1040](https://github.com/FRICK-ELDY/alchemy/issues/1040) | `MaterialTableCpu` の `MeshRenderer.Material` クロスエンティティ参照解決統合 | — |
| 2 | Phase 1: 参照土台・テクスチャ | [s-1041](../slices/world-editing/s-1041-shader-role-and-root-ref.md) | [#1041](https://github.com/FRICK-ELDY/alchemy/issues/1041) | `ComponentRole::Shader` と `ShaderRoot` 参照契約（`Material.Shader`） | s-1040 |
| 3 | Phase 1: 参照土台・テクスチャ | [s-1042](../slices/world-editing/s-1042-texture2d-asset-and-gpu-cache.md) | [#1042](https://github.com/FRICK-ELDY/alchemy/issues/1042) | `Texture2D` コンポーネントと `AssetDecodeBudget` 保護 GPU テクスチャキャッシュ | — |
| 4 | Phase 2: lilToon 標準コア | [s-1043](../slices/world-editing/s-1043-liltoon-material-core-lighting.md) | [#1043](https://github.com/FRICK-ELDY/alchemy/issues/1043) | `LilToonMaterial` コンポーネントと基本ライティング（1影・2影・光源制御） | s-1041 |
| 5 | Phase 2: lilToon 標準コア | [s-1044](../slices/world-editing/s-1044-liltoon-texture-slots.md) | [#1044](https://github.com/FRICK-ELDY/alchemy/issues/1044) | lilToon テクスチャスロット統合（BaseColor / Normal / ShadowMask / Emission / AlphaMask） | s-1042, s-1043 |
| 6 | Phase 2: lilToon 標準コア | [s-1045](../slices/world-editing/s-1045-liltoon-rim-matcap-specular.md) | [#1045](https://github.com/FRICK-ELDY/alchemy/issues/1045) | lilToon リムライト・MatCap ブレンド・光沢（Specular）拡張 | s-1044 |
| 7 | Phase 2: lilToon 標準コア | [s-1046](../slices/world-editing/s-1046-liltoon-alpha-cull-outline.md) | [#1046](https://github.com/FRICK-ELDY/alchemy/issues/1046) | lilToon 透過モード（Opaque / Cutout / Transparent）・カリング・アウトライン拡張 | s-1045 |
| 8 | Phase 3: Shader Dual-AST | [s-1047](../slices/world-editing/s-1047-shader-node-and-typed-ir.md) | [#1047](https://github.com/FRICK-ELDY/alchemy/issues/1047) | `ShaderNode` コンポーネント登録と型付き Shader IR・予算検証 | s-1041, s-909 |
| 9 | Phase 3: Shader Dual-AST | [s-1048](../slices/world-editing/s-1048-shader-dsl-parser-and-formatter.md) | [#1048](https://github.com/FRICK-ELDY/alchemy/issues/1048) | Shader テキスト DSL パーサ・型検証・正規化フォーマッタ＋lilToon テンプレート | s-1047, s-911 |
| 10 | Phase 3: Shader Dual-AST | [s-1049](../slices/world-editing/s-1049-shader-ir-wgsl-codegen-and-async-pso.md) | [#1049](https://github.com/FRICK-ELDY/alchemy/issues/1049) | Shader IR → 検証済み WGSL 生成と非同期 PSO ビルド（E1-2）・フォールバック | s-1042, s-1048 |
| 11 | Phase 4: 双方向編集 UI | [s-1050](../slices/world-editing/s-1050-material-dynamic-params-and-inspector-ui.md) | [#1050](https://github.com/FRICK-ELDY/alchemy/issues/1050) | `Material` 動的パラメータオーバーライドと `SpatialLens` Inspector 自動 UI 生成 | s-1049 |
| 12 | Phase 4: 双方向編集 UI | [s-1051](../slices/world-editing/s-1051-shader-dsl-scene-diff-apply.md) | [#1051](https://github.com/FRICK-ELDY/alchemy/issues/1051) | Shader テキスト ⇄ `ShaderRoot` 子 Slot 群の双方向 Diff Apply とテキスト編集面 UI | s-1048, s-1050, s-912 |
| 13 | Phase 4: 双方向編集 UI | [s-1052](../slices/world-editing/s-1052-shader-spatial-node-editor.md) | [#1052](https://github.com/FRICK-ELDY/alchemy/issues/1052) | 3D 空間 Shader ノードエディタ（`dual_editor` 統合・Pack/Unpack・ポート結線） | s-1047, s-1051, s-913, s-914 |
| 14 | Phase 5: アバター互換 | [s-1053](../slices/world-editing/s-1053-unity-liltoon-import-mapper.md) | [#1053](https://github.com/FRICK-ELDY/alchemy/issues/1053) | Unity / VRChat lilToon・VRM MToon パラメータ自動マッパーと GLB インポート結線 | s-1046 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。
