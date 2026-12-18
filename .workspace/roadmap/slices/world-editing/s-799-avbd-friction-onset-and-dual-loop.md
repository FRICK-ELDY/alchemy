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
| **Phase 1（摩擦モデル刷新・Hessian 正則化・ペナルティ分離と減衰）**: 摩擦上限を反復内の現在法線力 `fr = min(0, λ_n + k_n·C_n)` に基づく 2D 等方クーロン円錐 `‖f_t‖ ≤ μ|f_n|` とし、新規接触および `feature` 遷移時の初回 tick から非ゼロの摩擦とスピンが立ち上がる。クランプ時の接線 Hessian を 0 にせず Stiffness Rescaling（SPD・連続）で安定化し、ペナルティを `(k_n, k_t)` へ分離＋境界内側のみの成長に限定、`k_t` にウォームスタート `γ` 減衰を適用する | Phase 1 単体での着地 1 tick 目「完全 stick（滑り 0%）」（反復中に `λ_t` が育たないため初期剛性 `k0` による純ペナルティ応答相当に留まる） |
| **Phase 2（部分・出荷範囲）**: 回転の対角幾何剛性 `G̃`（原論文 §3.5）を 6×6 の回転ブロックへ加算し、接線力のウォームスタートを世界座標で保存して次 tick の接線基底へ射影し直す（法線の変化で基底が切り替わっても力を取り違えない）。双対更新はステップ末尾 1 回のまま | 反復内双対（原論文 Algorithm 1）による着地 1 tick 目の完全 stick。積層の振動・発散で不採用のため後続 [#802](https://github.com/FRICK-ELDY/alchemy/issues/802) へ分離 |
| **箱同士の接触（既存契約）**: 支持域内の重心を持つ箱が静止する通常の積み重ね（10 段・100:1 質量比・傾き起立の既存テスト）を維持する | 偏心して載った箱が傾きに伴って箱同士の接触を失い横倒しに落ちること（[#801](https://github.com/FRICK-ELDY/alchemy/issues/801) で追跡）。テストは有限性と地面より上であることのみ検証する |
| 既存の `RigidSolver` 契約（`step(&mut self, dt)` のみ、新規外部クレート追加なし、`#![forbid(unsafe_code)]`、全ターゲット共通、非有限 fail-closed、ビット決定性）を完全維持する | `SceneStore` / ワイヤプロトコル / `RigidBody` コンポーネント仕様の変更 |

## 根本原因の整理

1. **接線 Hessian の不連続ゼロ化**: `solve_body` が滑り状態（`|f_t| >= bound`）で接線 Hessian を `0.0` に落としていたため、回転慣性（並進の 1/6）のみで動摩擦トルクを受けてオーバーシュート・符号反転発散していた（原論文 §3.2 違反）。
2. **ペナルティ `k` の共有と無減衰単調増加**: `WarmStart` で `k` に `γ` 減衰がなく、育ち切った `k` が反復 0 の予測侵入 `c_n_pred` に掛かって偽の巨大法線力 `fr` を生み、かつ法線・接線で同じ `k` を共有していた。
3. **異方性ボックス摩擦**: 2 接線を独立クランプしており、45° 方向で最大 \(\sqrt{2}\) 倍の異方性があった（原論文 §3.3）。
4. **反復内 `dual_update` と安定化機構の欠如**: `α` 安定化・`γ` 減衰・境界内側のみの `k` 増加・回転対角幾何剛性 `G̃` が未導入のため、ステップ末尾 1 回更新へ退避していた。

## Phase 構成

- **Phase 1（done / [PR #800](https://github.com/FRICK-ELDY/alchemy/pull/800)）**: ステップ末尾 `dual_update` を維持したまま、`fr` 上限・2D 等方クーロン円錐射影・Stiffness Rescaling・`k_n`/`k_t` 分離と `k_t` の `γ` 減衰を実装し、初回 tick 摩擦の定量テスト群とベースライン数値を確立した（`Refs #799`）。
- **Phase 2（partial / 本 PR・`Refs #799`）**: 回転対角幾何剛性 `G̃` と接線ウォームスタートの世界座標保存を出荷した。反復内双対（`α` 誤差安定化・Post-stabilization・`k_n` 減衰を含む）は、以下の比較実験で安定な組み合わせが得られず不採用とした。
  - `α = 0.95`・`β = 1e3`（原論文相当）: 10 段積みの上端が 9.21 m へ沈降、傾き箱が反転、高速衝突で発散。
  - `α = 0`: 10 段積みが爆発（上端 41.8 m）。
  - Post-stabilization: 積層が崩壊（上端 7.45 m）。
  - 反復数 30: 上端 18.75 m（悪化）。
  - 摩擦のみ反復内化: 上端 14.74 m。
  - 成長率 `β = 1e2`: 2 段積みで振動（v ≈ 2 m/s）。

  いずれも [#802](https://github.com/FRICK-ELDY/alchemy/issues/802) で追跡する。
- **後続（Phase 3 候補）**: 箱同士の支持消失（[#801](https://github.com/FRICK-ELDY/alchemy/issues/801)）と、反復内双対の安定化（[#802](https://github.com/FRICK-ELDY/alchemy/issues/802)）。

## 定量ベースライン（Phase 1 → Phase 2 比較）

- **Phase 1 計測値**:
  - stick 領域 1 tick 目（球 1 点接触、初速 `0.05 m/s`）: `vx = 0.038931 m/s`, `wz = -0.055724 rad/s`, 接触点残留滑り `0.011069 m/s`（**残留率 22.14%**、純ペナルティ理論値 `1 / (1 + 3.5) = 22.22%` と一致）
  - 斜め着地球 1 tick 目（`y = 0.58`, 初速 `(3.0, -3.0, 0)`, 着地 tick 1）: `vx = 2.542217 m/s`, `wz = -2.457413 rad/s`（旧実装は `vx = 3.0, wz = 0.0`）
  - 2D クーロン円錐等方性（0° vs 45°、初速 `6.0 m/s`）: 1 tick 後速度差 `9.54e-7 m/s`, 20 tick 後移動距離差 `8.34e-7 m`（`1.686754 m`）
- **Phase 2 計測値（出荷範囲）**:
  - stick 残留率: `0.2214`（Phase 1 と同等。**反復内双対を入れない限り改善しない**ことを確認）
  - 斜め着地球 1 tick 目: `vx = 2.542331 m/s`, `wz = -2.456664 rad/s`（Phase 1 と同等。G̃ による回転応答の微小な差のみ）
  - 10 段積み上端: `9.501733 m`（既存テストの許容内で維持）
  - 2 段積み上段: `y = 1.499986`, 最大速度 `0`（静止）
  - 偏心箱: 有限かつ地面より上であることのみ検証（横倒しの既知の非保証は #801）

## 完了条件

- [x] **Phase 1**: 新規接触 1 tick 目の水平減速・斜め着地 1 tick 目スピン獲得・0° vs 45° の等方クーロン円錐・`feature` 遷移時の摩擦連続性・高速斜め衝突の非発散が自動テストで緑
- [x] **Phase 1**: 既存の AVBD 単体テスト・`host-server` s-790 統合テスト（AVBD 既定および `--features rapier`）・`wasm32` ビルドがすべて緑、ベースライン計測値を本スライスへ記録
- [ ] **Phase 2（部分）**: 回転対角幾何剛性 `G̃` と接線ウォームの世界座標保存を導入し、G̃ の列ノルムが有限差分と一致する自動テストで緑（完了）。着地 1 tick 目の残留滑りの大幅低減は**未達成**（反復内双対が必要で [#802](https://github.com/FRICK-ELDY/alchemy/issues/802) へ分離）
- [x] **Phase 2**: 既存の全テスト（10 段積み・100:1 高質量比・傾き起立・転がり・外部編集・非有限 fail-closed・ビット決定性・`host-server` 統合テスト）が緑（偏心箱のみ期待値を変更、理由は #801）
- [x] **Phase 2**: 偏心箱の期待値を「有限かつ地面より上」へ変更した理由を本スライスと PR に記録し、既知の非保証として [#801](https://github.com/FRICK-ELDY/alchemy/issues/801) で追跡
- [x] **Phase 2**: [mod.rs](../../../../client/shared-sim/src/rigid_solver/avbd/mod.rs)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)・[client.md](../../../0_doc/architecture/client.md) の保証／非保証をコードと同じ PR で更新する
- [ ] 各 PR で `cargo fmt --check` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/rigid_solver/avbd/{mod.rs,narrowphase.rs,solve.rs,solver.rs,tests.rs}`、`client/host-server/src/sim/tests.rs`（必要時）、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)、[client.md](../../../0_doc/architecture/client.md)

← [s-790](s-790-rigid-solver-rapier-to-avbd.md)
