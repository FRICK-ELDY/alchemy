//! [`RxPipeline`] state, session/generation sync, peer stream lifecycle, flush sync, and GC.

use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_audio_core::jitter::JitterConfig;
use alchemy_audio_core::limiter::LimiterConfig;
use alchemy_audio_core::mixer::{Mixer, MixerConfig, PeerFrame};
use alchemy_audio_io::receive::PeerReceiver;
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::wire_crypto::{VerifyingKey, PUBLIC_KEY_LENGTH};

use crate::audio_env::{VoiceEnv, VoiceFingerprint, VoiceSession};

use super::guard::{Bucket, DropReason, ReplayWindow, Retired, RxStats, RxVerdict};

/// Upper bound of simultaneously tracked remote speakers (mixer slots).
pub const MAX_PEERS: usize = 64;
/// Frames per second one peer may submit for verification (normal speech is 50).
const PEER_FRAMES_PER_SEC: u32 = 100;
/// Frames per second the whole room may submit for verification (≈ 20 full-rate speakers).
const ROOM_FRAMES_PER_SEC: u32 = 1_000;
/// Frames per second accepted from peers that have no verified stream yet.
const STRANGER_FRAMES_PER_SEC: u32 = 100;
/// A stream with no accepted frame for this long (and nothing buffered) is released.
const PEER_IDLE_RELEASE: Duration = Duration::from_secs(30);
/// Tombstones kept so a delayed signed duplicate cannot restart a released stream's window.
const MAX_RETIRED: usize = 2 * MAX_PEERS;

pub(super) struct PeerStream {
    pub(super) sub: String,
    pub(super) session_pub: [u8; PUBLIC_KEY_LENGTH],
    pub(super) vk: VerifyingKey,
    pub(super) epoch: u64,
    pub(super) receiver: PeerReceiver,
    pub(super) window: ReplayWindow,
    pub(super) bucket: Bucket,
    /// Latest popped frame for the mixer.
    pub(super) pcm: Vec<f32>,
    /// `false` when the peer is silenced this tick (mixer gets no samples).
    pub(super) audible: bool,
    /// Last flush epoch applied (see `voice_control`).
    pub(super) seen_flush: u64,
    pub(super) last_accept: Instant,
}

/// Tunables (defaults are the production values).
#[derive(Debug, Clone, Copy)]
pub struct RxConfig {
    pub jitter: JitterConfig,
    pub peer_frames_per_sec: u32,
    pub room_frames_per_sec: u32,
    pub stranger_frames_per_sec: u32,
}

impl Default for RxConfig {
    fn default() -> Self {
        Self {
            jitter: JitterConfig {
                capacity_frames: 16,
                target_delay_frames: 3,
                max_conceal_consecutive: 3,
                conceal_window_frames: 50,
                conceal_window_max: 10,
                idle_reset_frames: 50,
                ..JitterConfig::default()
            },
            peer_frames_per_sec: PEER_FRAMES_PER_SEC,
            room_frames_per_sec: ROOM_FRAMES_PER_SEC,
            stranger_frames_per_sec: STRANGER_FRAMES_PER_SEC,
        }
    }
}

/// Receive pipeline: one per room bus, shared by the Zenoh subscriber thread and the voice
/// thread (`Mutex`).
pub struct RxPipeline {
    cfg: RxConfig,
    session: Option<Arc<VoiceSession>>,
    fp: Option<VoiceFingerprint>,
    pub(super) open_buf: Vec<u8>,
    pub(super) streams: Vec<Option<PeerStream>>,
    pub(super) retired: Vec<Retired>,
    pub(super) room_bucket: Bucket,
    pub(super) stranger_bucket: Bucket,
    pub(super) mixer: Mixer,
    pub(super) frames_buf: Vec<PeerFrame<'static>>,
    /// Set whenever queued audio was invalidated (flush / stream release): the voice thread must
    /// also retract what it already mixed into the device queue ([`Self::take_playback_flush`]).
    pub(super) playback_flush: bool,
    pub(super) stats: RxStats,
}

impl RxPipeline {
    pub fn new(cfg: RxConfig) -> Self {
        let now = Instant::now();
        Self {
            cfg,
            session: None,
            fp: None,
            open_buf: Vec::with_capacity(alchemy_protocol::decode_limits::MAX_AUDIO_FRAME_BYTES),
            streams: Vec::with_capacity(MAX_PEERS),
            retired: Vec::with_capacity(MAX_RETIRED),
            room_bucket: Bucket::new(cfg.room_frames_per_sec, now),
            stranger_bucket: Bucket::new(cfg.stranger_frames_per_sec, now),
            mixer: Mixer::new(
                MixerConfig {
                    frame_len: FRAME_SAMPLES,
                    max_peers: MAX_PEERS,
                },
                LimiterConfig::default(),
            ),
            frames_buf: Vec::with_capacity(MAX_PEERS),
            playback_flush: false,
            stats: RxStats::default(),
        }
    }

    /// Counters since the last call.
    pub fn take_stats(&mut self) -> RxStats {
        std::mem::take(&mut self.stats)
    }

    /// Number of verified peer streams currently held.
    #[cfg(any(test, feature = "test-support"))]
    pub fn stream_count(&self) -> usize {
        self.streams.iter().flatten().count()
    }

    /// Re-evaluate the armed state. A changed fingerprint drops **every** stream (audio, decoder,
    /// replay window) before anything of the new generation is accepted; the session is only
    /// recorded once it could be built coherently.
    pub(super) fn sync(&mut self, env: &dyn VoiceEnv) -> Option<Arc<VoiceSession>> {
        let fp = env.fingerprint();
        if self.fp != Some(fp) {
            self.release_all();
            self.session = None;
            self.fp = None;
            if fp.armed {
                // A snapshot built under a different fingerprint (something moved while it was
                // read) is not used; the next sample retries.
                if let Some(s) = env.session().filter(|s| s.fp == fp) {
                    // Voice only opens the live epoch: tombstones of other epochs can never match.
                    self.retired.retain(|r| r.epoch == s.epoch);
                    self.session = Some(s);
                    self.fp = Some(fp);
                }
            } else {
                self.fp = Some(fp);
            }
        }
        self.session.clone()
    }

    /// `true` once after queued audio was invalidated; the voice thread then retracts the mixed
    /// audio already waiting for the device (`VoiceIo::silence_playback`).
    pub fn take_playback_flush(&mut self) -> bool {
        std::mem::take(&mut self.playback_flush)
    }

    /// Apply the current fingerprint without ingesting (voice thread tick).
    pub fn refresh(&mut self, env: &dyn VoiceEnv) {
        let _ = self.sync(env);
    }

    fn release_all(&mut self) {
        for slot in 0..self.streams.len() {
            self.release(slot);
        }
        self.open_buf.clear();
    }

    /// Free `slot`, leaving a tombstone so a delayed signed duplicate stays rejected.
    pub(super) fn release(&mut self, slot: usize) {
        let Some(st) = self.streams.get_mut(slot).and_then(Option::take) else {
            return;
        };
        self.mixer.reset_slot(slot);
        self.playback_flush = true;
        if let Some(hi) = st.window.hi {
            // One tombstone per stream identity (the high-water mark only ever moves forward), so
            // churn of the same peer cannot push other peers' tombstones out.
            if let Some(r) = self
                .retired
                .iter_mut()
                .find(|r| r.sub == st.sub && r.session_pub == st.session_pub && r.epoch == st.epoch)
            {
                r.hi = r.hi.max(hi);
                return;
            }
            if self.retired.len() >= MAX_RETIRED {
                // `gc` already drops tombstones of peers that left Presence; this only fires in a
                // burst of releases between two `gc` passes.
                self.retired.remove(0);
            }
            self.retired.push(Retired {
                sub: st.sub,
                session_pub: st.session_pub,
                epoch: st.epoch,
                hi,
            });
        }
    }

    pub(super) fn find(&self, sub: &str) -> Option<usize> {
        self.streams
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.sub == sub))
    }

    /// Apply a pending flush epoch to `sub`'s stream (mute / re-mute drops queued audio).
    pub(super) fn sync_flush(&mut self, sub: &str, flush_epoch: u64) {
        let Some(slot) = self.find(sub) else {
            return;
        };
        let failed = match self.streams[slot].as_mut() {
            Some(st) if st.seen_flush != flush_epoch => {
                st.seen_flush = flush_epoch;
                st.window.close();
                self.playback_flush = true;
                st.receiver.flush().is_err()
            }
            _ => false,
        };
        if failed {
            // Cannot prove the decoder history is gone: fail closed.
            self.release(slot);
        }
    }

    pub(super) fn drop_sample(&mut self, reason: DropReason) -> RxVerdict {
        self.stats.dropped[reason.index()] += 1;
        RxVerdict::Dropped(reason)
    }

    pub(super) fn create_stream(
        &mut self,
        env: &dyn VoiceEnv,
        sub: &str,
        session_pub: [u8; PUBLIC_KEY_LENGTH],
        vk: VerifyingKey,
        epoch: u64,
        now: Instant,
    ) -> Option<usize> {
        let slot = match self.streams.iter().position(Option::is_none) {
            Some(i) => i,
            None if self.streams.len() < MAX_PEERS => {
                self.streams.push(None);
                self.streams.len() - 1
            }
            None => return None,
        };
        let receiver = PeerReceiver::new(self.cfg.jitter).ok()?;
        let window = match self
            .retired
            .iter()
            .position(|r| r.sub == sub && r.session_pub == session_pub && r.epoch == epoch)
        {
            Some(i) => ReplayWindow::seen_through(self.retired.remove(i).hi),
            None => ReplayWindow::new(),
        };
        self.mixer.reset_slot(slot);
        self.streams[slot] = Some(PeerStream {
            sub: sub.to_owned(),
            session_pub,
            vk,
            epoch,
            receiver,
            window,
            bucket: Bucket::new(self.cfg.peer_frames_per_sec, now),
            pcm: vec![0.0; FRAME_SAMPLES],
            audible: false,
            seen_flush: env.control().peer_audibility(sub).flush_epoch,
            last_accept: now,
        });
        Some(slot)
    }

    /// Release streams whose peer left Presence, changed key, or went idle. Call about once a
    /// second.
    pub fn gc(&mut self, env: &dyn VoiceEnv, now: Instant) {
        for slot in 0..self.streams.len() {
            let stale = match self.streams[slot].as_ref() {
                Some(st) => {
                    let presence_ok = env
                        .peer_session(&st.sub)
                        .is_some_and(|p| p.session_pub == st.session_pub);
                    let idle = now.saturating_duration_since(st.last_accept) > PEER_IDLE_RELEASE
                        && st.receiver.buffered_frames() == 0;
                    !presence_ok || idle
                }
                None => false,
            };
            if stale {
                self.release(slot);
            }
        }
        // Tombstones of peers that left (or changed key) are the first to go, and only under
        // pressure: while there is room they keep rejecting delayed duplicates, even across a
        // short Presence flap.
        if self.retired.len() > MAX_RETIRED / 2 {
            self.retired.retain(|r| {
                env.peer_session(&r.sub)
                    .is_some_and(|p| p.session_pub == r.session_pub)
            });
        }
    }
}
