//! Receive gate: Fast Discard, budget checks, AEAD open, Ed25519 verify, replay window, and
//! jitter/ring hand-off.

use std::borrow::Cow;
use std::time::Instant;

use alchemy_audio_core::jitter::PushOutcome;
use alchemy_audio_io::receive::ReceiveError;
use alchemy_protocol::audio_sender_sub_from_key;
use alchemy_protocol::audio_wire::{
    open_audio_envelope_into, parse_session_pub, verify_audio_checkpoint,
    verify_audio_frame_view_with, AudioEnvelopeKind, AudioFrameView, AudioStreamCtx,
};
use alchemy_protocol::decode_limits::{
    decode_audio_checkpoint_checked, decode_audio_frame_view_checked,
};
use alchemy_protocol::wire_aead::{max_aead_envelope_bytes, AeadKind};
use alchemy_protocol::wire_crypto::{VerifyingKey, PUBLIC_KEY_LENGTH};

use crate::audio_env::{VoiceEnv, VoiceSession};

use super::guard::{DropReason, RxVerdict};
use super::pipeline::RxPipeline;
use super::ring_slot::RingSlot;

impl RxPipeline {
    /// Run one received sample through the gate. `envelope` is the raw Zenoh payload.
    /// A frame / checkpoint that reached playback is staged in `slot` for the report ring; the
    /// caller pushes it **after releasing the pipeline lock** ([`RingSlot::push`]).
    #[cfg(any(test, feature = "test-support"))]
    pub fn ingest(
        &mut self,
        env: &dyn VoiceEnv,
        key_expr: &str,
        envelope: &[u8],
        now: Instant,
        slot: &mut RingSlot,
    ) -> RxVerdict {
        self.ingest_lazy(
            env,
            key_expr,
            envelope.len(),
            || Cow::Borrowed(envelope),
            now,
            slot,
        )
    }

    /// [`Self::ingest`] where the payload is materialised by `fetch` only after the cheap gates
    /// (key shape, Fast Discard, Presence, budgets, length ceiling) passed — a silenced or
    /// over-budget sender never makes us copy its bytes (`ZBytes::to_bytes` may allocate).
    pub fn ingest_lazy<'p>(
        &mut self,
        env: &dyn VoiceEnv,
        key_expr: &str,
        payload_len: usize,
        fetch: impl FnOnce() -> Cow<'p, [u8]>,
        now: Instant,
        slot: &mut RingSlot,
    ) -> RxVerdict {
        slot.begin(env.control().lifecycle());
        let Some(s) = self.sync(env) else {
            return self.drop_sample(DropReason::NotArmed);
        };
        let Some(sub) = audio_sender_sub_from_key(&s.room_id, &s.wire_cap, key_expr) else {
            return self.drop_sample(DropReason::BadKey);
        };
        if sub == s.local_sub {
            return self.drop_sample(DropReason::OwnEcho);
        }

        // 2. Fast Discard: nothing below runs for a silenced sub.
        let control = env.control();
        let audibility = control.peer_audibility(sub);
        self.sync_flush(sub, audibility.flush_epoch);
        if audibility.silenced {
            return self.drop_sample(DropReason::Silenced);
        }

        // 3. Known peer, length ceiling and budgets (all before copying or cryptography).
        let Some(peer) = env.peer_session(sub) else {
            return self.drop_sample(DropReason::UnknownPeer);
        };
        if payload_len > max_aead_envelope_bytes(AeadKind::Audio) {
            return self.drop_sample(DropReason::TooLarge);
        }
        if !self.room_bucket.try_take(now) {
            return self.drop_sample(DropReason::BudgetRoom);
        }
        let known = self.find(sub);
        let within_budget = match known.and_then(|i| self.streams[i].as_mut()) {
            Some(st) => st.bucket.try_take(now),
            None => self.stranger_bucket.try_take(now),
        };
        if !within_budget {
            return self.drop_sample(DropReason::BudgetPeer);
        }

        // 4. Audio-only AEAD, live key only. `open_buf` is moved out so the decoded view can
        // borrow it while per-peer state is mutated.
        let payload = fetch();
        let wire_bytes = payload.len() as u64;
        let mut buf = std::mem::take(&mut self.open_buf);
        let verdict = match open_audio_envelope_into(
            &s.room_key[..],
            s.epoch,
            None,
            &s.room_id,
            &payload,
            &mut buf,
        ) {
            Err(_) => self.drop_sample(DropReason::Aead),
            // Anything that moved while we decrypted (key switch, rotation in flight, host
            // generation, session key) invalidates this sample.
            Ok(_) if env.fingerprint() != s.fp => self.drop_sample(DropReason::Generation),
            Ok((kind, epoch)) => {
                self.stats.bytes_opened += wire_bytes;
                match kind {
                    AudioEnvelopeKind::Frame => {
                        self.on_frame(env, &s, sub, &peer.session_pub, epoch, &buf, now, slot)
                    }
                    AudioEnvelopeKind::Checkpoint => {
                        self.on_checkpoint(env, &s, sub, &peer.session_pub, epoch, &buf, now, slot)
                    }
                }
            }
        };
        buf.clear();
        self.open_buf = buf;
        verdict
    }

    /// Time an Ed25519 verify and fold the cost into [`super::RxStats`] (x0154 Phase 2c).
    /// `Instant::now` stays on the default path: its cost is negligible next to the verify itself,
    /// and the Compose load probe must observe CPU without a separate feature build.
    fn verify_frame_view(
        &mut self,
        vk: &VerifyingKey,
        ctx: &AudioStreamCtx<'_>,
        view: &AudioFrameView<'_>,
    ) -> bool {
        let started = Instant::now();
        let ok = verify_audio_frame_view_with(vk, ctx, view).is_ok();
        self.stats.verify_ns += started.elapsed().as_nanos() as u64;
        self.stats.verify_count = self.stats.verify_count.saturating_add(1);
        ok
    }

    #[allow(clippy::too_many_arguments)]
    fn on_frame(
        &mut self,
        env: &dyn VoiceEnv,
        s: &VoiceSession,
        sub: &str,
        session_pub: &[u8; PUBLIC_KEY_LENGTH],
        epoch: u64,
        plain: &[u8],
        now: Instant,
        slot_out: &mut RingSlot,
    ) -> RxVerdict {
        // 5. decode limits (borrowed view; nothing allocated).
        let Ok(view) = decode_audio_frame_view_checked(plain) else {
            return self.drop_sample(DropReason::Decode);
        };
        let ctx = AudioStreamCtx {
            room_id: &s.room_id,
            sender_sub: sub,
            session_pub,
            epoch,
        };

        // 6. Ed25519 against Presence's `session_pub` for the key-segment sub.
        let existing = self.find(sub).filter(|&i| {
            self.streams[i]
                .as_ref()
                .is_some_and(|st| st.session_pub == *session_pub && st.epoch == epoch)
        });
        let slot = match existing {
            Some(slot) => {
                // Copy `vk` so the timed verify does not hold a borrow across `&mut self`.
                let verified = {
                    let Some(st) = self.streams[slot].as_ref() else {
                        return self.drop_sample(DropReason::Codec);
                    };
                    let vk = st.vk;
                    self.verify_frame_view(&vk, &ctx, &view)
                };
                if !verified {
                    return self.drop_sample(DropReason::BadSig);
                }
                slot
            }
            None => {
                let Ok(vk) = parse_session_pub(session_pub) else {
                    return self.drop_sample(DropReason::BadPeerKey);
                };
                if !self.verify_frame_view(&vk, &ctx, &view) {
                    return self.drop_sample(DropReason::BadSig);
                }
                // A verified frame the retired stream already covered is a replay: refuse it
                // before it can cost a decoder + jitter buffer and a `MAX_PEERS` slot.
                if self.retired.iter().any(|r| {
                    r.sub == sub
                        && r.session_pub == *session_pub
                        && r.epoch == epoch
                        && view.seq <= r.hi
                }) {
                    return self.drop_sample(DropReason::Replay);
                }
                // Verified: only now may per-peer state exist.
                if let Some(old) = self.find(sub) {
                    self.release(old);
                }
                match self.create_stream(env, sub, *session_pub, vk, epoch, now) {
                    Some(slot) => slot,
                    None => return self.drop_sample(DropReason::PeerCap),
                }
            }
        };

        // 7. replay window — updated only after the signature verified.
        let admitted = self.streams[slot]
            .as_mut()
            .is_some_and(|st| st.window.admit(view.seq));
        if !admitted {
            return self.drop_sample(DropReason::Replay);
        }

        // 8. audibility on the verified sub, then decode + jitter. A flush failure releases the
        // stream (fail closed), which the lookup below reports as a codec drop.
        let again = env.control().peer_audibility(sub);
        self.sync_flush(sub, again.flush_epoch);
        if again.silenced {
            return self.drop_sample(DropReason::SilencedLate);
        }
        let Some(st) = self.streams[slot].as_mut() else {
            return self.drop_sample(DropReason::Codec);
        };
        match st
            .receiver
            .on_packet(view.capture_tick, view.seq, view.payload)
        {
            Ok(outcome) if outcome.main == PushOutcome::Accepted => {
                st.last_accept = now;
                self.stats.played += 1;
                // Only audio that actually entered playback is report evidence (x014f).
                slot_out.flush_epoch = again.flush_epoch;
                slot_out.stage_frame(s, &ctx, &view, now);
                env.on_frame_played(view.timestamp_ms);
                RxVerdict::Played
            }
            Ok(_) => self.drop_sample(DropReason::NotPlayable),
            Err(ReceiveError::OutOfOrder) => self.drop_sample(DropReason::OutOfOrder),
            Err(_) => self.drop_sample(DropReason::Codec),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_checkpoint(
        &mut self,
        env: &dyn VoiceEnv,
        s: &VoiceSession,
        sub: &str,
        session_pub: &[u8; PUBLIC_KEY_LENGTH],
        epoch: u64,
        plain: &[u8],
        now: Instant,
        slot_out: &mut RingSlot,
    ) -> RxVerdict {
        // Checkpoints only extend a stream that frames already verified.
        let live = self.find(sub).is_some_and(|i| {
            self.streams[i]
                .as_ref()
                .is_some_and(|st| st.session_pub == *session_pub && st.epoch == epoch)
        });
        if !live {
            return self.drop_sample(DropReason::NoStream);
        }
        let Ok(ckpt) = decode_audio_checkpoint_checked(plain) else {
            return self.drop_sample(DropReason::Decode);
        };
        let ctx = AudioStreamCtx {
            room_id: &s.room_id,
            sender_sub: sub,
            session_pub,
            epoch,
        };
        let started = Instant::now();
        let ckpt_ok = verify_audio_checkpoint(&ctx, &ckpt).is_ok();
        self.stats.verify_ns += started.elapsed().as_nanos() as u64;
        self.stats.verify_count = self.stats.verify_count.saturating_add(1);
        if !ckpt_ok {
            return self.drop_sample(DropReason::BadSig);
        }
        let again = env.control().peer_audibility(sub);
        self.sync_flush(sub, again.flush_epoch);
        if again.silenced {
            return self.drop_sample(DropReason::SilencedLate);
        }
        // A flush failure above released the stream: no evidence for a stream we dropped.
        if self.find(sub).is_none() {
            return self.drop_sample(DropReason::NoStream);
        }
        slot_out.flush_epoch = again.flush_epoch;
        slot_out.stage_checkpoint(s, &ctx, ckpt, now);
        self.stats.checkpoints += 1;
        RxVerdict::Checkpoint
    }
}
