---
id: s-1149
slug: vrm-glb-humanoid-skin-decoder
status: planned
area: [client-core, app, docs]
surface: [desktop, vr]
depends_on: [s-1053, s-1103]
---

# s-1149 — VRM / GLB / glTF からの Humanoid 骨格・SkinnedMesh・BlendShape・SpringBone デコーダとアバター構成判定

> 対応 Issue: [#1149](https://github.com/FRICK-ELDY/alchemy/issues/1149)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [s-1053](../world-editing/s-1053-unity-liltoon-import-mapper.md) · [s-1103](../world-editing/s-1103-multi-material-submesh-slots.md)

**届ける結果（体感 1 文）:** `.vrm`（0.x / 1.0）・`.glb`・`.gltf` ファイルを安全にデコードし、Humanoid 骨格・スキニングウェイト・BlendShape・揺れ物ボーン・lilToon/MToon マテリアルを一括抽出して「アバター構成かどうか」を自動判定できる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/client-core/src/avatar_import/`（`#![forbid(unsafe_code)]`・WASM 互換・Pure Rust）に標準 55 種 Humanoid ボーン列挙型（`HumanoidBone`）・アバター構成判定（必須ボーン集合＋SkinnedMesh 具備の決定論的判定）・VRM 1.0（`VRMC_vrm` / `VRMC_springBone`）・VRM 0.x（`VRM`）・Alchemy 拡張（`ALCHEMY_avatar`）および汎用 glTF Humanoid 名ヒューリスティックの純粋パーサと診断構造体（`AvatarImportDiagnostics`）を実装する | GPU スキニング描画・WGSL シェーダー実装（[s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) 担当） |
| `client/app/src/mesh/`（既存 `glb_decode/`・`glb_rig.rs` 拡張）で `JOINTS_0`（4 ボーンインデックス）・`WEIGHTS_0`（正規化・非有限値検疫済み 4 ウェイト）・`inverseBindMatrices`・ノード親子階層（循環・深さ上限検疫）・モーフターゲット（BlendShape 位置／法線差分）・複数 Submesh（`s-1103`）・既存 `liltoon_import`（`s-1053`）マテリアルメタデータを `AssetDecodeBudget` 遵守で抽出する | Humanoid IK 計算・Desktop D&D UI・`.fbx` / `.blend` デコード（[s-1151](s-1151-humanoid-ik-contract-and-solver.md) / [s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md) / [s-1157](s-1157-dnd-fbx-native-and-blend-bridge.md) 担当） |
| 抽出した SpringBone / 二次ボーン定義を既存 `shared-sim::avatar_rig::AvatarRigBuffer` へ流し込める中間記述（親 Humanoid アンカー種別・静止長・剛性・減衰・重力係数）へ変換し、上限超過ボーンは診断記録のうえ fail-closed 切り捨て（パニック・OOM なし）とする | 複雑な SpringBone コライダー全種（Capsule/Plane 群や多段クロス衝突）の完全物理再現 |
| 敵対的入力（ボーン数上限超過・頂点数／モーフ数上限超過・循環ボーン階層・範囲外ジョイント番号・`NaN`/`±Inf`/ゼロ和ウェイト・外部パストラバーサル URI を持つ `.gltf`）を `AssetDecodeBudget` で fail-closed 拒否する | 任意 HTTP/HTTPS URL からの外部バッファ・外部テクスチャ自動取得（セキュリティ上禁止） |
| 新規外部クレートを追加せず、`MPL-2.0` を維持する。`client-core` は既存 `liltoon_import` と同様に自前の決定論的 JSON パース（`json_parse.rs` 系）を用いる。`client-core` への `gltf` / `serde_json` 依存追加は依存承認ゲート（人間承認）の対象で、本スライスでは行わない | Unity `.unitypackage` 直接展開や NDMF C# プラグイン実行 |

---

## 設計境界・契約

- **アバター構成自動判定（`classify_avatar_structure`）**:
  - **Avatar 判定条件**: ① 有効な `SkinnedMesh`（頂点数 > 0、有効な `JOINTS_0` / `WEIGHTS_0`）を 1 つ以上持つ ② 必須 Humanoid ボーン（`Hips`, `Spine`, `Head`, `LeftUpperArm`, `LeftLowerArm`, `LeftHand`, `RightUpperArm`, `RightLowerArm`, `RightHand`, `LeftUpperLeg`, `LeftLowerLeg`, `LeftFoot`, `RightUpperLeg`, `RightLowerLeg`, `RightFoot`）がすべて一意かつ循環なしに解決できる（VRM 1.0 `VRMC_vrm.humanoid` → VRM 0.x `VRM.humanoid` → `ALCHEMY_avatar.humanoid` → 厳格な標準ボーン名マッピングの優先順）。
  - 必須ボーンが欠ける・スキニングが無い 3D モデルは `NonAvatarMesh` として明示的に分類し、不足ボーン一覧を診断情報へ残す。
- **予算定数（`AssetDecodeBudget` 拡張・fail-closed）**:
  - `MAX_AVATAR_JOINTS = 256`（GPU パレットおよび安全上限）
  - `MAX_AVATAR_MORPH_TARGETS = 64`（表情・Viseme 用スパース／デンス上限）
  - `MAX_AVATAR_SKELETON_DEPTH = 64`（循環および深掘り DoS 防御）
  - `.gltf` の外部 `.bin` / 画像 URI は同一ベースディレクトリ配下の正規化相対パスのみ許可し、`..`・絶対パス・シンボリックリンク逸脱・`http(s)://`・`file://` は即拒否。

---

## 完了条件

- [ ] `client/client-core/src/avatar_import/`（`#![forbid(unsafe_code)]`・二層分割・各 500 行以下）に `HumanoidBone`（55 種）・VRM 1.0 / VRM 0.x / 汎用 glTF Humanoid マッパー・SpringBone メタ変換・アバター構成判定・診断型が実装されている
- [ ] `client/app/src/mesh/` に `CpuSkinnedMesh`（頂点位置・法線・接線・UV0・`joints: [u16; 4]`・`weights: [f32; 4]`・Submesh・`BlendShapeDelta`・`Skeleton`・`MaterialMeta`・`SpringBoneSpec`）のデコーダが実装され、既存 `load_mesh_from_glb` のテストを破壊しない
- [ ] VRM 1.0・VRM 0.x・標準 Humanoid GLB・非アバター GLB（箱／建物）の各フィクスチャでアバター構成判定・ボーン解決・ウェイト正規化・`liltoon_import` 連動が正しく動く単体テストが緑
- [ ] 循環ボーン・深さ超過・ボーン数超過・範囲外 `JOINTS_0`・`NaN`/`Inf`/負ウェイト・パストラバーサル `.gltf` URI に対する fail-closed テストが緑
- [ ] 新規外部クレート追加なし・各ファイル 500 行以下・`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑
- [ ] [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/client-core/src/avatar_import/`（新設: Humanoid 定義・VRM 0.x/1.0・SpringBone メタ・判定・テスト）
- `client/app/src/mesh/`（`skinned_decode/` 新設または `glb_decode/` 拡張・`AssetDecodeBudget` 予算拡張）
- [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1148](s-1148-avatar-component-and-ownership-acl.md) · [次: s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md)
