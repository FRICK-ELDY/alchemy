//! AVBD（Augmented Vertex Block Descent）剛体ソルバー — s-790 Phase B（`host-server` 既定）。
//!
//! Guarantees:
//! - [`AvbdRigidSolver`] は [`super::RigidSolver`]（`step(&mut self, dt)` のみ）を実装し、
//!   Phase A の比較用 `RapierRigidSolver`（optional `rapier` feature）と同じ同期 API
//!   （`set_gravity` / `sync_from_sheet` / `write_back_to_sheet` / `sync_sleeping_to_sheet` /
//!   `has_active_dynamic`）を持つ。
//! - 追加の外部クレートなし（`glam` のみ）。`#![forbid(unsafe_code)]`。
//! - 形状は OBB（`BoxCollider`）・球（`SphereCollider`）・静的地面（上面 `y = 0`）。
//!   1 ペアあたり最大 4 接触点、speculative margin 付き。
//! - 接触ごとの法線力（AL 双対 + 線形ペナルティ）と、stick 基準の 2D 等方クーロン円錐摩擦
//!   （上限 `μ·|f_n|`、滑り時は Stiffness Rescaling で SPD・連続な接線 Hessian を維持）を解く。
//!   ペナルティは `(k_n, k_t)` に分離し、`k_t` はウォームスタートで減衰・stick 内側のみで成長させる。
//!   回転の対角幾何剛性 `G̃`（AVBD 原論文 §3.5）を 6×6 の回転ブロックへ加算し、接線力のウォームスタートは
//!   世界座標で保存して次 tick の接線基底へ射影し直す（法線の変化で基底が切り替わっても力を取り違えない）。
//!   双対 λ とペナルティの更新はステップごとに 1 回（反復の外）で行う。反復内更新（原論文 Algorithm 1）は
//!   s-799 Phase 2 で検証し、積層の振動・発散により不採用（後続 #802）。
//! - 反発は接触の事後インパルスで近似する（閾値未満の接近速度には付与しない）。
//! - 非有限入力の行は追跡から外し（evict）、非有限出力は直前の安全姿勢へ戻す（fail-closed）。
//! - 行ごとの SoA 状態・接触バッファは再利用し、定常状態でのヒープ確保を避ける。
//!
//! Non-guarantees:
//! - Rapier（PGS/TGS）との数値・跳ね方の一致（データ互換のみ保証）。
//! - エッジ-エッジ接触の厳密解（箱同士はコーナー由来の接触点で近似する）。
//! - 箱同士の接触点の重複排除: 同じ隅が両側の候補として重複し得る（点数上限 4 で切るため、姿勢が偏る場合がある）。
//! - 反発は接触点数での按分による近似（完全反発の厳密値ではない）。
//! - 十字に交差する細長い箱など、どちらの頂点も相手の内部に入らない配置は接触 0 件となりすり抜け得る。
//! - 凹形状・複合子孫コライダ・連続衝突検出（CCD）。高速体の貫通は保証しない。
//! - 新規接触 1 tick 目の完全 stick（双対がステップ末尾 1 回のため、初期剛性 `k0` による純ペナルティ応答相当に
//!   留まる；残留滑りは初速の約 22%。反復内双対で 0% にできるが積層が振動するため未解決、後続 #802）。
//! - 箱同士の支持消失: 偏心して載った箱は、重心が支持域内でも傾いて横倒しに落ち得る（下の箱（支持側）の角との
//!   接触が傾きに伴って消える；後続 #801）。
//! - 大規模スタック（数十段以上）の収束保証。反復回数は固定値。
//! - クロスアーキテクチャのビット一致（決定論）。

#![forbid(unsafe_code)]

mod narrowphase;
mod solve;
mod solver;
mod state;

#[cfg(test)]
mod tests;

pub use solver::AvbdRigidSolver;
