//! What the voice bus needs from its host (x0151).
//!
//! Implementor's contract (the bus relies on it; it does not re-derive any of it):
//! - [`VoiceEnv::fingerprint`] and [`VoiceEnv::peer_distance_m`] are allocation-free and cheap
//!   enough to call per received sample and per 20 ms tick.
//! - [`VoiceEnv::session`] returns `Some` only while the voice path is **armed**: in a room, with
//!   exactly one live room key and epoch (voice never dual-opens a key switch), and a session
//!   signing key that peers can already look up. Any change of those inputs changes the
//!   fingerprint, which makes the receive pipeline and the send path drop their state before
//!   resuming (x0151 完了条件 9).
//! - [`VoiceSession::room_key`] is the **live** key only; a key that is merely pending must never
//!   be handed out to open or seal audio.
//!
//! Non-guarantees: that the host detects every change instantly (frames between a change and its
//! observation are handled by the fingerprint re-check, not prevented), and any transport
//! behaviour (see `audio`).

use std::sync::{Arc, Mutex};

use alchemy_protocol::audio_wire::AudioWireError;
use alchemy_protocol::wire_aead::ROOM_KEY_LEN;
use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_clip::VoiceClipRingBuffer;

use crate::audio_rx::RxStats;
use crate::peer_presence::PeerSession;
use crate::voice_control::VoiceControl;

/// Why a voice frame / checkpoint was not signed (x0151).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSignError {
    /// The host holds no session signing key (left / not joined).
    NoSession,
    /// The host's session signing key changed since the caller's snapshot.
    KeyRotated,
    Wire(AudioWireError),
}

/// Immutable inputs of one armed voice generation.
#[derive(Clone)]
pub struct VoiceSession {
    /// The armed fingerprint this snapshot was built under (coherence is checked at build time;
    /// callers re-compare it against [`VoiceEnv::fingerprint`] after slow work).
    pub fp: VoiceFingerprint,
    pub room_id: Arc<str>,
    pub wire_cap: Arc<str>,
    pub local_sub: String,
    pub room_key: Arc<[u8; ROOM_KEY_LEN]>,
    pub epoch: u64,
    pub session_pub: [u8; PUBLIC_KEY_LENGTH],
}

impl std::fmt::Debug for VoiceSession {
    // No key material in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceSession")
            .field("generation", &self.fp.generation)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

/// Cheap change detector for [`VoiceSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceFingerprint {
    pub armed: bool,
    pub generation: u64,
    pub host_generation: u64,
    /// Live Room key epoch (a key switch that bumps nothing else still changes the fingerprint).
    pub epoch: u64,
    pub session_pub: [u8; PUBLIC_KEY_LENGTH],
}

/// What was true when a report-ring entry was produced. The entry is written after other locks
/// were released, so the writer re-checks this **under the ring lock**: a Leave / sign-out
/// ([`VoiceControl::end_lifecycle`] runs before the ring is cleared) or any fingerprint change in
/// between turns the write into a no-op instead of leaking audio into the next session's ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RingStamp {
    pub(crate) lifecycle: u64,
    pub(crate) fp: VoiceFingerprint,
}

/// Run `f` on the report ring if `stamp` is still current. `None` = stale, nothing was written.
pub(crate) fn with_current_ring<R>(
    env: &dyn VoiceEnv,
    stamp: &RingStamp,
    f: impl FnOnce(&mut VoiceClipRingBuffer) -> R,
) -> Option<R> {
    let mut ring = env.ring().lock().unwrap_or_else(|p| p.into_inner());
    if env.control().lifecycle() != stamp.lifecycle || env.fingerprint() != stamp.fp {
        return None;
    }
    Some(f(&mut ring))
}

/// Room coordinates that exist as soon as the room bus is up (before Presence arrives).
#[derive(Clone)]
pub struct VoiceIdentity {
    pub room_id: Arc<str>,
    pub wire_cap: Arc<str>,
    pub local_sub: String,
}

impl std::fmt::Debug for VoiceIdentity {
    // `wire_cap` is a routing capability: keep it out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceIdentity")
            .field("room_id", &self.room_id)
            .field("local_sub", &self.local_sub)
            .finish_non_exhaustive()
    }
}

pub trait VoiceEnv: Send + Sync + 'static {
    /// Alloc-free armed / generation snapshot.
    fn fingerprint(&self) -> VoiceFingerprint;

    /// Full snapshot; `None` when not armed.
    fn session(&self) -> Option<Arc<VoiceSession>>;
    /// Room / wire_cap / local sub for key construction; `None` before join. They must pass
    /// `validate_room_id` / `validate_wire_cap` / `validate_audio_sender_sub` (the bus refuses to
    /// start otherwise, so a wildcard can never become a publish / subscribe key segment).
    fn identity(&self) -> Option<VoiceIdentity>;
    /// Presence-announced `(entity, session_pub)` of a remote `sub`.
    fn peer_session(&self, sub: &str) -> Option<PeerSession>;
    fn sign_frame(&self, s: &VoiceSession, frame: &mut AudioFrame) -> Result<(), AudioSignError>;
    fn sign_checkpoint(
        &self,
        s: &VoiceSession,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError>;
    fn control(&self) -> &VoiceControl;
    fn ring(&self) -> &Mutex<VoiceClipRingBuffer>;
    /// Meters between the local `user_root` and the Presence entity of remote `sub`
    /// (personal-space shield input, x0152). `None` when either pose is unknown. Allocation-free.
    fn peer_distance_m(&self, sub: &str) -> Option<f32>;
    /// Receive-gate counters of the last [`crate::GATE_LOG_INTERVAL`], handed over by the
    /// subscriber thread right before it logs them (counts only, never audio). Default: ignored.
    /// Runs **on the subscriber thread**: it must not block and must stay cheap (no I/O, no
    /// waiting on locks held across frames), or receive stalls for every peer.
    fn on_rx_stats(&self, _stats: &RxStats) {}

    /// A frame just entered the jitter buffer (mixer path). `timestamp_ms` is the sender's
    /// `AudioFrame.timestamp_ms` (wall clock). Default: ignored.
    /// Runs **on the subscriber thread**: must stay cheap (no I/O, no long locks) or every peer
    /// stalls. Used by the Compose load probe (x0154 Phase 2c) for send→mixer latency.
    fn on_frame_played(&self, _timestamp_ms: u64) {}
}
