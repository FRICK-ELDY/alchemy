//! Epoch / Arena sim path: construction, `step_dt`, FrameBridge barrier, hierarchy, ground / sanitize / frame delta.
//!
//! # Sheet sync × SimPatch（S26 / P2-3）
//!
//! Publish 経路では同一 Work 面へ **2 本の書き込み**が並走する。実行順と競合は下表が正本
//! （[`super::PhysicsWorld::step_dt`] 内・Carry-Over 直後）。引退条件は roadmap
//! `scene_store_sim_arena.md` §9。
//!
//! | 段階 | 書き手 | 対象列 | 同一列競合時 |
//! |:---|:---|:---|:---|
//! | 1 | `SimArena::carry_over` | dirty 窓の pos/rot/state_bits | 前 Published → Work の種 |
//! | 2 | `sync_dirty_sheet_to_arena_work` | dirty EpochSheet 行の pos/rot | Sheet（f64→f32）が Work を上書き |
//! | 3 | `pending_sim_patches` → `SimArena::apply_patches` | remapped `SimPatch` | **SimPatch が勝ち**（Sheet sync を上書き）。`SetLocalTransform.teleport` は sticky OR（`false` は消さない） |
//! | 4 | `pending_teleport_rows` / enabled rising | TELEPORT ビット | `write_teleport(..., true)` の再主張のみ |
//!
//! 保証: 未マップ / 高 wire ID の `SimPatch` は [`super::PhysicsWorld::apply_sim_patches`] で
//! fail-closed スキップ（Arena をリサイズしない）。Idle（`moved==false` かつ
//! pending 空）は Carry/Sync/Patch/Rotate を丸ごとスキップする。
//! 非保証: Facade の `apply_sparse` が SimPatch を積むこと（構造編集は FrameBridge
//! 密経路のまま）。`drain_sim_patches` 結線は S26 済み。
//!
//! ## Sheet sync の残範囲と SimPatch 一本化・引退条件（s-947 / 正本: `scene_store_sim_arena.md` §9）
//!
//! 現時点で Sheet sync が担う残範囲は次の 3 経路に限定される:
//! 1. `EpochSheet`（f64・Ring3 正本）の dirty 行から `SimArena` Work 面への `pos`/`rot` 写し（`sync_dirty_sheet_to_arena_work`）
//! 2. `Facade::apply_sparse` 経由の構造編集（密 Reparent / SetField は FrameBridge 経由で Sheet を更新し SimPatch を積まない）
//! 3. `EpochSnapshotPair` / 30Hz dirty 配送が Sheet Arc を直接読む Ring3 出力経路
//!
//! 引退ゲート（すべて満たすまで Sheet sync を削除しない）:
//! - `[x0117]`（着手ゲート: **2027-01-31** 以降）XPBD / hierarchy が Arena Work 面へ直接書き込み、Sheet 依存を投影のみへ縮小
//! - `[x0118]` Ring3（`EpochSnapshotPair` / 30Hz dirty 配送）が Arena `Published` 由来へ切替完了
//! - `[x0119]`（目標レビュー: **2027-03-31**）`sync_dirty_sheet_to_arena_work` の毎 publish 必須性を撤廃し、
//!   先祖返りゼロ・TELEPORT snap・`holder_slot` / grab 物理権威単一化の否定系テストが Arena 正本経路で全緑

mod barrier;
mod build;
mod hierarchy;
mod logic_pose;
mod queue;
mod step;

pub(super) use build::{
    alloc_dynamic_sphere, entry_quat_xyzw, entry_scale_f32, user_root_slot_of, xf_at,
};
