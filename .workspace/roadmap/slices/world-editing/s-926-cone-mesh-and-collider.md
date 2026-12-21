---
id: s-926
slug: cone-mesh-and-collider
status: planned
area: [protocol, shared-sim, client, host]
surface: [desktop, vr]
depends_on: [s-772]
---

# s-926 — ConeMesh + ConeCollider コンポーネントの追加（Dev Tool コーン前提）

> 対応 Issue: [#926](https://github.com/FRICK-ELDY/alchemy/issues/926)

**届ける結果（体感 1 文）:** 階層ブラウザから `ConeMesh`・`ConeCollider` を追加して `MeshRenderer` へ明示参照するだけで、見える・掴めるプロシージャル円錐（コーン）を子 Slot 構成で作れ、[s-701](s-701-dev-tool-tip-open-inspector.md)（黄色コーン外装の Dev Tool）の前提プリミティブが揃う。

根拠: [s-772](s-772-sphere-mesh-and-collider-benchmark.md)（プリミティブ拡張規約） · [s-701](s-701-dev-tool-tip-open-inspector.md)（Dev Tool ツールチップ MVP）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::ConeMesh`（`33` · `3300..=3399` · `Assets / Procedural Meshes` · `ComponentRole::Mesh`）と `ComponentKind::ConeCollider`（`34` · `3400..=3499` · `Physics / Colliders` · `ComponentRole::Collider`）を `protocol` の `edit_field_id` / `known_field_id` / `band_checks` と `shared-sim` の `define_component_registry!` へ登録する。フィールド型は既存 `FieldValueKind`（`Radius`: `F32Positive`、`Height`: `F32Positive`、`Sides`: `U32Enum` プリセット、`Offset`: `F32x3`）のみを使い、`spatial_lens` の UI コード変更なしで Inspector 表示・編集できる | 新規 `FieldValueKind` の追加、切頭円錐（`RadiusTop` 個別指定）、Cylinder / Capsule 等その他プリミティブの同時追加 |
| `MeshAssetView::Cone { radius, height, sides }` を導入し、`MeshRenderer` が明示 `ComponentRef` 経由で `ConeMesh` を解決して円錐メッシュ（側面＋底面キャップ、正規化法線付き、頂点・底面の軸方向は `+Y` 頂点 / `-Y` 底面の中心原点基準で文書化）を描画する。色（Dev Tool の黄色など）は上位の `Material` コンポーネント経由で適用し、`ConeMesh` 自体は Dev Tool 固有知識を持たない | Dev Tool 本体の装備・先端選択・Open Inspector 導線（[s-701](s-701-dev-tool-tip-open-inspector.md) の責務） |
| `ColliderAssetView::Cone { radius, height, offset }` と Ring 2 `ColliderShape::CONE`（32 bytes POD 契約維持）を導入し、`ObjectRoot` + `Grabbable` + `ConeCollider` 構成での空間レイキャスト・OBB/Cone ヒット・Grab・寸法編集（`SimPatch` / `SimArena` / `host-server` 物理再投影）・Undo・Late Join・不正ワイヤ値（非有限・`<= 0`・範囲外 `Sides` プリセット）の fail-closed 検疫を保証する | コーン専用の厳密回転摩擦・複雑な多面体 CCD（AVBD / Rapier / 空間クエリでは円錐形状または文書化された境界契約に従う）、既存 Save フォーマット破壊 |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}` に `ConeMesh`（`3300..=3399`: `CONE_MESH_RADIUS`, `CONE_MESH_HEIGHT`, `CONE_MESH_SIDES`）および `ConeCollider`（`3400..=3499`: `CONE_COLLIDER_RADIUS`, `CONE_COLLIDER_HEIGHT`, `CONE_COLLIDER_OFFSET`）が番号帯規約どおり登録されている
- [ ] `ConeMesh` と `ConeCollider` が `client/shared-sim/src/scene_store/components/{assets,physics}/` に個別ファイルで追加され、`define_component_registry!` 登録のみで Inspector 階層ブラウザおよびプロパティ編集が `spatial_lens` の UI コード変更なしで動作するテストが緑
- [ ] `MeshAssetView::Cone` と `client/app/src/scene/` のプロシージャル円錐メッシュ生成が実装され、`MeshRenderer` からクロス Entity 明示 `ComponentRef` で参照し `Material`（黄色等）と組み合わせて描画されるテストがある（`BoxMesh` / `SphereMesh` との差し替えも確認）
- [ ] `ColliderAssetView::Cone` と `ColliderShape::CONE`（`size_of == 32`, `align_of == 16` 維持）が `SceneStore` → `SimPatch` / `SimArena` / `spatial/{aabb,query}` / `rigid_solver` / `host-server` に投影され、寸法変更・Grab 移動・Detach 時の demote・Late Join が自動テストで緑
- [ ] 非有限・`<= 0`・範囲外 `Sides` プリセットなど不正ワイヤ値が host 検疫および `AssetView::is_valid()` で fail-closed 拒否されるテストがある
- [ ] [client.md](../../../0_doc/architecture/client.md) および [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `cargo clippy -- -D warnings` / 全関連テストが緑

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/{components/,projection/}` · `client/shared-sim/src/tape/columns.rs` · `client/shared-sim/src/spatial/{aabb.rs,query.rs}` · `client/shared-sim/src/rigid_solver/`
- `client/app/src/scene/`（`ProceduralDrawShape::Cone` / 円錐メッシュ生成）
- `client/host-server/src/{edit/,sim/}`
- [`client.md`](../../../0_doc/architecture/client.md) · [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [s-772](s-772-sphere-mesh-and-collider-benchmark.md) · → [s-701](s-701-dev-tool-tip-open-inspector.md)
