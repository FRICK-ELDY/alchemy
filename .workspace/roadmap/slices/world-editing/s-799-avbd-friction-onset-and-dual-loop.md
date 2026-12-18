---
id: s-799
slug: avbd-friction-onset-and-dual-loop
status: active
area: [shared-sim, host]
surface: [desktop, vr]
depends_on: [s-790]
---

# s-799 — AVBD 摩擦の立ち上がり是正と反復内双対更新の段階導入

> 対応 Issue: [#799](https://github.com/FRICK-ELDY/alchemy/issues/799)

**届ける結果（体感 1 文）:** 斜めに落下・衝突した箱や球が着地 1 tick 目から自然に減速・スピンし、角の切り替わりでも摩擦が抜けず、AVBD 原論文（SIGGRAPH 2025）準拠の反復内双対収束で硬い静摩擦と安定した積み重ねが両立する。

根拠: [s-790](s-790-rigid-solver-rapier-to-avbd.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) · [client.md](../../../0_doc/architecture/client.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| **Phase 1（摩擦モデル刷新・Hessian 正則化・ペナルティ分離と減衰）**: 摩擦上限を反復内の現在法線力 `fr = min(0, λ_n + k_n·C_n)` に基づく 2D 等方クーロン円錐 `‖f_t‖ ≤ μ|f_n|` とし、新規接触および `feature` 遷移時の初回 tick から非ゼロの摩擦とスピンが立ち上がる。クランプ時の接線 Hessian を 0 にせず Stiffness Rescaling（SPD・連続）で安定化し、ペナルティを `(k_n, k_t)` へ分離＋境界内側のみの成長に限定、Phase 1 では `k_t` にウォームスタート `γ` 減衰を適用する（`k_n` の減衰は反復内更新を導入する Phase 2） | Phase 1 単体での着地 1 tick 目「完全 stick（滑り 0%）」（反復中に `λ_t` が育たないため初期剛性 `k0` による純ペナルティ応答相当に留まる；Phase 2 で解消） |
| **Phase 2（AVBD 原論文 Algorithm 1 準拠）**: `dual_update` を毎反復末尾へ戻し、誤差安定化 `α`（または Post-stabilization）・回転対角幾何剛性 `G̃`・接線双対の世界空間ウォーム整合を導入して、着地 1 tick 目から硬い静摩擦へ収束させる | Rapier（PGS/TGS）との数値一致、連続衝突検出（CCD）、凹形状・複合コライダ、箱–箱の重複頂点排除・十字交差、反発の完全値、クロスアーキテクチャのビット決定性 |
| 既存の `RigidSolver` 契約（`step(&mut self, dt)` のみ、新規外部クレート追加なし、`#![forbid(unsafe_code)]`、全ターゲット共通、非有限 fail-closed、ビット決定性）を完全維持する | `SceneStore` / ワイヤプロトコル / `RigidBody` コンポーネント仕様の変更 |

## 根本原因の整理

1. **接線 Hessian の不連続ゼロ化**: `solve_body` が滑り状態（`|f_t| >= bound`）で接線 Hessian を `0.0` に落としていたため、回転慣性（並進の 1/6）のみで動摩擦トルクを受けてオーバーシュート・符号反転発散していた（原論文 §3.2 違反）。
2. **ペナルティ `k` の共有と無減衰単調増加**: `WarmStart` で `k` に `γ` 減衰がなく、育ち切った `k` が反復 0 の予測侵入 `c_n_pred` に掛かって偽の巨大法線力 `fr` を生み、かつ法線・接線で同じ `k` を共有していた。
3. **異方性ボックス摩擦**: 2 接線を独立クランプしており、45° 方向で最大 \(\sqrt{2}\) 倍の異方性があった（原論文 §3.3）。
4. **反復内 `dual_update` と安定化機構の欠如**: `α` 安定化・`γ` 減衰・境界内側のみの `k` 増加・回転対角幾何剛性 `G̃` が未導入のため、ステップ末尾 1 回更新へ退避していた。

## Phase 構成

- **Phase 1（done / PR 1）**: ステップ末尾 `dual_update` を維持したまま、`fr` 上限・2D 等方クーロン円錐射影・Stiffness Rescaling・`k_n`/`k_t` 分離と `k_t` の `γ` 減衰を実装し、初回 tick 摩擦の定量テスト群とベースライン数値を確立する（`Refs #799`）
- **Phase 2（planned / PR 2）**: `dual_update` の反復内復活・`k_n` を含む `γ` 減衰・`α` 誤差安定化（または Post-stabilization）・回転対角幾何剛性 `G̃`・接線基底ウォーム整合を実装し、Phase 1 ベースライン比での初回 tick 静摩擦収束を実証、`architecture/` 正本を最終更新する（`Closes #799`）

## 定量ベースライン（Phase 1 → Phase 2 比較）

- **Phase 1 計測値**:
  - stick 領域 1 tick 目（球 1 点接触、初速 `0.05 m/s`）: `vx = 0.038931 m/s`, `wz = -0.055724 rad/s`, 接触点残留滑り `0.011069 m/s`（**残留率 22.14%**、純ペナルティ理論値 `1 / (1 + 3.5) = 22.22%` と一致）
  - 斜め着地球 1 tick 目（`y = 0.58`, 初速 `(3.0, -3.0, 0)`, 着地 tick 1）: `vx = 2.542217 m/s`, `wz = -2.457413 rad/s`（旧実装は `vx = 3.0, wz = 0.0`）
  - 2D クーロン円錐等方性（0° vs 45°、初速 `6.0 m/s`）: 1 tick 後速度差 `9.54e-7 m/s`, 20 tick 後移動距離差 `8.34e-7 m`（`1.686754 m`）
- **Phase 2 計測値**: （PR 2 完了時に記入）

## 完了条件

- [x] **Phase 1**: 新規接触 1 tick 目の水平減速・斜め着地 1 tick 目スピン獲得・0° vs 45° の等方クーロン円錐・`feature` 遷移時の摩擦連続性・高速斜め衝突の非発散が自動テストで緑
- [x] **Phase 1**: 既存の AVBD 単体テスト 17 件（`rigid_solver` 契約テスト 1 件を含め計 18 件）・`host-server` s-790 統合テスト（AVBD 既定および `--features rapier`）・`wasm32` ビルドがすべて緑、ベースライン計測値を本スライスへ記録
- [ ] **Phase 2**: `dual_update` を反復内へ戻し、`α` 誤差安定化（または Post-stabilization）・回転対角幾何剛性 `G̃`・接線基底ウォーム整合を導入した上で、着地 1 tick 目の残留滑りが Phase 1 比で大幅に低減することを自動テストで実証
- [ ] **Phase 2**: 既存の全テスト（10 段積み・100:1 高質量比・傾き起立・転がり・外部編集・非有限 fail-closed・ビット決定性・`host-server` 統合テスト）が緑
- [ ] **Phase 2**: [mod.rs](../../../../client/shared-sim/src/rigid_solver/avbd/mod.rs)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)・[client.md](../../../0_doc/architecture/client.md) の保証／非保証をコードと同じ PR で更新する
- [ ] 各 PR で `cargo fmt --check` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/rigid_solver/avbd/{mod.rs,narrowphase.rs,solve.rs,solver.rs,tests.rs}`、`client/host-server/src/sim/tests.rs`（必要時）、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)、[client.md](../../../0_doc/architecture/client.md)

← [s-790](s-790-rigid-solver-rapier-to-avbd.md)
