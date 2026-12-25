//! Client-local avatar voice lip-sync, deterministic auto-blink, and VRM / Modular Avatar
//! Expression runtime (s-1152).
//!
//! Guarantees:
//! - Evaluates VRM standard 5-vowel visemes (`aa` / `ih` / `ou` / `ee` / `oh`) purely
//!   client-locally from existing `voice-bus` normalized RMS / spectral balance snapshots with
//!   zero extra Zenoh wire bandwidth and zero steady-state heap allocations.
//! - Strictly honors voice safety & privacy contracts: self-mic mute, non-speaking, peer
//!   mute/block, Safe Mode non-friend hiding, and full personal-space attenuation immediately
//!   snap all lip-sync viseme weights to `0.0`.
//! - Drives deterministic per-avatar auto-blink (`blink` / `blinkLeft` + `blinkRight`) and
//!   VRM Expression presets + Modular Avatar toggles (BlendShape + Submesh visibility +
//!   exclusive groups) with VRM 1.0 `overrideBlink` / `overrideMouth` arbitration to prevent
//!   double-addition artifacts.
//! - Sanitizes every output BlendShape weight fail-closed to finite `[0.0, 1.0]` and clears
//!   all per-avatar state immediately on avatar swap, removal, or room Leave.
//!
//! Non-guarantees:
//! - Biometric eye-tracking or face-tracking camera SDK integration.
//! - Audio recording, external transmission, or AI emotion inference from speech.
//! - Full Unity Animator state-machine emulation beyond Expression / BlendShape / Submesh
//!   visibility toggles.

#![forbid(unsafe_code)]

mod binding;
mod blink;
mod composer;
mod lip_sync;
mod pool;

#[cfg(test)]
mod tests;

pub use binding::resolve_alchemy_ma_toggles;
pub use composer::ToggleState;
pub use pool::AvatarExpressionPool;
#[cfg(test)]
pub use {
    binding::{
        sanitize_weight, AvatarExpressionBinding, ExpressionOverrideMode, ExpressionPresetDef,
        ModularAvatarToggleDef, SubmeshVisibility, VrmExpressionPreset, VISEME_COUNT,
    },
    blink::AutoBlinkState,
    composer::ExpressionComposer,
    lip_sync::LipSyncState,
};
