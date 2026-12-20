//! AVBD の行単位 SoA 状態と `EpochSheet` との同期・書き戻し（s-790 Phase B）。
//!
//! Guarantees:
//! - 同期契約は Phase A（`RapierRigidSolver`）と同一。動的かつ `GRABBED` でない
//!   行は `tick_start` の姿勢を初期値とし、それ以外は `curr` の姿勢を使う（`xpbd` の二重積分防止）。
//! - 非有限の姿勢・形状・質量の行は追跡から外す（evict）。書き戻しの非有限値は直前の安全姿勢へ戻す。
//! - 外部編集（Inspector POS・Grab 解放・テレポート等）で姿勢が乖離したら、速度を 0 に戻して再同期する。
//!
//! Non-guarantees:
//! - 世代（generation）以外の ABA 検出。
//! - 跨 tick の厳密な速度保存（外部編集・再出現行では速度をリセットする）。

#![forbid(unsafe_code)]

mod columns;
mod sync;

pub(super) use columns::{Columns, Shape};
