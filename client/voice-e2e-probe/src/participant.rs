//! Probe participant identity (mTLS PEMs + Room Token), [`ProbeEnv`] (`VoiceEnv` with gate
//! counters), and signed/sealed audio burst helpers.

use std::collections::HashMap;
use std::env;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_protocol::audio_wire::sign_audio_frame;
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use alchemy_protocol::wire_crypto::{generate_signing_key, SigningKey, PUBLIC_KEY_LENGTH};
use alchemy_protocol::{audio_key, AudioCheckpoint, AudioCodec, AudioFrame, Message};
use alchemy_voice_bus::audio_env::{
    AudioSignError, VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession,
};
use alchemy_voice_bus::peer_presence::PeerSession;
use alchemy_voice_bus::test_support::{speech, TestRuntime};
use alchemy_voice_bus::voice_control::VoiceControl;
use alchemy_voice_bus::{DropReason, RxStats};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};
use anyhow::{anyhow, bail, Context, Result};
use zenoh::Wait;

use crate::http::{client_time_ms, fetch_room_token_with_role, login, unique_suffix, Config};

/// One Opus frame.
pub(crate) const TICK: Duration = Duration::from_millis(20);
/// Frames of injected traffic per negative case (~1 s at the speaking rate).
pub(crate) const BURST_FRAMES: u64 = 50;
/// A negative case counts as observed once this many of its frames hit the expected gate.
pub(crate) const MIN_GATE_HITS: u64 = 10;

/// Temp PEM files for one participant's world-issued client cert. Only files this probe created
/// exist as a `TempPems`, so drop never removes a file someone else owns.
struct TempPems {
    cert: PathBuf,
    key: PathBuf,
}

impl TempPems {
    fn write(label: &str, cert_pem: &str, key_pem: &str) -> Result<Self> {
        let stem = format!("alchemy-voice-e2e-{label}-{}", unique_suffix());
        let cert = env::temp_dir().join(format!("{stem}.cert.pem"));
        let key = env::temp_dir().join(format!("{stem}.key.pem"));
        write_new(&cert, cert_pem, 0o644).context("write cert pem")?;
        if let Err(err) = write_new(&key, key_pem, 0o600) {
            let _ = std::fs::remove_file(&cert);
            return Err(err).context("write key pem");
        }
        Ok(Self { cert, key })
    }
}

/// Create `path` exclusively (never follows or reuses an existing file) with `mode` on unix
/// from the first byte, then write `contents`. On a failed write the half-written file is removed;
/// on a failed create nothing is touched.
fn write_new(path: &Path, contents: &str, mode: u32) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = opts.open(path)?;
    let written = file.write_all(contents.as_bytes());
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

impl Drop for TempPems {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.cert);
        let _ = std::fs::remove_file(&self.key);
    }
}

/// Gate counters accumulated from [`VoiceEnv::on_rx_stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counters {
    pub(crate) played: u64,
    pub(crate) bad_sig: u64,
    /// `DropReason::Silenced`: Fast Discard, before AEAD.
    pub(crate) fast_discard: u64,
    /// `DropReason::SilencedLate`: the post-verification re-check.
    pub(crate) silenced_late: u64,
    pub(crate) aead: u64,
    pub(crate) not_armed: u64,
}

/// [`VoiceEnv`] of one probe participant: peers are the other participants' issued session keys.
/// Room AEAD / epoch / armed bit are mutable so Phase 2b can script a key rotation.
pub(crate) struct ProbeEnv {
    sub: String,
    signer: SigningKey,
    room_id: Arc<str>,
    wire_cap: Arc<str>,
    room_key: Mutex<Arc<[u8; ROOM_KEY_LEN]>>,
    epoch: AtomicU64,
    armed: AtomicBool,
    generation: AtomicU64,
    peers: Mutex<HashMap<String, PeerSession>>,
    pub(crate) voice: TestRuntime,
    counters: Mutex<Counters>,
}

impl ProbeEnv {
    pub(crate) fn new(p: &Participant) -> Result<Arc<Self>> {
        let mut ring = VoiceClipRingBuffer::new(VoiceClipConfig::default());
        ring.set_room(&p.room_id)
            .map_err(|e| anyhow!("ring set_room: {e}"))?;
        Ok(Arc::new(Self {
            sub: p.sub.clone(),
            signer: p.signer.clone(),
            room_id: Arc::from(p.room_id.as_str()),
            wire_cap: Arc::from(p.wire_cap.as_str()),
            room_key: Mutex::new(Arc::new(p.room_key)),
            epoch: AtomicU64::new(p.epoch),
            armed: AtomicBool::new(true),
            generation: AtomicU64::new(1),
            peers: Mutex::new(HashMap::new()),
            voice: TestRuntime::with_ring(ring),
            counters: Mutex::new(Counters::default()),
        }))
    }

    pub(crate) fn add_peer(&self, p: &Participant) {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).insert(
            p.sub.clone(),
            PeerSession {
                entity_id: 0,
                session_pub: p.session_pub(),
            },
        );
    }

    pub(crate) fn counters(&self) -> Counters {
        *self.counters.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn ring_frames(&self) -> usize {
        self.voice
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frame_count()
    }

    /// Highest `seq` the report ring holds for `sender_sub` (`None` = nothing of that sender).
    /// Per stream, so a 60 s prune of older frames cannot hide a new entry.
    pub(crate) fn ring_max_seq(&self, sender_sub: &str) -> Option<u64> {
        let clip = self
            .voice
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extract(sender_sub, false, Instant::now())?;
        clip.streams
            .iter()
            .filter(|s| s.sender_sub == sender_sub)
            .flat_map(|s| s.frames.iter().map(|f| f.seq))
            .max()
    }

    pub(crate) fn set_armed(&self, armed: bool) {
        self.armed.store(armed, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn commit_room_key(&self, key: [u8; ROOM_KEY_LEN], epoch: u64) {
        *self.room_key.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(key);
        self.epoch.store(epoch, Ordering::Release);
        self.armed.store(true, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn room_key(&self) -> Arc<[u8; ROOM_KEY_LEN]> {
        Arc::clone(&self.room_key.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }
}

impl VoiceEnv for ProbeEnv {
    fn fingerprint(&self) -> VoiceFingerprint {
        let gen = self.generation.load(Ordering::Acquire);
        VoiceFingerprint {
            armed: self.armed.load(Ordering::Acquire),
            generation: gen,
            host_generation: gen,
            epoch: self.epoch(),
            session_pub: self.signer.verifying_key().to_bytes(),
        }
    }

    fn session(&self) -> Option<Arc<VoiceSession>> {
        let fp = self.fingerprint();
        if !fp.armed {
            return None;
        }
        Some(Arc::new(VoiceSession {
            fp,
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
            room_key: self.room_key(),
            epoch: self.epoch(),
            session_pub: self.signer.verifying_key().to_bytes(),
        }))
    }

    fn identity(&self) -> Option<VoiceIdentity> {
        Some(VoiceIdentity {
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
        })
    }

    fn peer_session(&self, sub: &str) -> Option<PeerSession> {
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sub)
            .copied()
    }

    fn sign_frame(&self, s: &VoiceSession, frame: &mut AudioFrame) -> Result<(), AudioSignError> {
        sign_audio_frame(&self.signer, &s.room_id, &s.local_sub, s.epoch, frame)
            .map_err(AudioSignError::Wire)
    }

    fn sign_checkpoint(
        &self,
        s: &VoiceSession,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError> {
        alchemy_protocol::audio_wire::sign_audio_checkpoint(
            &self.signer,
            &s.room_id,
            &s.local_sub,
            s.epoch,
            ckpt,
        )
        .map_err(AudioSignError::Wire)
    }

    fn control(&self) -> &VoiceControl {
        &self.voice.control
    }

    fn ring(&self) -> &Mutex<VoiceClipRingBuffer> {
        &self.voice.ring
    }

    fn peer_distance_m(&self, _sub: &str) -> Option<f32> {
        // Conversation distance, outside the personal-space shield (positions are not under test).
        Some(1.0)
    }

    fn on_rx_stats(&self, stats: &RxStats) {
        let mut c = self.counters.lock().unwrap_or_else(|e| e.into_inner());
        c.played += stats.played;
        c.bad_sig += stats.dropped(DropReason::BadSig);
        c.fast_discard += stats.dropped(DropReason::Silenced);
        c.silenced_late += stats.dropped(DropReason::SilencedLate);
        c.aead += stats.dropped(DropReason::Aead);
        c.not_armed += stats.dropped(DropReason::NotArmed);
    }
}

/// One logged-in user holding a guest Room Token (+ world-issued mTLS identity when `pems`).
pub(crate) struct Participant {
    pub(crate) name: String,
    pub(crate) access: String,
    pub(crate) sub: String,
    pub(crate) signer: SigningKey,
    pub(crate) room_id: String,
    pub(crate) wire_cap: String,
    pub(crate) room_key: [u8; ROOM_KEY_LEN],
    pub(crate) epoch: u64,
    pub(crate) token: String,
    pub(crate) allow_p2p: bool,
    pems: Option<TempPems>,
}

impl Participant {
    pub(crate) fn join(cfg: &Config, name: &str, with_mtls: bool) -> Result<Self> {
        Self::join_with_role(cfg, name, "guest", with_mtls)
    }

    pub(crate) fn join_as_host(cfg: &Config, name: &str) -> Result<Self> {
        Self::join_with_role(cfg, name, "host", true)
    }

    fn join_with_role(cfg: &Config, name: &str, role: &str, with_mtls: bool) -> Result<Self> {
        let access = login(&cfg.auth_url, name, &cfg.password)?;
        let signer = generate_signing_key();
        let eph = if with_mtls {
            Some(zenoh_connect::EphemeralMtlsIdentity::generate().context("CSR")?)
        } else {
            None
        };
        let resp = fetch_room_token_with_role(
            &cfg.world_url,
            &cfg.room_id,
            &access,
            role,
            &signer.verifying_key().to_bytes(),
            eph.as_ref().map(|e| e.csr_pem.as_str()),
        )
        .with_context(|| format!("{name}: room token ({role})"))?;
        let wire_cap = zenoh_connect::require_wire_cap(Some(resp.wire_cap.as_str()))
            .with_context(|| format!("{name}: wire_cap"))?;
        let room_key = wire_aead::decode_room_key_b64(&resp.room_key)
            .map_err(|e| anyhow!("{name}: room_key: {e}"))?;
        let pems = match (&eph, &resp.mtls) {
            (Some(eph), Some(mtls)) => Some(TempPems::write(
                name,
                &mtls.client_cert_pem,
                eph.private_key_pem(),
            )?),
            (Some(_), None) => bail!("{name}: token without mtls (is world MTLS_CA configured?)"),
            _ => None,
        };
        Ok(Self {
            name: name.to_owned(),
            access,
            sub: resp.sub,
            signer,
            room_id: cfg.room_id.clone(),
            wire_cap,
            room_key,
            epoch: resp.room_key_epoch,
            token: resp.token,
            allow_p2p: resp.allow_p2p,
            pems,
        })
    }

    pub(crate) fn session_pub(&self) -> [u8; PUBLIC_KEY_LENGTH] {
        self.signer.verifying_key().to_bytes()
    }

    pub(crate) fn open_zenoh(&self, endpoint: &str) -> Result<zenoh::Session> {
        let pems = self
            .pems
            .as_ref()
            .context("participant without mTLS identity")?;
        zenoh_connect::open_client_mtls(
            endpoint,
            pems.cert.to_str().context("cert path utf8")?,
            pems.key.to_str().context("key path utf8")?,
        )
        .with_context(|| format!("{}: open mTLS session", self.name))
    }

    /// Sealed envelope of a frame on `key_sub`'s stream, signed with **this** participant's key.
    fn envelope_with(
        &self,
        key_sub: &str,
        seq: u64,
        payload: &[u8],
        room_key: &[u8; ROOM_KEY_LEN],
        epoch: u64,
    ) -> Result<Vec<u8>> {
        let mut frame = AudioFrame {
            seq,
            capture_tick: seq,
            timestamp_ms: client_time_ms(),
            codec: AudioCodec::Opus as i32,
            payload: payload.to_vec(),
            sig: Vec::new(),
        };
        sign_audio_frame(&self.signer, &self.room_id, key_sub, epoch, &mut frame)
            .map_err(|e| anyhow!("sign frame: {e:?}"))?;
        wire_aead::seal(
            room_key,
            &self.room_id,
            epoch,
            AeadKind::Audio,
            &frame.encode_to_vec(),
        )
        .map_err(|e| anyhow!("seal frame: {e}"))
    }

    /// Put `n` frames at speaking rate on `…/audio/{key_sub}` (signed by this participant).
    pub(crate) fn burst(
        &self,
        session: &zenoh::Session,
        key_sub: &str,
        first_seq: u64,
        n: u64,
        packets: &[Vec<u8>],
    ) -> Result<()> {
        self.burst_sealed(
            session,
            key_sub,
            first_seq,
            n,
            packets,
            SealKey {
                room_key: &self.room_key,
                epoch: self.epoch,
            },
        )
    }

    pub(crate) fn burst_sealed(
        &self,
        session: &zenoh::Session,
        key_sub: &str,
        first_seq: u64,
        n: u64,
        packets: &[Vec<u8>],
        seal: SealKey<'_>,
    ) -> Result<()> {
        let key = audio_key(&self.room_id, &self.wire_cap, key_sub);
        for i in 0..n {
            let seq = first_seq + i;
            let env = self.envelope_with(
                key_sub,
                seq,
                &packets[seq as usize % packets.len()],
                seal.room_key,
                seal.epoch,
            )?;
            session
                .put(key.as_str(), env)
                .wait()
                .map_err(|e| anyhow!("{}: put audio: {e}", self.name))?;
            thread::sleep(TICK);
        }
        Ok(())
    }
}

/// Room AEAD material for a sealed burst (keeps `burst_sealed` under clippy's arg limit).
pub(crate) struct SealKey<'a> {
    pub(crate) room_key: &'a [u8; ROOM_KEY_LEN],
    pub(crate) epoch: u64,
}

pub(crate) fn feed_mic(dev: &Mutex<NullAudioBackend>, start: &mut usize, n: usize) {
    for _ in 0..n {
        dev.lock()
            .unwrap_or_else(|e| e.into_inner())
            .feed_capture(&speech(*start));
        *start += 1;
        thread::sleep(TICK);
    }
}
