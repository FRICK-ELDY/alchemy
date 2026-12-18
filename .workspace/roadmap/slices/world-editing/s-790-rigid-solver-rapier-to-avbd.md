---
id: s-790
slug: rigid-solver-rapier-to-avbd
status: in_progress
area: [shared-sim, host]
surface: [desktop, vr]
depends_on: [s-788, x00e9]
---

# s-790 — 剛体ソルバー段階移行（RigidSolver 配線：Rapier 橋渡し → 最終 AVBD）

> 対応 Issue: [#790](https://github.com/FRICK-ELDY/alchemy/issues/790)

**届ける結果（体感 1 文）:** 既存の `RigidBody` コンポーネントと保存済みワールドを一切壊さず、箱や球が回転しながら積み上がり・跳ね・転がる本格的な剛体物理へ段階移行できる（Phase A: Rapier 橋渡し → Phase B: 最終 AVBD）。

根拠: [physics-rigidbody-separation-plan.md](../../memo/physics-rigidbody-separation-plan.md)（P4） · [x00e9](../x00e9-rigid-solver-boundary.md) · [x00e8](../x00e8-avatar-rig-buffer-xpbd.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `RigidSolver` 境界（[x00e9](../x00e9-rigid-solver-boundary.md)）を `host-server` Ring 2 Step 2 へ配線し、バックエンド固有型（Rapier ハンドル等）を境界内側へ完全隔離する。`x00e9` の安定契約（`step(&mut self, dt)` は `Self` 注入のみ、共有借用が必要なら黙って広げず別 context / trait を明示導入）を遵守し、`SceneStore`・`RigidBody` コンポーネント・ワイヤプロトコルの契約を維持したまま裏のソルバーを差し替え可能にする | **人承認なしでの新規外部クレート（`rapier3d` 等）追加**（`guardrails.mdc` 厳守：Phase A 着工前に依存追加の明示承認を得る） |
| **Phase A（橋渡し・Rapier）**: OBB／球体／子孫複合コライダーの回転を伴う衝突・積み重ね・摩擦／反発を実現し、AVBD 実装の挙動基準を確立する（[s-789](s-789-rigidbody-dynamics-params.md) が先行着陸済みなら `GravityScale` / `LinearDamping` も同期し、未着陸なら並行可として既定値で駆動する） | Rapier（PGS/TGS）と AVBD 間の数値・微細な跳ね方の完全一致（データ互換を保証し、ソルバー特性差は許容） |
| **Phase B（最終目標・AVBD）**: 同一の `RigidBody` / `RigidSolver` 境界を維持したまま、SoA・データ指向の自前 AVBD ソルバーへ差し替える（高質量比・多段スタック耐性） | アバターの髪・服など柔らかい二次ボーンの `RigidBody` 統合（引き続き [x00e8](../x00e8-avatar-rig-buffer-xpbd.md) の `AvatarRigBuffer` XPBD 系統として分離維持） |

## Phase 構成

- **Phase A（done）**: `RigidSolver` Step 2 配線＋Rapier バックエンド実装（境界内側へ隔離・回転/OBB/積み重ね・Grab との協調・非有限ゲート）
- **Phase B（in_progress）**: `RigidSolver` バックエンドの自前 AVBD 実装・Rapier 依存の撤去（またはフィーチャー隔離）・性能／安定性ベンチ検証
  - **PR 1（shared-sim の AVBD 実装）**: `client/shared-sim/src/rigid_solver/avbd/` に pure-`glam` の `AvbdRigidSolver` を実装（常時コンパイル・新規外部クレートなし）。単体テストで自由落下・接地・積み重ね（10 段）・傾いた箱の起立・棚への着地・重い箱の積載・転がり・外部編集・非有限入力・決定性を検証
  - **PR 2（host-server 切替）**: `host-server` の既定ソルバーを AVBD へ切替、`rapier3d` を比較ベンチ用 optional feature として残す、Phase B チェックボックスを閉じる

## 完了条件

- [x] Phase A 着工前に、新規依存（`rapier3d` 等）追加について人承認を取得している
- [x] `host-server` Ring 2 Step 2 が `rigid_solver::step2_rigid` 経由で剛体ソルバーを駆動し、`SceneStore` / `host-server` 側へ Rapier 固有型が一切漏れていない
- [x] Phase A: 同一の `RigidBody` + `BoxCollider` / `SphereCollider` 構成で、OBB 衝突・回転・箱の多段積み重ね・Grab 持ち上げ／離し・Late Join 同期が自動テストで緑
- [ ] Phase B: `RigidSolver` 実装を自前 AVBD へ差し替えても既存の `RigidBody` コンポーネント・保存ワールド・Step 2 契約テストがすべて緑
- [x] 各 Phase 完了時に [client.md](../../../0_doc/architecture/client.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [x] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/rigid_solver/`、`client/host-server/src/sim/{epoch.rs,projection.rs,grab.rs,tests.rs}`、`client/Cargo.toml`（Phase A 承認後のみ）、[client.md](../../../0_doc/architecture/client.md)、[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [計画書](../../memo/physics-rigidbody-separation-plan.md) · [s-788](s-788-rigidbody-projection-decouple.md) · [s-789](s-789-rigidbody-dynamics-params.md) · [x00e9](../x00e9-rigid-solver-boundary.md)
