//! [`VoiceEnv`] for the GUI client's [`SharedState`] (x0151; trait in `alchemy-voice-bus`).
//!
//! Guarantees: the implementor's contract of `alchemy_voice_bus::audio_env`, concretely — armed =
//! joined, live Room key, no pending epoch switch, no KeyStale, Intent session installed with no
//! host-generation rotation in flight, and a Presence accepted for the generation the Manifest
//! names. Voice uses the live key only: `pending_room_aead` is never handed to the bus. Every
//! input is read from `SharedState` without allocating in [`VoiceEnv::fingerprint`].
//!
//! Non-guarantees: that the host actually rotated (detection is local); see also
//! `alchemy_voice_bus::audio_env`.

use std::sync::{Arc, Mutex};

use alchemy_protocol::validate_audio_sender_sub;
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_bus::audio_env::{
    AudioSignError, VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession,
};
use alchemy_voice_bus::peer_presence::PeerSession;
use alchemy_voice_bus::voice_control::VoiceControl;
use alchemy_voice_clip::VoiceClipRingBuffer;

use crate::scene::SharedState;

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
        self.distance_to_peer_m(sub)
    }
}
