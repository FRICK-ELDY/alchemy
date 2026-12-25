---
id: s-1150
slug: gpu-skinned-mesh-and-blendshape-render
status: planned
area: [app, docs]
surface: [desktop, vr]
depends_on: [s-1149, s-1111]
---

# s-1150 — GPU リニアブレンドスキニング・BlendShape 表情描画と `avatar_rig` 二次ボーン合流

> 対応 Issue: [#1150](https://github.com/FRICK-ELDY/alchemy/issues/1150)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [s-1111](../world-editing/s-1111-avatar-rig-client-xpbd-wiring.md) · [s-1103](../world-editing/s-1103-multi-material-submesh-slots.md) · [s-1046](../world-editing/s-1046-liltoon-alpha-cull-outline.md)

**届ける結果（体感 1 文）:** VRM / GLB アバターが lilToon（アウトライン・透過・複数 Submesh 含む）および PBS でリアルタイムにスキニング変形・表情変化し、既存の `avatar_rig` 揺れ物（髪・マント等）もメッシュに連動して滑らかに動く。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/scene/gpu/` および `material/` に GPU リニアブレンドスキニング（4 ボーン影響、`joints: vec4<u32>` / `weights: vec4<f32>`、SoA ボーン行列パレット `array<mat4x4<f32>>`、上限 `MAX_AVATAR_JOINTS = 256`）と BlendShape モーフ評価（位置／法線差分バッファ＋ウェイト uniform、最大アクティブモーフ数上限）を実装する | Humanoid 全身 IK ソルバ（[s-1151](s-1151-humanoid-ik-contract-and-solver.md) 担当）および音声リップシンク評価（[s-1152](s-1152-avatar-lip-sync-and-expression-runtime.md) 担当） |
| 既存 `LilToonMaterial` 全 9 パイプラインバリアント（`Opaque`/`Cutout`/`Transparent` × `Back`/`Front`/`Off`＋Outline）および PBS パイプラインへスキニング経路を統合し、複数 Submesh（`s-1103`）・`Texture2D`（`s-1102`）と透過ソート描画順を維持する | ステンシル多段前髪抜き・OIT・透過三角形単位ソート・Dual-AST カスタムシェーダーのスキニング初版対応 |
| 一人称視界保護（`VRM FirstPerson` の `FirstPersonOnly` / `ThirdPersonOnly` / `Auto` 頭部ボーン子孫頂点マスクまたは近接クリップ）を自アバター一人称カメラでのみ適用し、三人称視点・鏡／他者視点では全身を正しく描画する | アバター同士の二次ボーン衝突・衣服セルフコリジョン・GPU コンピュートクロスシミュレーション |
| 既存 `scene/avatar_rig/`（`s-1111`）の `AvatarRigPool` 出力（駆動済み二次ボーン姿勢）をスキニングボーンパレットの該当ジョイントへ合流させ、定常フレーム 0 アロケーション・退室／切断／アバター切替時の GPU バッファ即時解放を保証する | 30Hz Zenoh ワイヤへのボーン行列配信・`host-server` 側でのスキニング計算 |
| Desktop・OpenXR（両眼ステレオ）・XR Emulator 共通の描画経路として動作し、WGSL は `wgpu::naga` オフライン検証テストで全パス検証する | 新規外部クレート追加 |

---

## 設計境界・契約

- **データ指向・ゼロコピー（`implementation.mdc` 遵守）**:
  - CPU 側のボーンパレット作業バッファ（`Vec<Mat4>` 等）はアバタープール単位で事前確保・再利用し、毎フレーム新規 `Vec` 確保を行わない。
  - GPU 転送は `bytemuck::cast_slice` でボーン行列スライスと BlendShape ウェイトスライスを単一 `queue.write_buffer` へ書き込む（`#[repr(C)]` + `Pod` + `Zeroable` 固定）。
  - 非有限行列・ゼロ除算法線変換（退化スケール）は CPU 側パレット生成時に `Mat4::IDENTITY` へ fail-closed サニタイズし、GPU 上での `NaN` 描画破綻を防ぐ。
- **二次ボーン合流ポート（`s-1111` との接続）**:
  - Humanoid ボーン（将来 [s-1151](s-1151-humanoid-ik-contract-and-solver.md) IK 出力、単体ではレストポーズ／テストポーズ）で骨格の親ワールド行列を計算 → そのアンカー位置で `AvatarRigPool` の二次ボーン XPBD をステップ → 二次ボーンのワールド回転／位置を該当ジョイント行列へ上書き → `joint_world * inverse_bind_matrix` でスキニングパレットを生成する 1 本の確定パイプライン。

---

## 完了条件

- [ ] スキニング対応 WGSL（PBS および `LilToonMaterial` 全バリアント＋Outline、BlendShape 適用含む）が `wgpu::naga` 検証テストを通過する
- [ ] `GpuSkinnedMesh`・ボーンパレットプール・BlendShape バッファが責務別二層分割（各ファイル 500 行以下）で実装され、最大アクティブアバター数・最大ボーン数・最大モーフ数超過時にパニック・OOM せず fail-closed スキップ／フォールバックするテストが緑
- [ ] 一人称自アバターの頭部マスク／クリップと、三人称・リモートアバターでの全身描画、および既存 `avatar_rig` 二次ボーンのスキニングパレット合流が自動テストで検証されている
- [ ] 退室・接続切替・アバター切替時に GPU バッファとパレットスロットがリークせず解放されるテストが緑
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test -p client`（ヘッドレス `wgpu` レンダーテスト含む）が緑
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/app/src/scene/gpu/`（スキニングパイプライン・ボーンパレットプール・`draw_prepare/`・`draw_pass.rs`）
- `client/app/src/material/`（スキニング対応 WGSL）・`client/app/src/scene/gpu/toon_pipeline.rs`（拡張）
- `client/app/src/scene/avatar_rig/`（二次ボーン→スキニングパレット合流ポート）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) · [次: s-1151](s-1151-humanoid-ik-contract-and-solver.md)
