//! AVBD（Augmented Vertex Block Descent）剛体ソルバー — s-790 Phase B（`host-server` 既定）。
//!
//! Guarantees:
//! - [`AvbdRigidSolver`] は [`super::RigidSolver`]（`step(&mut self, dt)` のみ）を実装し、
//!   Phase A の比較用 `RapierRigidSolver`（optional `rapier` feature）と同じ同期 API
//!   （`set_gravity` / `sync_from_sheet` / `write_back_to_sheet` / `sync_sleeping_to_sheet` /
//!   `has_active_dynamic`）を持つ。
//! - 追加の外部クレートなし（`glam` のみ）。`#![forbid(unsafe_code)]`。
//! - 広域判定は `spatial::FlatLbvh`（64B キャッシュライン整列兄弟対 BVH2・固定スタック反復トラバーサル・
//!   定常ゼロアロケーション・`(min, max)` 昇順の決定論的ペア順序）を用いる（s-1121）。
//! - 形状は OBB（`BoxCollider`）・球（`SphereCollider`）・静的地面（上面 `y = 0`）。
//!   1 ペアあたり最大 4 接触点、speculative margin 付き。箱同士の面軸衝突は SAT の面法線で参照面を決め、
//!   入射面を参照面の側面でクリップして接触点を作る。辺軸衝突は支持辺同士の最短距離点ペアによる
//!   エッジ-エッジ接触を生成する（s-1121）。
//! - 高速移動する動的剛体に対して、安全移動量を超過する tick のみ適応サブステップ CCD
//!   （`1..=CCD_MAX_SUBSTEPS`）を適用し、薄い床・壁のすり抜けを防ぐ（通常速度帯は 1 サブステップ・s-1121）。
//! - 接触ごとの法線力（AL 双対 + 線形ペナルティ）と、stick 基準の 2D 等方クーロン円錐摩擦
//!   （上限 `μ·|f_n|`。滑り時の接線 Hessian は `k_t` をそのまま使う（参照実装と同じ））を解く。
//!   ペナルティは `(k_n, k_t)` に分離し、質量正規化（`m_eff / h²`）した上で、stick 内側のみで成長させる。
//!   双対 λ とペナルティは各反復のブロック降下の後に更新する（AVBD 原論文 Algorithm 1）。
//!   誤差安定化 `α = 0.95` は既存の貫通（負の分離）にだけ掛け、投機的接触には掛けない。
//!   接線力のウォームスタートは世界座標で保存し、次 tick の接線基底へ射影し直す（基底が切り替わっても取り違えない）。
//!   接触は一次（線形化）拘束として扱い、二次の幾何剛性は入れない（参照実装と同じ）。
//!   初速 0.05 m/s・球 1 点接触の新規接触 1 tick 目の残留滑りは約 0.04%（計測値。s-799）。
//! - 反発は接触の事後インパルスで近似する（閾値未満の接近速度には付与しない）。
//! - 非有限入力の行は追跡から外し（evict）、非有限出力は直前の安全姿勢へ戻す（fail-closed）。
//! - 行ごとの SoA 状態・接触バッファは再利用し、定常状態でのヒープ確保を避ける。
//!
//! Non-guarantees:
//! - Rapier（PGS/TGS）との数値・跳ね方の一致（データ互換のみ保証）。
//! - 反発は接触点数での按分による近似（完全反発の厳密値ではない）。
//! - 凹形状・複合子孫コライダ・無限速度や極端な質量比（例: 10⁶ 倍）に対する厳密な物理・CCD 保証。
//! - 偏心して載る箱の直立: 2 段積み（偏心量 0.48 まで・50:1 高質量比・高速落下）、4〜5 段の階段積み、
//!   4 段のねじり積み、および支持域外重心の正常な転倒・静止を自動テストで確認した（#801）。
//!   極端な高質量比（100:1 以上）での偏心積みや、支持域全体に対する厳密な静力学一致は保証しない。
//! - 大規模スタック（数十段以上）の収束保証。反復回数は固定値。
//! - クロスアーキテクチャのビット一致（決定論）。

#![forbid(unsafe_code)]

mod narrowphase;
mod solve;
mod solver;
mod state;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ccd;
#[cfg(test)]
mod tests_s1121;

pub use solver::AvbdRigidSolver;
