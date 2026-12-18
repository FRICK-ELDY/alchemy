---
id: s-789
slug: rigidbody-dynamics-params
status: planned
area: [protocol, shared-sim, host]
surface: [desktop, vr]
depends_on: [s-788]
---

# s-789 — RigidBody 動的パラメータ拡張（GravityScale・LinearDamping）と Logic 連動

> 対応 Issue: [#789](https://github.com/FRICK-ELDY/alchemy/issues/789)

**届ける結果（体感 1 文）:** `RigidBody` ごとに重力倍率（無重力・逆重力を含む）と減衰を設定でき、さらに `Logic`（formula ノード）からボタンや条件に応じて重力倍率や減衰をリアルタイムに切り替えられる。

根拠: [physics-rigidbody-separation-plan.md](../../memo/physics-rigidbody-separation-plan.md)（P3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `RigidBody` へ `GravityScale`（`F32Range { min: -10.0, max: 10.0 }`・既定 `1.0`）と `LinearDamping`（`F32Range { min: 0.0, max: 1.0 }`・既定 `0.0`）を `1700..=1799` 帯で追加し、非有限・範囲外値を fail-closed で拒否する | 角減衰（`AngularDamping`）・慣性テンソル・摩擦／反発係数（剛体ソルバー配線 [s-790](s-790-rigid-solver-rapier-to-avbd.md) で追加） |
| `EpochSheet`（`tape.rs`）および本番既定 `mvcc_xpbd` 経路の `HotPhysicsPage` / `PageXpbdAdapter`（`sim_pages/{page.rs,adapter.rs}`・`host-server/src/sim/mvcc.rs`）に per-row の `gravity_scale` / `linear_damping` を通し、`xpbd::predict_integrate` で適用する（非有限ゲートおよび `EpochHotGrowCounter` のホットパスゼロ成長契約を維持） | formula ノード（`DualAstKernel`）内での衝突ペア検索・サブステップ物理反復ソルバー実装 |
| `DualAstKernel`（`Logic` コンポーネント）の `LogicTargetOp::SetComponentFieldF32` が `k * 100` 番号帯（`1700..=1799` を含む `1000` 超の `field_id`）を fail-closed 検疫付きで指定できるよう拡張し、`RigidBody` の `GravityScale` / `LinearDamping`（`F32Range`）を駆動できることを自動テストで固定する | `MotionType` 等の `U32Enum` フィールド向け `LogicTargetOp` 追加、連続外力／インパルス専用イベントバス、VR ワイヤー可視化 |

## 完了条件

- [ ] `protocol/src/lib.rs` / `protocol/src/edit_field.rs` と `RigidBody` の `FieldSpec` に `GravityScale`・`LinearDamping` が登録され、範囲外・非有限値の host 検疫拒否テストが緑
- [ ] `EpochSheet`（`tape.rs`）・`xpbd::predict_integrate`（`xpbd.rs`）および `sim_pages/{page.rs,adapter.rs}`・`host-server/src/sim/{projection.rs,epoch.rs,mvcc.rs}` の双方（`EpochXpbd` / `MvccXpbd`）で per-row の `gravity_scale`（`0.0` で無重力・負値で浮上）と `linear_damping` が反映され、`hot_grows == 0` 契約を維持するテストが緑
- [ ] `dual_ast/{ast.rs,kernel.rs}` と `scene_store/components/world/logic.rs` で `SetComponentFieldF32` の `field_id` 指定が `1700..=1799` 帯（既存 `0..=1000` 互換維持）を安全に扱えるよう拡張され、`Logic` 経由で `RigidBody` の `GravityScale` / `LinearDamping` を切り替えたときに次 tick の物理挙動へ反映される統合テストが緑
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`protocol/src/{lib.rs,edit_field.rs}`、`client/shared-sim/src/scene_store/components/{physics/dynamics/rigid_body.rs,world/logic.rs}`、`client/shared-sim/src/dual_ast/{ast.rs,kernel.rs}`、`client/shared-sim/src/{tape.rs,xpbd.rs,sim_pages/}`、`client/host-server/src/sim/{projection.rs,epoch.rs,mvcc.rs}`、[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)、[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [計画書](../../memo/physics-rigidbody-separation-plan.md) · [s-788](s-788-rigidbody-projection-decouple.md) · [s-790](s-790-rigid-solver-rapier-to-avbd.md)
