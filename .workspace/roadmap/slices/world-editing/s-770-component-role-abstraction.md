---
id: s-770
slug: component-role-abstraction
status: planned
area: [shared-sim, client, host]
surface: [desktop, vr]
depends_on: [s-769]
---

# s-770 — ComponentRole と抽象ビュー（Mesh / Collider / Material）導入

> 対応 Issue: [#770](https://github.com/FRICK-ELDY/alchemy/issues/770)

**届ける結果（体感 1 文）:** 描画・物理・ComponentRef 解決が `BoxMesh` / `BoxCollider` 決め打ちではなく「役割（Role）」で結ばれ、新しい形状コンポーネントを受け入れられる状態になる。

根拠: [resonite-component-foundation-plan.md](../../memo/resonite-component-foundation-plan.md)（W14）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentSpec` に `role: ComponentRole` を付与（既存 8 Kind の割り当て: `BoxMesh → Mesh`, `Material → Material`, `MeshRenderer → Renderer`, `BoxCollider → Collider`, `Grabbable → Grab`, `Light → Light`, `Logic → Logic`, `ObjectRoot → Marker`）し、Ring 1 値型ビュー（`MeshAssetView` / `ColliderAssetView` / `MaterialAssetView`）を提供。既存の `tape::ColliderShape`（`#[repr(C, align(16))]`）と衝突させず、必要時に `ColliderAssetView → tape::ColliderShape` 変換を提供 | `SphereMesh` / `SphereCollider` 自体の追加（[s-772](s-772-sphere-mesh-and-collider-benchmark.md)） |
| `FieldValueKind::ComponentRef { accepts: Option<ComponentRole> }`（または `ComponentRoleFilter`）の検証境界を固定: ワイヤ `EditSetField` は既存通り型・バイト長（`u64`）のみ検疫して受理し、**解決時（`resolve_component_ref_by_role`）に fail-closed**（`Some(role)` は該当ロールのみ許可・異ロール/detached/disabled/trashed owner は未解決、`None` は `Logic` の `SOURCE/TARGET_COMPONENT` 等の任意ロール参照を維持）。UI ピッカー側では候補フィルタ＋不正ロール割当抑止を行う | `host-server/src/edit/ops.rs` でのクロス Component 存在・ロール事前拒否、複数 Material リスト、BakeMesh、動的プラグインロード |
| `MeshRenderer` 描画解決・`SceneStore` → `SimPatch` / `SimArena` 投影・`host-server` 物理/Grab 投影・Inspector の Ref 候補フィルタがロール抽象経由で動作する | 旧 Node フィールド互換参照の境界隔離（[s-773](s-773-legacy-node-field-compat-isolation.md)） |
| SoftLease・値域検疫・署名検証を一切弱めない | Inspector ブラウザの階層表示（[s-771](s-771-inspector-hierarchical-component-browser.md)） |

## 完了条件

- [ ] `shared-sim` に `ComponentRole`（既存 8 Kind 全割り当て）・`MeshAssetView`・`ColliderAssetView`（既存 `tape::ColliderShape` と名前衝突しない）・`MaterialAssetView` およびロール単位の解決 API（`resolve_component_ref_by_role` 等）が実装され、fail-closed テスト（`Some(role)` の異ロール未解決・`None` の Logic 参照維持）が緑
- [ ] `projection.rs`・`store.rs`・`patch.rs`・`sim_arena/arena.rs` の解決・投影（`SimPatch::SetProceduralBox` の汎用化または `SimArena` 側 AABB / half-extent 列へのロール駆動投影）が `BoxMesh` / `BoxCollider` 固定ではなくロール抽象経由に置換されている
- [ ] `host-server/src/sim/projection.rs` と `client/app/src/scene/` がロール抽象 API を利用し、既存の +B 階層・Phase1 互換テストがすべて通る
- [ ] `client/app/src/spatial_lens/` の Ref ピッカー／バインド検証が `FieldValueKind::ComponentRef` の受け入れロールに従い、不正ロールの割り当てを抑止するテストがある
- [ ] [client.md](../../../0_doc/architecture/client.md) および [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/scene_store/{components/roles.rs,projection.rs,store.rs,patch.rs}`、`client/shared-sim/src/sim_arena/`、`client/host-server/src/sim/projection.rs`、`client/app/src/scene/`、`client/app/src/spatial_lens/`、[client.md](../../../0_doc/architecture/client.md)、[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)、[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [第3波計画](../../memo/resonite-component-foundation-plan.md) · [s-769](s-769-component-registry-modularize.md) · [s-772](s-772-sphere-mesh-and-collider-benchmark.md)
