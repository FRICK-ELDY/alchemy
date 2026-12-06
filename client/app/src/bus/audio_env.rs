//! What the voice bus needs from the rest of the client (x0151).
//!
//! Guarantees:
//! - [`VoiceEnv::fingerprint`] / [`VoiceEnv::generation`] are allocation-free and cheap enough to
//!   call per received sample and per 20 ms tick.
//! - A [`VoiceSession`] exists only while the voice path is **armed**: joined, live Room key,
//!   no pending epoch switch (voice never dual-opens), no KeyStale, Intent session installed with
//!   no host-generation rotation in flight, and a Presence accepted for the current host
//!   generation. Any change of the inputs changes the fingerprint, which makes the receive
//!   pipeline and the send path drop their state before resuming (x0151 完了条件 9).
//! - Voice uses the **live** key only: `pending_room_aead` is never used to open or seal audio.
//!
//! Non-guarantees: that the host actually rotated (detection is local), instant stop before the
//! change is observed, and any transport behaviour (see `audio`).

use std::sync::{Arc, Mutex};

use alchemy_protocol::validate_audio_sender_sub;
use alchemy_protocol::wire_aead::ROOM_KEY_LEN;
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_clip::VoiceClipRingBuffer;

use crate::intent_session::AudioSignError;
use crate::peer_presence::PeerSession;
use crate::scene::SharedState;
use crate::voice_control::VoiceControl;

/// Immutable inputs of one armed voice generation.
#[derive(Clone)]
pub(crate) struct VoiceSession {
    /// The armed fingerprint this snapshot was built under (coherence is checked at build time;
    /// callers re-compare it against [`VoiceEnv::fingerprint`] after slow work).
    pub fp: VoiceFingerprint,
    pub room_id: Arc<str>,
    pub wire_cap: Arc<str>,
    pub local_sub: String,
    pub room_key: Arc<[u8; ROOM_KEY_LEN]>,
    pub epoch: u64,
    pub session_pub: [u8; 32],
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
pub(crate) struct VoiceFingerprint {
    pub armed: bool,
    pub generation: u64,
    pub host_generation: u64,
    /// Live Room key epoch (a key switch that bumps nothing else still changes the fingerprint).
    pub epoch: u64,
    pub session_pub: [u8; 32],
}

/// What was true when a report-ring entry was produced. The entry is written after other locks
/// were released, so the writer re-checks this **under the ring lock**: a Leave / sign-out
/// ([`VoiceControl::end_lifecycle`] runs before the ring is cleared) or any fingerprint change in
/// between turns the write into a no-op instead of leaking audio into the next session's ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RingStamp {
    pub lifecycle: u64,
    pub fp: VoiceFingerprint,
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
pub(crate) struct VoiceIdentity {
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

pub(crate) trait VoiceEnv: Send + Sync + 'static {
    /// Alloc-free armed / generation snapshot.
    fn fingerprint(&self) -> VoiceFingerprint;

    /// Full snapshot; `None` when not armed.
    fn session(&self) -> Option<Arc<VoiceSession>>;
    /// Room / wire_cap / local sub for key construction; `None` before join.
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
}

struct ArmedInputs {
    session_pub: [u8; 32],
    host_generation: u64,
}

impl SharedState {
    /// Everything except the room key, with no allocation. `None` = not armed.
    fn voice_armed_inputs(&self) -> Option<ArmedInputs> {
        if !self
            .room_bus_started
            .load(std::sync::atomic::Ordering::SeqCst)
            || self.key_stale()
        {
            return None;
        }
        let joined_sub_ok = self
            .auth
            .lock()
            .ok()
            .is_some_and(|g| g.is_joined() && g.local_sub.as_deref().is_some_and(valid_sub));
        if !joined_sub_ok
            || self.pending_room_aead_epoch().is_some()
            || self
                .host_rotation_in_flight
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return None;
        }
        // Rotation in flight: the live key still signs but peers will move to the new one.
        if self
            .pending_intent_session
            .lock()
            .ok()
            .is_none_or(|g| g.is_some())
        {
            return None;
        }
        let session_pub = self
            .intent_session
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.session_pub()))?;
        // Presence accepted for the current host generation (cleared on Leave / rotation).
        let host_generation = self
            .presence_gen_rev
            .lock()
            .ok()
            .and_then(|g| g.map(|gr| gr.host_generation))?;
        // The Manifest decides the current generation: a Presence from another one (or a Manifest
        // that has already moved on) means the peer table is not ours to trust yet.
        let manifest_generation = self
            .manifest_gen_rev
            .lock()
            .ok()
            .and_then(|g| g.map(|gr| gr.host_generation))?;
        if manifest_generation != host_generation {
            return None;
        }
        Some(ArmedInputs {
            session_pub,
            host_generation,
        })
    }
}

fn valid_sub(sub: &str) -> bool {
    validate_audio_sender_sub(sub).is_ok()
}

impl VoiceEnv for SharedState {
    fn fingerprint(&self) -> VoiceFingerprint {
        let generation = self.bus_generation();
        let live = self.live_room_aead();
        match (self.voice_armed_inputs(), live) {
            (Some(a), Some((_, epoch))) if self.wire_cap().is_some() => VoiceFingerprint {
                armed: true,
                generation,
                host_generation: a.host_generation,
                epoch,
                session_pub: a.session_pub,
            },
            _ => VoiceFingerprint {
                armed: false,
                generation,
                host_generation: 0,
                epoch: 0,
                session_pub: [0; 32],
            },
        }
    }

    fn session(&self) -> Option<Arc<VoiceSession>> {
        let fp = self.fingerprint();
        if !fp.armed {
            return None;
        }
        let (room_key, epoch) = self.live_room_aead()?;
        let wire_cap = self.wire_cap()?;
        let local_sub = self.auth.lock().ok().and_then(|g| g.local_sub.clone())?;
        // Anything that moved while we were reading means the snapshot is not coherent.
        if self.fingerprint() != fp || epoch != fp.epoch {
            return None;
        }
        Some(Arc::new(VoiceSession {
            fp,
            room_id: self.get_room_id(),
            wire_cap,
            local_sub,
            room_key,
            epoch,
            session_pub: fp.session_pub,
        }))
    }

    fn identity(&self) -> Option<VoiceIdentity> {
        let local_sub = self
            .auth
            .lock()
            .ok()
            .and_then(|g| g.local_sub.clone())
            .filter(|s| valid_sub(s))?;
        Some(VoiceIdentity {
            room_id: self.get_room_id(),
            wire_cap: self.wire_cap()?,
            local_sub,
        })
    }

    fn peer_session(&self, sub: &str) -> Option<PeerSession> {
        SharedState::peer_session(self, sub)
    }

    fn sign_frame(&self, s: &VoiceSession, frame: &mut AudioFrame) -> Result<(), AudioSignError> {
        let slot = self
            .intent_session
            .lock()
            .map_err(|_| AudioSignError::NoSession)?;
        let session = slot.as_ref().ok_or(AudioSignError::NoSession)?;
        session.sign_audio_frame(&s.session_pub, &s.room_id, &s.local_sub, s.epoch, frame)
    }

    fn sign_checkpoint(
        &self,
        s: &VoiceSession,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError> {
        let slot = self
            .intent_session
            .lock()
            .map_err(|_| AudioSignError::NoSession)?;
        let session = slot.as_ref().ok_or(AudioSignError::NoSession)?;
        session.sign_audio_checkpoint(&s.session_pub, &s.room_id, &s.local_sub, s.epoch, ckpt)
    }

    fn control(&self) -> &VoiceControl {
        &self.voice.control
    }

    fn ring(&self) -> &Mutex<VoiceClipRingBuffer> {
        &self.voice.ring
    }

    fn peer_distance_m(&self, sub: &str) -> Option<f32> {
        let peer = SharedState::peer_session(self, sub)?;
        self.distance_to_entity_m(peer.entity_id)
    }
}
