---
id: s-788
slug: rigidbody-projection-decouple
status: planned
area: [shared-sim, host, client]
surface: [desktop, vr]
depends_on: [s-787]
---

# s-788 — 物理ダイナミクスを RigidBody 正本へ分離（Collider／Grabbable 癒着解消＋Create Box 非アタッチ）

> 対応 Issue: [#788](https://github.com/FRICK-ELDY/alchemy/issues/788)

**届ける結果（体感 1 文）:** Create Box で作った箱はその場に留まり掴んで空中配置でき、`RigidBody` を追加したエンティティだけが配下のコライダーを束ねた 1 つの物理ボディとして重力・衝突で動く。

根拠: [physics-rigidbody-separation-plan.md](../../memo/physics-rigidbody-separation-plan.md)（P2） · [x00ef](../x00ef-depth-bucket-hierarchy.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `host-server`（`sim/{projection,epoch,lifecycle,resume}.rs`）で `can_grab` から `ReadinessMask::DYNAMIC` / `inv_mass` を決める直結を撤去し、**`RigidBody` コンポーネントだけを `DYNAMIC` と `inv_mass`（`1.0 / mass`）の唯一の正本**にする | OBB 厳密衝突・トルクによる回転・摩擦／反発の剛体シミュレーション（裏の実行は当面現行 Native XPBD の並進物理を維持） |
| 3 責務の独立：`Collider`（形状・当たり判定のみ、単体では静的）、`Grabbable`（掴み可否のみ）、`RigidBody`（動的/運動学的/静的の切替と質量）。4 通りの組み合わせ（静的壁／空中配置可／掴めない落下物／掴める落下物）が期待どおり動作する | 複数子孫 Collider の複合形状（compound collider）厳密合成（現行 XPBD 投影では単一代表形状／外接球近似を維持し、厳密複合形状は [s-790](s-790-rigid-solver-rapier-to-avbd.md) 側で対応） |
| **アタッチ先 Slot 自身をボディルート**とし、各 Collider は自分から親方向へ辿って**最も近い有効な `RigidBody`** へ帰属する（`RigidBody` 優先・子孫 `RigidBody` で境界打ち切り・Unity／Resonite 方式）。親方向に有効な `RigidBody` が無い場合のみ従来の `ObjectRoot` 昇格（`entity_collider_promote_target`・静的）へフォールバックし、Grab 移動先も同一の投影先へ揃えることで二重 `CuboidBoxes` と Grab 分裂を防ぐ | 旧 Manifest シード（コンポーネント無しノード）の互換取り込み破壊（`legacy_compat` 境界は維持） |
| 既存 Create Box マクロ（`client/app/src/spatial_lens/inspector_edit.rs`・[s-736](s-736-create-box-slot-hierarchy-macro.md)）へ `RigidBody` をアタッチしない構成を維持し、`Grabbable` → `DYNAMIC` 直結の撤去によって作成直後に落下しない体験を既定にする。`MotionType`（`Dynamic` / `Kinematic` / `Static`）・`Enabled` トグル・Detach・Undo・Duplicate・Late Join の整合を保つ | `GravityScale` / `LinearDamping` 拡張（[s-789](s-789-rigidbody-dynamics-params.md)）および Create Dynamic Box 等の追加プリセット同時導入 |

## 完了条件

- [ ] `shared-sim` に「Collider から親方向へ最も近い有効な `RigidBody` を優先解決し、無ければ従来の `ObjectRoot` 昇格へフォールバックする」ボディ・昇格先解決ヘルパが実装され、入れ子 `RigidBody` および `ObjectRoot` 配下の子 Slot へ `RigidBody` を付けた場合の調停テスト（二重 `CuboidBoxes` 非発生・Grab 対象一致）が緑
- [ ] `host-server/src/sim/{projection,epoch,lifecycle,resume}.rs` でコンポーネント正本エンティティの `ReadinessMask::DYNAMIC` と `inv_mass` が `RigidBody` のみから決まり、`Grabbable` の有無で変化しないテストがある
- [ ] `Collider` のみ（静的）／`Collider + Grabbable`（掴めて離しても空中に留まる）／`Collider + RigidBody`（掴めないが落下・衝突する）／`Collider + Grabbable + RigidBody`（掴めて離すと落下する）の 4 組み合わせが自動テストで緑
- [ ] `MotionType` 切替（`Dynamic` ↔ `Kinematic` ↔ `Static`）・`Mass` 変更（`inv_mass = 1.0 / mass`）・`SetComponentEnabled(false)`・`DetachComponent`・Undo・Duplicate・Late Join（RoomSnapshot）で物理状態と同期が破綻しないテストがある
- [ ] Create Box マクロ（`client/app/src/spatial_lens/inspector_edit.rs`）で生成される階層に `RigidBody` が含まれないことが維持され、生成直後の tick 経過後も落下しない回帰テストがある
- [ ] [client.md](../../../0_doc/architecture/client.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/scene_store/projection.rs`、`client/host-server/src/sim/{projection.rs,epoch.rs,lifecycle.rs,resume.rs,tests.rs}`、`client/app/src/spatial_lens/inspector_edit.rs`（Create Box 非アタッチ維持・回帰テスト）および `client/app/src/scene/`（クライアント側ヒット・Grab 対象の `RigidBody` 優先調停整合）、[client.md](../../../0_doc/architecture/client.md)、[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)、[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [計画書](../../memo/physics-rigidbody-separation-plan.md) · [s-787](s-787-rigidbody-component-registry.md) · [s-789](s-789-rigidbody-dynamics-params.md) · [s-729](s-729-physics-component-ssot.md)
