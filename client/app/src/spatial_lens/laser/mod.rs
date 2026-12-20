//! Resonite-style interaction laser state (x00bd Stickiness / press-lock; x00ea Primary gate;
//! x00ee Settings ↔ prefs; x00f5 XR smooth wiring; s-554 quadratic Bezier curve;
//! s-556 XR UI Stickiness/Press-Lock, context cursor scaling, Desktop ShowInDesktop beam).
//!
//! Guarantees: angle-modulated smooth + sticky UV lock without heap alloc;
//! Primary visibility gate (`laser_show_primary_min`, default 0.1) separate from Grab≈0.7;
//! Settings-exposed fields + clamp/step for L1 prefs UI;
//! XR session applies `update_smoothed_direction` to world/UI beam aim (x00f5);
//! quadratic Bezier curve helper (`QuadraticBezier3`) from muzzle raw aim → smoothed/locked tip (s-554);
//! context-sensitive tip cursor kind & size multiplier (`LaserCursorKind`; s-556);
//! Default baseline（Alchemy XR/Dash 体感）: Smooth **0**（生向きパススルー）/
//! Start 0° / End 18° / Exp 1.8 / Mul 8 / Stick 0（Reset 先もこの値）。
//! `SmoothSpeed <= 0` → raw パススルー。レゾマガの「全フィールド 0」は Resonite 出荷既定と
//! みなさない（不正確の可能性）。Resonite 実機プリセットは未ピン止め。
//! Non-guarantees: haptics; double-click;
//! Inspector POS scrub UV is **not** driven by this module (Desktop uses panel hit /
//! `last_uv`; press-lock here stays for Hierarchy/click stickiness · x00f2).

#![forbid(unsafe_code)]

mod bezier;
mod config;
mod cursor;
mod state;

pub use bezier::QuadraticBezier3;
pub use config::{InteractionLaserConfig, LaserFloatParam};
pub use cursor::LaserCursorKind;
pub use state::HandLaserState;

#[cfg(test)]
mod tests;
