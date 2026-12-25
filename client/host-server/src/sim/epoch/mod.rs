//! Epoch / Arena sim path: construction, `step_dt`, FrameBridge barrier, hierarchy, ground / sanitize / frame delta.
//!
//! # SimArena Work 直接更新 × SimPatch（s-1122）
//!
//! Publish 経路では XPBD・RigidSolver・階層伝播・Inspector・`SimPatch` が
//! `SimArena` Work 面へ直接書き込む（s-1122 で旧 Sheet→Arena 橋渡しを廃止）。
//!
//! | 段階 | 書き手 | 対象列 | 同一列競合時 |
//! |:---|:---|:---|:---|
//! | 1 | `SimArena::carry_over` | dirty 窓の pos/rot/scale/state_bits | 前 Published → Work の種 |
//! | 2 | pre-step / XPBD / RigidSolver / ground / sanitize / Inspector / Step 3 階層伝播 | 更新行の world pos (`f64`→セル相対 `f32`) / rot / scale | 後段のステップが Work を直接上書き |
//! | 3 | `pending_sim_patches` → `SimArena::apply_patches` | remapped `SimPatch` | **SimPatch が勝ち**。`SetLocalTransform.teleport` は sticky OR（`false` は消さない） |
//! | 4 | `pending_teleport_rows` / enabled rising | TELEPORT ビット | `write_teleport(..., true)` の再主張のみ |
//! | 5 | `ArenaSnapshotPair` + `EpochSnapshotPair` 出版 → `SimArena::rotate_faces` → `wire_dirty.absorb_slots` | Published 面 & 30Hz デルタ | Idle（`moved==false` かつ pending 空）は `clear_this_tick_dirty` のみで rotate しない |
//!
//! 保証: 未マップ / 高 wire ID の `SimPatch` は [`super::PhysicsWorld::apply_sim_patches`] で
//! fail-closed スキップ（Arena をリサイズしない）。

mod barrier;
mod build;
mod hierarchy;
mod logic_pose;
mod queue;
mod step;

pub(super) use build::{
    alloc_dynamic_sphere, entry_quat_xyzw, entry_scale_f32, user_root_slot_of, xf_at,
};
