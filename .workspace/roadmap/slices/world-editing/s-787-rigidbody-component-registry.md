---
id: s-787
slug: rigidbody-component-registry
status: planned
area: [protocol, shared-sim, client]
surface: [desktop, vr]
depends_on: [s-773]
---

# s-787 — RigidBody コンポーネント登録・ロール追加と COMP_RIGID_BODY ビット統一

> 対応 Issue: [#787](https://github.com/FRICK-ELDY/alchemy/issues/787)

**届ける結果（体感 1 文）:** Inspector の階層コンポーネントブラウザ（`Physics / Dynamics`）から `RigidBody` を追加し、`MotionType` と `Mass` を UI コード変更なしで編集でき、Ring 2 `SimArena` の `COMP_RIGID_BODY` サマリビットへ一貫して投影される。

根拠: [physics-rigidbody-separation-plan.md](../../memo/physics-rigidbody-separation-plan.md)（P1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::RigidBody = 17`（`Physics / Dynamics`・`ComponentRole::PhysicsBody`）と基本フィールド（`MotionType`: `U32Enum`［`Dynamic(0)` / `Kinematic(1)` / `Static(2)`］、`Mass`: `F32Positive`［既定 `1.0`］）を `protocol` の `edit_field_id` 番号帯規約（`1700..=1799`）および `known_field_id` へ登録し、非有限・負数・範囲外列挙値を fail-closed で拒否する | `host-server` 物理投影の `Grabbable` / `Collider` からの挙動切替（後続 [s-788](s-788-rigidbody-projection-decouple.md) で実施） |
| `sim_arena::COMP_RIGID_BODY`（`1 << 3`）と `rigid_solver::COMP_RIGID_BODY`（`1 << 9`）の二重定義を `sim_arena::COMP_RIGID_BODY`（`1 << 3`）へ一本化し、`rigid_solver` は同定数を再エクスポートする | `GravityScale` / `LinearDamping` 等の動的パラメータ追加（後続 [s-789](s-789-rigidbody-dynamics-params.md)） |
| `RigidBody` の値型ビュー（例: `RigidBodyView`）を `scene_store/components/roles.rs` に定義し、`ComponentRole::PhysicsBody` を `ComponentRole::is_spatial_authoring()` に含める（旧 Manifest `FLAGS` 隔離境界と整合）。既存 `FieldValueKind` のみで Inspector の階層表示・編集・RoomSnapshot・Duplicate / Prefab がそのまま動くこと | `EntityRef` による外部ターゲット指定（ボディ範囲はアタッチ先自身をルートとする方針）や Rapier / AVBD ソルバー実装 |

## 完了条件

- [ ] `protocol/src/lib.rs` の `edit_field_id`（`1700..=1799`）と `protocol/src/edit_field.rs` の `known_field_id` に `RigidBody` の `MotionType` / `Mass` が番号帯規約どおり登録されている
- [ ] `client/shared-sim/src/scene_store/components/physics/dynamics/{mod.rs,rigid_body.rs}`（`foo/mod.rs` 形式、非リーフ `mod.rs` は配線専用）が追加され、`define_component_registry!` に `RigidBody = 17`、`ComponentRole::PhysicsBody`（`is_spatial_authoring() == true`）、`arena_summary_bit: Some(COMP_RIGID_BODY)` が登録されている
- [ ] `rigid_solver::COMP_RIGID_BODY` のビット不一致（`1 << 9` vs `1 << 3`）が解消され、単一定義になっている（`rigid_solver/mod.rs` の既存テスト整合含む）
- [ ] `RigidBody` の attach / `MotionType`・`Mass` 編集 / 不正値 fail-closed 検疫 / `SimArena::enabled_masks` への `COMP_RIGID_BODY` 投影 / `RoomSnapshot`・`Duplicate` ラウンドトリップが自動テストで緑
- [ ] Inspector 階層コンポーネントブラウザ（`Physics / Dynamics`）で `spatial_lens` の UI コード変更なしに表示・追加・編集できることがテストで固定されている
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`protocol/src/lib.rs`、`protocol/src/edit_field.rs`、`client/shared-sim/src/scene_store/components/{catalog.rs,roles.rs,physics/}`、`client/shared-sim/src/rigid_solver/{mod.rs,solver.rs}`、`client/shared-sim/src/sim_arena/mod.rs`、[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [計画書](../../memo/physics-rigidbody-separation-plan.md) · [s-773](s-773-legacy-node-field-compat-isolation.md) · [s-788](s-788-rigidbody-projection-decouple.md)
