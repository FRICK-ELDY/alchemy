---
id: s-1103
slug: multi-material-submesh-slots
status: planned
area: [protocol, shared-sim, host, client, docs]
surface: [desktop, vr]
depends_on: [s-1040, s-1044, s-1046, s-1053]
---

# s-1103 — 1 メッシュ複数マテリアルスロット（GLB Submesh 分割と `MeshRenderer` 配列参照）

> 対応 Issue: [#1103](https://github.com/FRICK-ELDY/alchemy/issues/1103)

**届ける結果（体感 1 文）:** 顔・髪・服など複数マテリアルを持つ 1 つの GLB メッシュを読み込んだとき、Submesh スロットごとに独立した `Material` / `LilToonMaterial` / Dual-AST シェーダーを Inspector から割り当てて描画できる。

根拠: [asset-save-vcs-pipeline-plan.md](../../memo/asset-save-vcs-pipeline-plan.md)（Slice 3）· [s-1040](s-1040-material-renderer-ref-sync.md) · [s-1044](s-1044-liltoon-texture-slots.md) · [s-1046](s-1046-liltoon-alpha-cull-outline.md) · [s-1053](s-1053-unity-liltoon-import-mapper.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `protocol/src/edit_field_ids/` の `MeshRenderer` 新帯域（`k = 7` → `700..=799`）に `MESH_RENDERER_MATERIALS = 700`（正規化 `u64` LE `ComponentRef` 配列・最大スロット上限 `MAX_MESH_MATERIAL_SLOTS = 16`・空配列許可・8 バイト非倍数または上限超過は fail-closed 拒否）を追加し、`band_checks.rs` でコンパイル時検証する（`PROTOCOL_PIN` 非バンプ、凍結帯域の既存 `MESH_RENDERER_MATERIAL = 64` は完全維持） | 17 スロット以上の単一メッシュ対応、および `PROTOCOL_PIN` の破壊的変更 |
| **層間分離と `s-734` 非描画契約・参照リマップ**: `client/shared-sim/src/scene_store/` は描画層固有概念（`Pbs(0)` 等）を持たず、`ResolvedRendererView` にスロット別 `ComponentId` 解決（`material_ref_for_slot(slot_idx) -> Option<ComponentId>`）を追加する。`MESH_RENDERER_MATERIALS` と `MESH_RENDERER_MATERIAL (64)` の両方が未設定／`0`／全無効で有効な `ComponentRole::Material` 参照が 1 つも解決できない場合は `s-734` 契約どおり **`None`（非描画）** を維持する。1 つ以上の有効参照がある場合のみ、個別 `slot_idx` の範囲外・`0`・誤ロール時は先頭の有効スロット（または有効な `MESH_RENDERER_MATERIAL`）へフォールバックする。さらに `scene_store/duplicate/remap.rs` の `remap_prop_value` が `MESH_RENDERER_MATERIALS (700)` の `u64` LE 各要素を `ExternalRefPolicy::{Keep,Clear}` に従ってリマップし、`EditDuplicate`・`EditSpawnPrefab`・Drive `subtree_v2` 往復での参照破損を防ぐ | 頂点スキニング（ボーン変形）・BlendShape / Morph Target 描画 |
| `client/app/src/mesh/glb_decode.rs` に、`AssetDecodeBudget`（総頂点数・総インデックス数・総テクスチャ予算・Submesh 数上限 `MAX_MESH_MATERIAL_SLOTS`）を厳守したまま GLB の全 mesh primitive を Submesh（`index_offset`, `index_count`, `material_slot_index`, オプション内蔵 `baseColorTexture`）として保持するデコード経路を実装する（単一 primitive GLB は従来と同一挙動） | 透過サブメッシュ間の三角形ソート、OIT（Order-Independent Transparency）、前髪／瞳のステンシル多段パス |
| 描画層（`client/app/src/material/`・`scene/mesh_gpu.rs`・`scene/gpu/`）が 1 エンティティの各 Submesh をスロット別マテリアル（PBS / `LilToonMaterial` 9 バリアント Opaque・Cutout・Transparent・Outline / `DualAST`、解決不能時の安全フォールバックは描画層側で `EntityMaterialSlot::Pbs(0)` に閉じる）へ振り分けて描画し、定常フレームの不要アロケーション・BindGroup 再生成ゼロを維持する。なお `MaterialTableCpu` の既存 `MAX_MATERIAL_SLOTS = 256`（シーン内ユニークマテリアル総数上限）と `MAX_MESH_MATERIAL_SLOTS = 16`（1 メッシュあたり Submesh スロット上限）は独立境界として維持する | Unity `.unitypackage` 自動展開・NDMF / Modular Avatar ビルドフック |
| `client/app/src/spatial_lens/` の `MeshRenderer` Inspector セクションにスロット別参照行（`Material[0..N]`）を表示し、`s-905` 参照グラブ（`ComponentRole::Material` のみ受理、誤ロール fail-closed）および `Clr` クリアで署名付き `EditSetField(MESH_RENDERER_MATERIALS)` を発行できる | Web Guest（Wasm）側への複数マテリアルスロット描画パリティ |

## 完了条件

- [ ] `protocol/src/edit_field_ids/`・`protocol/src/edit_field/` に `MESH_RENDERER_MATERIALS = 700`（`MAX_MESH_MATERIAL_SLOTS = 16`）とエンコード／デコード／長さ検証・`band_checks.rs` が追加され、単体テスト（境界値・8 バイト非倍数・上限超過・未割当 `701..=799` 拒否）が緑
- [ ] `client/shared-sim/src/scene_store/` で `MeshRenderer` の `MESH_RENDERER_MATERIALS` 登録・スロット別ロール解決（`s-734` 全未解決時 `None` 非描画維持・既存 `64` 後方互換・誤ロール fail-closed）および `duplicate/remap.rs` での配列要素単位 `ComponentId` リマップ（`EditDuplicate` / `EditSpawnPrefab` / `ExternalRefPolicy::Clear`）の単体テストが緑
- [ ] `client/host-server/src/edit/`・`live_edit/snapshot.rs` で `MESH_RENDERER_MATERIALS` の `SetField` / `Batch` / `Duplicate` / `RoomSnapshot` 往復と不正ペイロード `PAYLOAD` 拒否のテストが緑
- [ ] 500 行上限近傍の 4 ファイル（`material/cpu.rs`・`scene/gpu/draw_prepare.rs`・`mesh/glb_decode.rs`・`mesh/primitives.rs`）を機能追加前に責務単位で二層分割したうえで、複数 primitive / 複数 `material_index` GLB の Submesh デコードと `MaterialTableCpu` + `SceneGpu` による 1 エンティティ複数マテリアル描画（PBS / Toon Opaque・Transparent / Dual-AST）のテストが緑
- [ ] `client/app/src/spatial_lens/` で `MeshRenderer` スロット行の描画・`s-905` 参照グラブ割当・誤ロール拒否・`Clr` クリアのテストが緑
- [ ] `architecture/protocol.md`・`architecture/client.md`・`architecture/current/{07_protocol,10_client_app,12_shared_sim}.md` をコードと同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy --all-targets -D warnings` / 全関連テスト（`protocol` + `client` workspace）が通る

## 主変更境界

- `protocol/src/edit_field_ids/` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/{components/rendering/mesh_renderer.rs,projection/draw.rs,duplicate/remap.rs}`
- `client/host-server/src/edit/ops/field.rs` · `client/host-server/src/live_edit/snapshot.rs`
- `client/app/src/mesh/`（`glb_decode` / `primitives` 二層分割＋Submesh デコード）· `client/app/src/material/`（`cpu` 二層分割＋スロット別解決）· `client/app/src/scene/{mesh_gpu.rs,gpu/}`（`draw_prepare` 二層分割＋Submesh 描画）· `client/app/src/spatial_lens/`
- [`protocol.md`](../../../0_doc/architecture/protocol.md) · [`client.md`](../../../0_doc/architecture/client.md) · [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/asset-save-vcs-pipeline-plan.md) · 前: [s-1040](s-1040-material-renderer-ref-sync.md) · [s-1046](s-1046-liltoon-alpha-cull-outline.md) · [s-1053](s-1053-unity-liltoon-import-mapper.md)
