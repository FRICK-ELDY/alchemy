//! Local voice policy shared by UI, the Zenoh audio bus and the final mix (x0151).
//!
//! Guarantees:
//! - [`VoiceControl::silence`] (mute / block / out-of-audible-range) takes effect for the
//!   **next** receive-gate check and the **next** mix tick: both read this state directly, so a
//!   change is never waiting on a queue.
//! - Every `silence` stamps the peer with a fresh *flush epoch*. A receive pipeline that sees a
//!   flush epoch it has not applied yet drops that peer's jitter buffer, decoder history and
//!   packet lineage **even if the peer was un-silenced again in between**. A quick mute → unmute
//!   therefore never resurrects audio that was queued before the mute.
//! - The microphone is muted by default; the transmit gate (`audio-io`) stays closed until
//!   [`VoiceControl::request_transmit_approval`] is honoured by the voice thread.
//! - A live Relay / put failure calls [`VoiceControl::on_relay_lost`]: mute + clear pending
//!   approval so an automatic Zenoh reconnect never resumes the mic by itself (x0154 Phase 2b).
//!   The chrome / Voice panel show **Muted** (not Unavailable) plus a
//!   [`TransmitHaltNotice`] so the user sees why send stopped and can re-approve after
//!   [`VoiceControl::on_relay_restored`].
//! - [`leave_room`] ends every running voice thread (lifecycle bump) and frees the report ring;
//!   [`sign_out`] does the same and additionally drops the per-account policy and the report draft.
//!
//! - Personal-space shield inputs (x0152): the viewer's age tier defaults to **minor** and the
//!   shield is ON; a minor can never switch it off (the DSP forces it, the UI only mirrors that).
//!   A peer's friend status comes from [`crate::friend_cache::FriendCache`] (fail-closed:
//!   unknown / expired = non-friend).
//! - Phase 2 (x0152): per-peer volume, speaker flags, talk mode (toggle / hold), self-mic state
//!   published by the voice thread, and device / mic-test requests consumed on that thread.
//! - Phase 3 (x0152): Safe Mode overlays non-friend silence (voice + avatar hide) without writing
//!   individual mute / block bits; exit keeps those choices and leaves the mic OFF. Local block
//!   persistence is the client's prefs file (this crate only owns the RAM policy).
//!
//! Non-guarantees: persistence of mute / devices / talk mode (RAM only; block persistence lives
//! outside this crate), audio already handed to the OS, unmuting sending audio that was never
//! captured, where peers stand (callers pass the distance), and host-side state beyond policy +
//! ring (the client's report flow is its own).

mod mic_devices;
mod policy;
mod state;

#[cfg(test)]
mod tests;

pub use alchemy_audio_core::shield::AgeTier;
pub use alchemy_audio_core::speaking::AudioLevelSnapshot;
pub use state::{
    leave_room, sign_out, DeviceRow, DeviceSelectRequest, DeviceSnapshot, PeerAudibility,
    PeerExplicit, SelfMicState, SilenceReason, TalkMode, TransmitHaltNotice, VoiceControl,
    MAX_DEVICE_ROWS, OUTPUT_VOLUME_MAX_PCT, SPEAKING_HOLD,
};
