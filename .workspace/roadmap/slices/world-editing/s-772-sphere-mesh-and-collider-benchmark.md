---
id: s-772
slug: sphere-mesh-and-collider-benchmark
status: planned
area: [protocol, shared-sim, client, host]
surface: [desktop, vr]
depends_on: [s-770, s-771]
---

# s-772 — 第2プリミティブ（SphereMesh + SphereCollider）によるコンポーネント基盤検証

> 対応 Issue: [#772](https://github.com/FRICK-ELDY/alchemy/issues/772)

**届ける結果（体感 1 文）:** 階層ブラウザから `SphereMesh`・`SphereCollider` を追加して `MeshRenderer` へ明示参照するだけで、見える・掴めるプロシージャル球体を子 Slot 構成で作れ、新土台が最小差分でスケールすることを実証する。

根拠: [resonite-component-foundation-plan.md](../../memo/resonite-component-foundation-plan.md)（W16）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::SphereMesh`（`Assets / Procedural Meshes`・`ComponentRole::Mesh`）と `ComponentKind::SphereCollider`（`Physics / Colliders`・`ComponentRole::Collider`）を新規 `edit_field_id` 番号帯規約（`k * 100 ..= k * 100 + 99`）および `protocol::known_field_id` へ登録。フィールド型は既存 `FieldValueKind`（`radius` は `F32Positive`、`segments` は `U32Enum` プリセット）のみを使い、UI コード変更なしで Inspector 表示・編集できることを実証する | 新規 `FieldValueKind`（例: `U32Range`）の追加、Capsule / Cylinder / Quad 等その他プリミティブの一括追加 |
| `MeshRenderer` が明示 `ComponentRef` 経由で `SphereMesh` を解決して球体メッシュを描画（子 Slot 分離可・`0` 暗黙は非描画のまま） | 球体専用の厳密回転摩擦・完全な Rigidbody パリティ（host 物理および `SimArena` は `ColliderAssetView::Sphere` の半径ベース投影） |
| `ObjectRoot` + `Grabbable` + `SphereCollider` 構成での Grab・移動・半径編集（`SimPatch` / `SimArena` / host 再投影経路）・Undo・Late Join 投影と、半径／セグメントプリセットの値域検疫（fail-closed） | 既存 `+S`（`INSPECT_ACTION_CREATE_SPHERE`）のコンポーネント階層マクロ化（`+B` 相当への置換）や Save 永続フォーマット変更 |

## 完了条件

- [ ] `protocol/src/lib.rs` の新規 `edit_field_id` と `protocol/src/edit_field.rs` の `known_field_id` へ `SphereMesh` / `SphereCollider` のフィールドが番号帯規約どおり登録されている
- [ ] `SphereMesh`（`radius`: `F32Positive`・`segments`: `U32Enum` プリセット）と `SphereCollider`（`radius`: `F32Positive`）が `components/` の個別ファイルとして追加され、Inspector 階層ブラウザおよびプロパティ編集が `spatial_lens` の UI コード変更なしで動作する
- [ ] `MeshRenderer` から `SphereMesh` をクロス Entity 明示 `ComponentRef` で参照し、球体として描画されるテストがある（`BoxMesh` との差し替えも確認）
- [ ] `ObjectRoot` 配下の `SphereCollider` + `Grabbable` が `SceneStore` → `SimPatch` / `SimArena` / `host-server` 側で `ColliderAssetView::Sphere` として投影され、半径変更・Grab 移動・Detach 時の demote・Late Join が自動テストで緑
- [ ] 非有限・負数・範囲外プリセット値など不正ワイヤ値が host 検疫で拒否されるテストがある
- [ ] [client.md](../../../0_doc/architecture/client.md) および [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`protocol/src/lib.rs`、`protocol/src/edit_field.rs`（`known_field_id`）、`client/shared-sim/src/scene_store/{components/,store.rs,patch.rs}`、`client/shared-sim/src/sim_arena/`、`client/app/src/scene/`（`MeshAssetView::Sphere` 生成）、`client/host-server/src/sim/projection.rs`（`ColliderAssetView::Sphere` 投影）、[client.md](../../../0_doc/architecture/client.md)、[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)、[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)、[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [第3波計画](../../memo/resonite-component-foundation-plan.md) · [s-770](s-770-component-role-abstraction.md) · [s-771](s-771-inspector-hierarchical-component-browser.md) · [s-773](s-773-legacy-node-field-compat-isolation.md)
