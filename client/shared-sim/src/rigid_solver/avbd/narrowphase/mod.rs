//! 接触生成（BVH2 ブロードフェーズ・形状別ナローフェーズ・ウォームスタート）（s-790 Phase B / s-1121）。
//!
//! Guarantees:
//! - 前 tick 姿勢と予測姿勢の拡張 AABB を包含する `spatial::FlatLbvh`（64B 兄弟対 BVH2）で
//!   オーバーラップペアを決定論的 `(min, max)` 昇順・定常ゼロアロケーションで列挙する。
//! - 予測姿勢（`predict` 後）で接触を作る。接触の局所アンカーは予測姿勢基準で保持する。
//! - 1 ペアあたり最大 `MAX_PAIR_CONTACTS` 点。候補が多いときは最深点から始め、残りは既選択点から最も遠い点を選ぶ。
//! - 箱同士の面軸衝突は参照面の側面で入射面をクリップした接触点を出し、辺軸衝突は支持辺の最短距離点ペアで
//!   エッジ-エッジ接触点を出す。
//! - 接触キー `(a, b, feature)` で前 tick の双対変数を引き継ぐ（同一ペアの同一特徴点のみ）。
//! - 静止・スリープ体同士のペアは生成しない。覚醒体が速く動いて接触したとき、スリープ体を起こす。
//!
//! Non-guarantees:
//! - 凹形状・複合コライダ・無限速度に対する貫通防止。

#![forbid(unsafe_code)]

mod box_box;
mod broadphase;
mod contacts;
mod shapes;

pub(super) use broadphase::build_contacts;
pub(super) use contacts::{Candidate, Contact, ContactKey, WarmStart, GROUND};
