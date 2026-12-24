//! Dash chrome + session-enter overlay paint (x00ff / x011a / ui-core chrome path).
//!
//! Guarantees: Room-tab heal stays single-site inside [`build_chrome_view`];
//! top/bottom bars + tab strip built via [`alchemy_ui_core::UiBuilder`] + Theme;
//! voice cluster (mic mode / meter / speaker) + Safe Mode shield + Settings gear
//! (top-right, icon-only) via `DashLayerBuilder`;
//! auth login/logout/register are **not** on top chrome (Home left pane);
//! mic-mode dropdown paints into a chrome **popup** layer (packed after page so the center
//! board does not occlude it); Step1/Sign in locked strip is Home/Inventory/Room/Exit
//! (Settings lives on the top bar; locked = muted, no hit);
//! Session Enter overlay uses `DashLayerBuilder` + UIX `ModalOverlay`.
//! Non-guarantees: Whisper/Shout/Broadcast selection (stubs). Live meter tint follows
//! `MicVoiceMode::from_mic_muted` (Mute/Normal only); `mode_tint` keeps stub colors ready.
//! Pitch bins are F0 history from pulls (sparkline contour); L→R fill is RMS level.
//! Noise-gate drag is visual-only.

mod bars;
mod hud;
mod overlays;

pub(crate) use self::bars::build_chrome_view;
pub(crate) use self::hud::build_chrome_hud_view;
#[cfg(test)]
pub(crate) use self::hud::{METER_H, METER_W};
