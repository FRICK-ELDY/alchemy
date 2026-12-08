//! x0154 Phase 2a + 2b: Compose WAN voice E2E probe — no GUI, real mTLS zenohd + world + auth.
//!
//! Guarantees (asserted against the running stack; exit code ≠ 0 on any miss):
//! 1. **Hear**: alice's mic → `alchemy-voice-bus` send path → Relay → bob's receive gate → bob's
//!    report ring and speaker (headless device that claims hardware so the transmit gate opens).
//! 2. **Spoof**: carol (holding the room key) puts frames on alice's key signed with her own
//!    session key; bob's gate counts `BadSig`, nothing of it reaches bob's playback or ring.
//! 3. **Minor / audit**: minnie's access token carries `age_tier == "minor"` (alice's `"adult"`;
//!    the claim world derives the age tier from, read unverified) and world's Room Token issuance
//!    response for her says `allow_p2p == false` (a response field, not a signed claim; every
//!    issuance says so); the issuance attribution
//!    `(sub, room, session_pub, epoch, jti)` is written to `VOICE_E2E_AUDIT_FILE` so the smoke
//!    script can check `connection_audit_logs` in world.
//! 4. **Report**: bob cuts alice's clip from his ring and reports it (201 + `has_clip`); the same
//!    clip with one flipped payload byte (`invalid_signature`) and one claiming an unissued
//!    session key (`attribution_mismatch`) are refused (422).
//! 5. **Mute**: after bob mutes carol, carol's genuine frames are dropped by Fast Discard
//!    (`Silenced`) and her frames on alice's key by `BadSig`; neither reaches playback or ring.
//! 6. **Key epoch** (2b): owner rotates the room AEAD key; while unarmed nothing is sent/played;
//!    after the new epoch is armed, frames sealed with the old key are `Aead`-dropped and new-key
//!    frames are accepted.
//! 7. **Relay disconnect** (2b): while alice is live, `zenohd` is stopped then started again.
//!    `peers_zid` stays empty (no P2P fallback). A live put failure mutes alice; after reconnect
//!    she stays muted (no auto resume) until an explicit unmute + transmit approval.
//! 8. **ToS re-prompt** (2b): after auth/world publish version B, stale accept of A yields 409+B,
//!    Room Token issue with the old JWT is 403 `tos_reconsent_required`, a clip-less voice report
//!    with the old JWT still succeeds, and accepting B re-issues a JWT that can mint tokens again.
//!
//! Non-guarantees: Presence / host-server (peer session keys come from the issuance the probe
//! performed itself — Presence delivery is a non-guarantee of the voice bus), real devices,
//! playback *content* (only that audio reached the device), Desktop/XR ToS UI widgets
//! (HTTP + server gates only here). Latency / loss under WAN conditions is Phase 2c
//! (`VOICE_E2E_MODE=load`).
//!
//! Configuration (environment): `AUTH_URL`, `WORLD_URL`, `ZENOH_CONNECT` (`tls/…`),
//! `ZENOH_TLS_ROOT_CA` (required by `zenoh-connect` for TLS), `VOICE_ROOM_ID` (default `wanv`),
//! `AUTH_PASSWORD`, `VOICE_E2E_AUDIT_FILE`, `E2E_TIMEOUT_SECS`, `RUST_LOG`,
//! `COMPOSE_FILE` + `COMPOSE_WAN` (required for scenarios 7–8; set by the WAN smoke script),
//! `VOICE_E2E_MODE=load` (Phase 2c load / latency; default = functional 2a+2b).

#![forbid(unsafe_code)]

mod load;

use std::collections::HashMap;
use std::env;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_protocol::audio_wire::sign_audio_frame;
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use alchemy_protocol::wire_crypto::{generate_signing_key, SigningKey, PUBLIC_KEY_LENGTH};
use alchemy_protocol::{
    audio_key, validate_room_id, AudioCheckpoint, AudioCodec, AudioFrame, Message, VoiceReportClip,
};
use alchemy_voice_bus::audio::spawn_audio_bus_with;
use alchemy_voice_bus::audio_env::{
    AudioSignError, VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession,
};
use alchemy_voice_bus::peer_presence::PeerSession;
use alchemy_voice_bus::test_support::{opus_packets, shared_device_factory, speech, TestRuntime};
use alchemy_voice_bus::voice_control::{SilenceReason, VoiceControl};
use alchemy_voice_bus::GATE_LOG_INTERVAL;
use alchemy_voice_bus::{DropReason, RxStats};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::Deserialize;
use zenoh::Wait;

const DEFAULT_AUTH_URL: &str = "http://127.0.0.1:4102";
const DEFAULT_WORLD_URL: &str = "http://127.0.0.1:4103";
const DEFAULT_ZENOH_CONNECT: &str = "tls/127.0.0.1:7547";
const DEFAULT_ROOM_ID: &str = "wanv";
const DEFAULT_PASSWORD: &str = "Password1";
const DEFAULT_TIMEOUT_SECS: u64 = 90;

/// One Opus frame.
const TICK: Duration = Duration::from_millis(20);
/// Frames of injected traffic per negative case (~1 s at the speaking rate).
const BURST_FRAMES: u64 = 50;
/// A negative case counts as observed once this many of its frames hit the expected gate.
const MIN_GATE_HITS: u64 = 10;
/// Bob's ring must hold at least this many of alice's frames before the report is cut.
const MIN_HEARD_FRAMES: usize = 25;
/// First `seq` of carol's spoofs of alice's stream (scenarios 2 / 5). Far above anything alice's
/// real sender reaches in a run, so any ring entry at or above it can only be a spoof.
const SPOOF_SEQ_A: u64 = 1_000_000;
const SPOOF_SEQ_B: u64 = 2_000_000;

// ---- HTTP ----------------------------------------------------------------------------------

#[derive(Deserialize)]
struct AuthSession {
    access_token: String,
}

#[derive(Deserialize)]
struct MtlsResponse {
    client_cert_pem: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    token: String,
    sub: String,
    allow_p2p: bool,
    wire_cap: String,
    room_key: String,
    room_key_epoch: u64,
    #[serde(default)]
    mtls: Option<MtlsResponse>,
}

#[derive(Deserialize)]
struct ReportEnvelope {
    report: ReportView,
}

#[derive(Deserialize)]
struct ReportView {
    report_id: String,
    has_clip: bool,
    #[serde(default)]
    integrity: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
}

pub(crate) fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

pub(crate) fn client_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `pid-nanos`: distinct across runs against a stack that stays up (pids are reused).
fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos:x}", std::process::id())
}

pub(crate) fn login(auth_url: &str, user: &str, password: &str) -> Result<String> {
    let base = auth_url.trim_end_matches('/');
    let resp: AuthSession = ureq::post(&format!("{base}/api/v1/auth/login"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "identifier": user,
            "password": password,
            "remember_me": false
        }))
        .with_context(|| format!("login {user}"))?
        .into_json()
        .context("parse auth session")?;
    ensure!(!resp.access_token.is_empty(), "login {user}: empty token");
    Ok(resp.access_token)
}

pub(crate) fn create_room(world_url: &str, access: &str, room_id: &str) -> Result<()> {
    let base = world_url.trim_end_matches('/');
    match ureq::post(&format!("{base}/api/v1/rooms"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({ "room_id": room_id, "visibility": "public" }))
    {
        Ok(_) | Err(ureq::Error::Status(409, _)) => Ok(()),
        Err(err) => Err(err).context(format!("create room {room_id}")),
    }
}

fn fetch_room_token(
    world_url: &str,
    room_id: &str,
    access: &str,
    session_pub: &[u8; PUBLIC_KEY_LENGTH],
    csr_pem: Option<&str>,
) -> Result<TokenResponse> {
    let base = world_url.trim_end_matches('/');
    let mut body = serde_json::json!({
        "role": "guest",
        "session_pub": URL_SAFE_NO_PAD.encode(session_pub),
    });
    if let Some(csr) = csr_pem {
        body["csr_pem"] = serde_json::Value::String(csr.to_owned());
    }
    let resp: TokenResponse = ureq::post(&format!("{base}/api/v1/rooms/{room_id}/tokens"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(body)
        .context("room token")?
        .into_json()
        .context("parse room token")?;
    ensure!(
        !resp.token.is_empty() && !resp.sub.is_empty() && !resp.room_key.is_empty(),
        "room token missing fields"
    );
    Ok(resp)
}

/// String claim `name` of a JWT, payload read **without verification**: the probe only checks
/// what the servers themselves issued / recorded; no trust decision is made on it.
fn peek_claim(jwt: &str, name: &str) -> Result<String> {
    let payload = jwt.split('.').nth(1).context("token is not a JWT")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .context("token payload base64")?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).context("token claims")?;
    claims[name]
        .as_str()
        .map(str::to_owned)
        .with_context(|| format!("token without {name}"))
}

enum ReportOutcome {
    Created(ReportView),
    Refused(u16, String),
}

fn submit_report(
    world_url: &str,
    access: &str,
    room_id: &str,
    target_sub: &str,
    request_id: &str,
    clip: &VoiceReportClip,
) -> Result<ReportOutcome> {
    let base = world_url.trim_end_matches('/');
    let body = clip.encode_to_vec();
    let resp = ureq::post(&format!("{base}/api/v1/moderation/voice_reports"))
        .query("room_id", room_id)
        .query("target_sub", target_sub)
        .query("reason", "harassment")
        .query("request_id", request_id)
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/octet-stream")
        .timeout(Duration::from_secs(30))
        .send_bytes(&body);
    match resp {
        Ok(r) if r.status() == 201 => {
            let env: ReportEnvelope = r.into_json().context("parse report")?;
            Ok(ReportOutcome::Created(env.report))
        }
        Ok(r) => bail!("voice report: unexpected status {}", r.status()),
        Err(ureq::Error::Status(code, r)) => {
            let err = r
                .into_json::<ErrorBody>()
                .map(|b| b.error)
                .unwrap_or_default();
            Ok(ReportOutcome::Refused(code, err))
        }
        Err(err) => Err(err).context("voice report transport"),
    }
}

// ---- mTLS identity -------------------------------------------------------------------------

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

// ---- participants --------------------------------------------------------------------------

/// Gate counters accumulated from [`VoiceEnv::on_rx_stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counters {
    played: u64,
    bad_sig: u64,
    /// `DropReason::Silenced`: Fast Discard, before AEAD.
    fast_discard: u64,
    /// `DropReason::SilencedLate`: the post-verification re-check.
    silenced_late: u64,
    aead: u64,
    not_armed: u64,
}

/// [`VoiceEnv`] of one probe participant: peers are the other participants' issued session keys.
/// Room AEAD / epoch / armed bit are mutable so Phase 2b can script a key rotation.
struct ProbeEnv {
    sub: String,
    signer: SigningKey,
    room_id: Arc<str>,
    wire_cap: Arc<str>,
    room_key: Mutex<Arc<[u8; ROOM_KEY_LEN]>>,
    epoch: AtomicU64,
    armed: AtomicBool,
    generation: AtomicU64,
    peers: Mutex<HashMap<String, PeerSession>>,
    voice: TestRuntime,
    counters: Mutex<Counters>,
}

impl ProbeEnv {
    fn new(p: &Participant) -> Result<Arc<Self>> {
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

    fn add_peer(&self, p: &Participant) {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).insert(
            p.sub.clone(),
            PeerSession {
                entity_id: 0,
                session_pub: p.session_pub(),
            },
        );
    }

    fn counters(&self) -> Counters {
        *self.counters.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ring_frames(&self) -> usize {
        self.voice
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frame_count()
    }

    /// Highest `seq` the report ring holds for `sender_sub` (`None` = nothing of that sender).
    /// Per stream, so a 60 s prune of older frames cannot hide a new entry.
    fn ring_max_seq(&self, sender_sub: &str) -> Option<u64> {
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

    fn set_armed(&self, armed: bool) {
        self.armed.store(armed, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn commit_room_key(&self, key: [u8; ROOM_KEY_LEN], epoch: u64) {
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
    access: String,
    pub(crate) sub: String,
    pub(crate) signer: SigningKey,
    pub(crate) room_id: String,
    pub(crate) wire_cap: String,
    pub(crate) room_key: [u8; ROOM_KEY_LEN],
    pub(crate) epoch: u64,
    token: String,
    pub(crate) allow_p2p: bool,
    pems: Option<TempPems>,
}

impl Participant {
    pub(crate) fn join(cfg: &Config, name: &str, with_mtls: bool) -> Result<Self> {
        let access = login(&cfg.auth_url, name, &cfg.password)?;
        let signer = generate_signing_key();
        let eph = if with_mtls {
            Some(zenoh_connect::EphemeralMtlsIdentity::generate().context("CSR")?)
        } else {
            None
        };
        let resp = fetch_room_token(
            &cfg.world_url,
            &cfg.room_id,
            &access,
            &signer.verifying_key().to_bytes(),
            eph.as_ref().map(|e| e.csr_pem.as_str()),
        )
        .with_context(|| format!("{name}: room token"))?;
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
    fn burst(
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

    fn burst_sealed(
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
struct SealKey<'a> {
    room_key: &'a [u8; ROOM_KEY_LEN],
    epoch: u64,
}

// ---- probe ---------------------------------------------------------------------------------

pub(crate) struct Config {
    pub(crate) auth_url: String,
    pub(crate) world_url: String,
    pub(crate) zenoh_connect: String,
    pub(crate) room_id: String,
    pub(crate) password: String,
    pub(crate) timeout: Duration,
    audit_file: Option<PathBuf>,
}

impl Config {
    pub(crate) fn from_env() -> Result<Self> {
        let room_id = env_or("VOICE_ROOM_ID", DEFAULT_ROOM_ID);
        validate_room_id(&room_id).map_err(|e| anyhow!("VOICE_ROOM_ID: {e}"))?;
        let zenoh_connect = env_or("ZENOH_CONNECT", DEFAULT_ZENOH_CONNECT);
        ensure!(
            zenoh_connect.starts_with("tls/"),
            "ZENOH_CONNECT must be a tls/ endpoint (WAN smoke)"
        );
        let secs: u64 = env_or("E2E_TIMEOUT_SECS", &DEFAULT_TIMEOUT_SECS.to_string())
            .parse()
            .context("E2E_TIMEOUT_SECS")?;
        Ok(Self {
            auth_url: env_or("AUTH_URL", DEFAULT_AUTH_URL),
            world_url: env_or("WORLD_URL", DEFAULT_WORLD_URL),
            zenoh_connect,
            room_id,
            password: env_or("AUTH_PASSWORD", DEFAULT_PASSWORD),
            timeout: Duration::from_secs(secs.max(30)),
            audit_file: env::var_os("VOICE_E2E_AUDIT_FILE").map(PathBuf::from),
        })
    }
}

fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    f()
}

/// Let the receive thread hand over every counter of traffic that already arrived.
fn settle() {
    thread::sleep(GATE_LOG_INTERVAL + Duration::from_millis(700));
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mode = env::var("VOICE_E2E_MODE").unwrap_or_default();
    if mode.eq_ignore_ascii_case("load") {
        return load::run();
    }
    let cfg = Config::from_env()?;
    log::info!(
        "voice-e2e-probe (x0154 2a+2b): zenoh={} room={}",
        cfg.zenoh_connect,
        cfg.room_id
    );

    let owner = login(&cfg.auth_url, "alice", &cfg.password)?;
    create_room(&cfg.world_url, &owner, &cfg.room_id)?;

    let alice = Participant::join(&cfg, "alice", true)?;
    let bob = Participant::join(&cfg, "bob", true)?;
    let carol = Participant::join(&cfg, "carol", true)?;
    let minnie = Participant::join(&cfg, "minnie", false)?;
    for p in [&alice, &bob, &carol] {
        ensure!(
            p.epoch == alice.epoch && p.room_key == alice.room_key,
            "{}: issued another room key epoch than alice",
            p.name
        );
    }

    // ---- 3) minor: relay-only voice + issuance attribution ----------------------------------
    for p in [&alice, &bob, &carol, &minnie] {
        ensure!(
            !p.allow_p2p,
            "{}: allow_p2p must be false (relay only)",
            p.name
        );
    }
    for (p, want) in [(&alice, "adult"), (&minnie, "minor")] {
        let tier = peek_claim(&p.access, "age_tier")?;
        ensure!(
            tier == want,
            "{}: access token age_tier is {tier}, want {want} (seed birthday)",
            p.name
        );
    }
    let minnie_jti = peek_claim(&minnie.token, "jti")?;
    if let Some(path) = &cfg.audit_file {
        std::fs::write(
            path,
            format!(
                "{} {} {} {} {}\n",
                minnie.sub,
                minnie.room_id,
                URL_SAFE_NO_PAD.encode(minnie.session_pub()),
                minnie.epoch,
                minnie_jti
            ),
        )
        .context("write VOICE_E2E_AUDIT_FILE")?;
    }
    log::info!(
        "scenario 3 ok: minnie is minor, allow_p2p=false for all; audit expectation recorded"
    );

    // ---- voice buses -------------------------------------------------------------------------
    let sa = alice.open_zenoh(&cfg.zenoh_connect)?;
    let sb = bob.open_zenoh(&cfg.zenoh_connect)?;
    let sc = carol.open_zenoh(&cfg.zenoh_connect)?;

    let env_a = ProbeEnv::new(&alice)?;
    let env_b = ProbeEnv::new(&bob)?;
    env_a.add_peer(&bob);
    env_a.add_peer(&carol);
    env_b.add_peer(&alice);
    env_b.add_peer(&carol);

    let dev_a = Arc::new(Mutex::new(NullAudioBackend::new()));
    let dev_b = Arc::new(Mutex::new(NullAudioBackend::new()));
    spawn_audio_bus_with(
        sa.clone(),
        Arc::clone(&env_a),
        shared_device_factory(Arc::clone(&dev_a)),
    )
    .context("alice voice bus")?;
    spawn_audio_bus_with(
        sb.clone(),
        Arc::clone(&env_b),
        shared_device_factory(Arc::clone(&dev_b)),
    )
    .context("bob voice bus")?;
    // A lifecycle start resets mute / approval: unmute and approve once the bus is up.
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();

    // ---- 1) alice → bob over the Relay ------------------------------------------------------
    let deadline = Instant::now() + cfg.timeout / 3;
    let mut k = 0usize;
    while Instant::now() < deadline && env_b.ring_frames() < MIN_HEARD_FRAMES {
        dev_a
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .feed_capture(&speech(k));
        k += 1;
        thread::sleep(TICK);
    }
    env_a.voice.control.set_mic_muted(true);
    ensure!(
        env_b.ring_frames() >= MIN_HEARD_FRAMES,
        "scenario 1: bob received {} verified frames of alice (want ≥ {MIN_HEARD_FRAMES})",
        env_b.ring_frames()
    );
    ensure!(
        wait_until(Duration::from_secs(5), || dev_b
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sunk_samples()
            > 0),
        "scenario 1: bob's speaker played nothing"
    );
    log::info!(
        "scenario 1 ok: bob ring={} frames after {k} mic frames",
        env_b.ring_frames()
    );

    // ---- 4) report: genuine accepted, tampered / unissued refused ---------------------------
    let clip = env_b
        .voice
        .ring
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extract(&alice.sub, false, Instant::now())
        .context("scenario 4: bob's ring has no clip of alice")?;
    let run = unique_suffix();
    let rid = |n: u32| format!("voice-e2e-{run}-{n}");
    match submit_report(
        &cfg.world_url,
        &bob.access,
        &bob.room_id,
        &alice.sub,
        &rid(1),
        &clip,
    )? {
        ReportOutcome::Created(r) if r.has_clip => log::info!(
            "scenario 4 genuine ok: report {} integrity={}",
            r.report_id,
            r.integrity.as_deref().unwrap_or("?")
        ),
        ReportOutcome::Created(_) => bail!("scenario 4: genuine report stored without its clip"),
        ReportOutcome::Refused(code, err) => {
            bail!("scenario 4: genuine report refused ({code} {err})")
        }
    }

    let mut tampered = clip.clone();
    let frame = tampered
        .streams
        .first_mut()
        .and_then(|s| s.frames.first_mut())
        .context("scenario 4: clip without frames")?;
    let byte = frame
        .payload
        .first_mut()
        .context("scenario 4: empty payload")?;
    *byte ^= 0x01;
    expect_refused(
        submit_report(
            &cfg.world_url,
            &bob.access,
            &bob.room_id,
            &alice.sub,
            &rid(2),
            &tampered,
        )?,
        "invalid_signature",
        "tampered payload",
    )?;

    let mut unissued = clip.clone();
    let stranger = generate_signing_key();
    for s in &mut unissued.streams {
        s.session_pub = stranger.verifying_key().to_bytes().to_vec();
    }
    expect_refused(
        submit_report(
            &cfg.world_url,
            &bob.access,
            &bob.room_id,
            &alice.sub,
            &rid(3),
            &unissued,
        )?,
        "attribution_mismatch",
        "unissued session key",
    )?;
    log::info!("scenario 4 ok: genuine 201, tampered / unissued 422");

    // ---- 2) carol spoofs alice's stream -----------------------------------------------------
    let packets = opus_packets(24);
    settle();
    let before = env_b.counters();
    ensure!(
        env_b
            .ring_max_seq(&alice.sub)
            .is_some_and(|s| s < SPOOF_SEQ_A),
        "scenario 2: alice's genuine stream must be in bob's ring, below the spoof range"
    );
    carol.burst(&sc, &alice.sub, SPOOF_SEQ_A, BURST_FRAMES, &packets)?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || env_b.counters().bad_sig
            >= before.bad_sig + MIN_GATE_HITS),
        "scenario 2: spoofed frames never reached bob's signature gate (bad_sig {} → {})",
        before.bad_sig,
        env_b.counters().bad_sig
    );
    settle();
    let after = env_b.counters();
    ensure!(
        after.played == before.played,
        "scenario 2: spoofed frames were played ({} → {})",
        before.played,
        after.played
    );
    ensure!(
        env_b
            .ring_max_seq(&alice.sub)
            .is_none_or(|s| s < SPOOF_SEQ_A),
        "scenario 2: spoofed frames entered bob's report ring"
    );
    log::info!(
        "scenario 2 ok: bad_sig +{} played +0",
        after.bad_sig - before.bad_sig
    );

    // ---- 5) bob mutes carol -----------------------------------------------------------------
    // Control: carol's genuine frames are accepted while she is not muted.
    let before = env_b.counters();
    carol.burst(&sc, &carol.sub, 0, BURST_FRAMES, &packets)?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || env_b.counters().played
            >= before.played + MIN_GATE_HITS),
        "scenario 5: carol's genuine frames were not played before the mute"
    );
    ensure!(
        env_b
            .ring_max_seq(&carol.sub)
            .is_some_and(|s| s < BURST_FRAMES),
        "scenario 5: carol's genuine pre-mute frames must be in bob's ring"
    );
    env_b
        .voice
        .control
        .silence(&carol.sub, SilenceReason::Muted);
    settle();
    let before = env_b.counters();
    carol.burst(&sc, &carol.sub, BURST_FRAMES, BURST_FRAMES, &packets)?;
    carol.burst(&sc, &alice.sub, SPOOF_SEQ_B, BURST_FRAMES, &packets)?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || {
            let c = env_b.counters();
            c.fast_discard >= before.fast_discard + MIN_GATE_HITS
                && c.bad_sig >= before.bad_sig + MIN_GATE_HITS
        }),
        "scenario 5: muted / spoofed frames did not hit Fast Discard / signature gate"
    );
    settle();
    let after = env_b.counters();
    ensure!(
        after.played == before.played,
        "scenario 5: frames of a muted peer were played ({} → {})",
        before.played,
        after.played
    );
    ensure!(
        after.silenced_late == before.silenced_late,
        "scenario 5: muted frames got past Fast Discard (SilencedLate {} → {})",
        before.silenced_late,
        after.silenced_late
    );
    ensure!(
        env_b
            .ring_max_seq(&carol.sub)
            .is_none_or(|s| s < BURST_FRAMES),
        "scenario 5: frames of a muted peer entered bob's report ring"
    );
    ensure!(
        env_b
            .ring_max_seq(&alice.sub)
            .is_none_or(|s| s < SPOOF_SEQ_A),
        "scenario 5: spoofed frames entered bob's report ring"
    );
    log::info!(
        "scenario 5 ok: fast_discard +{} bad_sig +{} played +0 silenced_late +0",
        after.fast_discard - before.fast_discard,
        after.bad_sig - before.bad_sig
    );

    // ---- 6) room key epoch rotate: stop → reject old → accept new ---------------------------
    run_key_epoch_scenario(&cfg, &alice, &carol, &sc, &env_a, &env_b, &dev_a, &packets)?;

    // ---- 7) Relay disconnect: no P2P, mic does not auto-resume ------------------------------
    run_relay_disconnect_scenario(&cfg, &sa, &sb, &env_a, &env_b, &dev_a)?;

    env_a.voice.on_room_left();
    env_b.voice.on_room_left();
    for s in [sa, sb, sc] {
        let _ = s.close().wait();
    }

    // ---- 8) ToS version bump: re-prompt + report still works while tokens are blocked ------
    run_tos_reprompt_scenario(&cfg)?;

    log::info!(
        "voice-e2e-probe: ok (hear + spoof + minor/audit + report + mute + key + disconnect + tos)"
    );
    Ok(())
}

fn expect_refused(outcome: ReportOutcome, want: &str, what: &str) -> Result<()> {
    match outcome {
        ReportOutcome::Refused(422, err) if err == want => Ok(()),
        ReportOutcome::Refused(code, err) => {
            bail!("scenario 4: {what}: want 422 {want}, got {code} {err}")
        }
        ReportOutcome::Created(r) => bail!("scenario 4: {what} was accepted ({})", r.report_id),
    }
}

// ---- Phase 2b helpers ----------------------------------------------------------------------

#[derive(Deserialize)]
struct RotateResponse {
    room_key_epoch: u64,
}

#[derive(Deserialize)]
struct TosInfoJson {
    tos_version: String,
    tos_url: String,
}

fn router_zids(session: &zenoh::Session) -> usize {
    session.info().routers_zid().wait().count()
}

fn peer_zids(session: &zenoh::Session) -> usize {
    session.info().peers_zid().wait().count()
}

fn compose_cmd(args: &[&str]) -> Result<Command> {
    let file = env::var("COMPOSE_FILE").context("COMPOSE_FILE required for Phase 2b scenarios")?;
    let wan = env::var("COMPOSE_WAN").context("COMPOSE_WAN required for Phase 2b scenarios")?;
    let mut cmd = Command::new("docker");
    cmd.args(["compose", "-f", &file, "-f", &wan]);
    cmd.args(args);
    Ok(cmd)
}

fn compose_run(args: &[&str]) -> Result<()> {
    let status = compose_cmd(args)?
        .status()
        .with_context(|| format!("docker compose {}", args.join(" ")))?;
    ensure!(
        status.success(),
        "docker compose {} failed ({status})",
        args.join(" ")
    );
    Ok(())
}

fn wait_http_ok(url: &str, label: &str, limit: Duration) -> Result<()> {
    ensure!(
        wait_until(limit, || {
            ureq::get(url)
                .timeout(Duration::from_secs(2))
                .call()
                .map(|r| r.status() == 200)
                .unwrap_or(false)
        }),
        "{label} did not become ready at {url}"
    );
    Ok(())
}

fn rotate_room_key(world_url: &str, room_id: &str, access: &str) -> Result<u64> {
    let base = world_url.trim_end_matches('/');
    let resp: RotateResponse =
        ureq::post(&format!("{base}/api/v1/rooms/{room_id}/room_key/rotate"))
            .set("authorization", &format!("Bearer {access}"))
            .timeout(Duration::from_secs(15))
            .call()
            .context("rotate room key")?
            .into_json()
            .context("parse rotate")?;
    Ok(resp.room_key_epoch)
}

fn fetch_tos(auth_url: &str, access: &str) -> Result<TosInfoJson> {
    let base = auth_url.trim_end_matches('/');
    ureq::get(&format!("{base}/api/v1/auth/tos"))
        .set("authorization", &format!("Bearer {access}"))
        .timeout(Duration::from_secs(15))
        .call()
        .context("GET /tos")?
        .into_json()
        .context("parse tos")
}

fn post_tos(
    auth_url: &str,
    access: &str,
    shown: &str,
) -> Result<(u16, Option<TosInfoJson>, Option<String>)> {
    let base = auth_url.trim_end_matches('/');
    match ureq::post(&format!("{base}/api/v1/auth/tos"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "tos_version": shown,
            "tos_agreed": true,
        })) {
        Ok(r) => {
            let status = r.status();
            #[derive(Deserialize)]
            struct Sess {
                access_token: String,
            }
            let s: Sess = r.into_json().context("parse tos accept session")?;
            Ok((status, None, Some(s.access_token)))
        }
        Err(ureq::Error::Status(code, r)) => {
            let info = r.into_json::<TosInfoJson>().ok();
            Ok((code, info, None))
        }
        Err(err) => Err(err).context("POST /tos"),
    }
}

fn token_status(
    world_url: &str,
    room_id: &str,
    access: &str,
    session_pub: &[u8; PUBLIC_KEY_LENGTH],
) -> Result<(u16, Option<String>)> {
    let base = world_url.trim_end_matches('/');
    let body = serde_json::json!({
        "role": "guest",
        "session_pub": URL_SAFE_NO_PAD.encode(session_pub),
    });
    match ureq::post(&format!("{base}/api/v1/rooms/{room_id}/tokens"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(body)
    {
        Ok(r) => Ok((r.status(), None)),
        Err(ureq::Error::Status(code, r)) => {
            let err = r
                .into_json::<ErrorBody>()
                .map(|b| b.error)
                .unwrap_or_default();
            Ok((code, Some(err)))
        }
        Err(err) => Err(err).context("token status"),
    }
}

fn submit_empty_report(
    world_url: &str,
    access: &str,
    room_id: &str,
    target_sub: &str,
    request_id: &str,
) -> Result<ReportOutcome> {
    let base = world_url.trim_end_matches('/');
    let resp = ureq::post(&format!("{base}/api/v1/moderation/voice_reports"))
        .query("room_id", room_id)
        .query("target_sub", target_sub)
        .query("reason", "harassment")
        .query("request_id", request_id)
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/octet-stream")
        .timeout(Duration::from_secs(30))
        .send_bytes(&[]);
    match resp {
        Ok(r) if r.status() == 201 => {
            let env: ReportEnvelope = r.into_json().context("parse empty report")?;
            Ok(ReportOutcome::Created(env.report))
        }
        Ok(r) => bail!("empty voice report: unexpected status {}", r.status()),
        Err(ureq::Error::Status(code, r)) => {
            let err = r
                .into_json::<ErrorBody>()
                .map(|b| b.error)
                .unwrap_or_default();
            Ok(ReportOutcome::Refused(code, err))
        }
        Err(err) => Err(err).context("empty voice report transport"),
    }
}

fn feed_mic(dev: &Mutex<NullAudioBackend>, start: &mut usize, n: usize) {
    for _ in 0..n {
        dev.lock()
            .unwrap_or_else(|e| e.into_inner())
            .feed_capture(&speech(*start));
        *start += 1;
        thread::sleep(TICK);
    }
}

#[allow(clippy::too_many_arguments)] // probe wiring; SealKey already packs the burst AEAD pair
fn run_key_epoch_scenario(
    cfg: &Config,
    alice: &Participant,
    carol: &Participant,
    sc: &zenoh::Session,
    env_a: &ProbeEnv,
    env_b: &ProbeEnv,
    dev_a: &Arc<Mutex<NullAudioBackend>>,
    packets: &[Vec<u8>],
) -> Result<()> {
    // Scenario 5 left carol muted on bob; clear that so AEAD / play checks are about the key.
    env_b
        .voice
        .control
        .restore(&carol.sub, SilenceReason::Muted);
    // Ensure alice is live again after scenario 5 left her muted.
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    let mut k = 0usize;
    let played_before = env_b.counters().played;
    feed_mic(dev_a, &mut k, 40);
    ensure!(
        wait_until(Duration::from_secs(5), || {
            env_b.counters().played > played_before
        }),
        "scenario 6: pre-rotate hear failed"
    );

    let old_key = alice.room_key;
    let old_epoch = alice.epoch;
    let new_epoch = rotate_room_key(&cfg.world_url, &cfg.room_id, &alice.access)?;
    ensure!(
        new_epoch > old_epoch,
        "scenario 6: rotate did not advance epoch ({old_epoch} → {new_epoch})"
    );

    // Detecting terminal stops sending: alice unarmed while bob still accepts the *old* key.
    env_a.set_armed(false);
    settle();
    let alice_max_before = env_b.ring_max_seq(&alice.sub);
    feed_mic(dev_a, &mut k, 50);
    settle();
    ensure!(
        env_b.ring_max_seq(&alice.sub) == alice_max_before,
        "scenario 6: alice kept publishing after key change was detected (unarmed)"
    );

    // Detecting terminal also stops receiving.
    env_b.set_armed(false);
    settle();
    let before_rx = env_b.counters();
    carol.burst_sealed(
        sc,
        &carol.sub,
        3_500_000,
        BURST_FRAMES,
        packets,
        SealKey {
            room_key: &old_key,
            epoch: old_epoch,
        },
    )?;
    settle();
    ensure!(
        env_b.counters().played == before_rx.played,
        "scenario 6: bob played audio while unarmed after key change"
    );
    ensure!(
        env_b.counters().not_armed >= before_rx.not_armed + MIN_GATE_HITS
            || env_b.counters().aead >= before_rx.aead + MIN_GATE_HITS,
        "scenario 6: bob did not drop traffic while unarmed"
    );

    // Fetch the new key with the same session_pub (no new Ed25519 identity).
    let refreshed = fetch_room_token(
        &cfg.world_url,
        &cfg.room_id,
        &alice.access,
        &alice.session_pub(),
        None,
    )?;
    ensure!(
        refreshed.room_key_epoch == new_epoch,
        "scenario 6: token epoch {} ≠ rotate {}",
        refreshed.room_key_epoch,
        new_epoch
    );
    let new_key = wire_aead::decode_room_key_b64(&refreshed.room_key)
        .map_err(|e| anyhow!("scenario 6: new room_key: {e}"))?;
    ensure!(
        new_key != old_key,
        "scenario 6: rotate returned the same key bytes"
    );

    env_a.commit_room_key(new_key, new_epoch);
    env_b.commit_room_key(new_key, new_epoch);
    // Re-approve after the generation bump (new stream identity).
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    settle();

    // Old-key envelopes must hit AEAD and never enter the ring / playback.
    let before = env_b.counters();
    let ring_max_before = env_b.ring_max_seq(&carol.sub);
    carol.burst_sealed(
        sc,
        &carol.sub,
        4_000_000,
        BURST_FRAMES,
        packets,
        SealKey {
            room_key: &old_key,
            epoch: old_epoch,
        },
    )?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || {
            env_b.counters().aead >= before.aead + MIN_GATE_HITS
        }),
        "scenario 6: old-key frames never hit AEAD drop ({} → {})",
        before.aead,
        env_b.counters().aead
    );
    settle();
    let after_old = env_b.counters();
    ensure!(
        after_old.played == before.played,
        "scenario 6: old-key frames were played"
    );
    // Do not require exact max-seq equality: a 60 s prune of pre-mute carol frames can clear the
    // ring without accepting the old-key burst (played/aead already prove rejection).
    ensure!(
        env_b.ring_max_seq(&carol.sub).is_none_or(|s| s < 4_000_000),
        "scenario 6: old-key frames entered bob's ring"
    );
    let _ = ring_max_before;

    // New-key frames from carol must be accepted.
    let before_new = env_b.counters();
    carol.burst_sealed(
        sc,
        &carol.sub,
        5_000_000,
        BURST_FRAMES,
        packets,
        SealKey {
            room_key: &new_key,
            epoch: new_epoch,
        },
    )?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || {
            env_b.counters().played >= before_new.played + MIN_GATE_HITS
        }),
        "scenario 6: new-key frames were not played"
    );
    ensure!(
        env_b
            .ring_max_seq(&carol.sub)
            .is_some_and(|s| s >= 5_000_000),
        "scenario 6: new-key frames missing from bob's ring"
    );

    log::info!("scenario 6 ok: epoch {old_epoch}→{new_epoch}; detect-stop + old Aead + new play");
    Ok(())
}

fn run_relay_disconnect_scenario(
    cfg: &Config,
    sa: &zenoh::Session,
    sb: &zenoh::Session,
    env_a: &ProbeEnv,
    env_b: &ProbeEnv,
    dev_a: &Arc<Mutex<NullAudioBackend>>,
) -> Result<()> {
    // COMPOSE_* is required: stopping zenohd is the only way to exercise real link loss.
    let _ = compose_cmd(&["ps"])?;

    // Always try to bring zenohd back if we stop it (assert failures / panics included).
    struct RestartZenohd;
    impl Drop for RestartZenohd {
        fn drop(&mut self) {
            if let Err(err) = compose_run(&["start", "zenohd"]) {
                log::error!("scenario 7: failed to restart zenohd: {err:#}");
            }
        }
    }

    ensure!(
        router_zids(sa) >= 1 && router_zids(sb) >= 1,
        "scenario 7: expected a router zid before disconnect"
    );
    ensure!(
        peer_zids(sa) == 0 && peer_zids(sb) == 0,
        "scenario 7: peer zids must stay empty (no P2P) before disconnect"
    );

    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    let mut k = 0usize;
    let played0 = env_b.counters().played;
    feed_mic(dev_a, &mut k, 40);
    ensure!(
        wait_until(Duration::from_secs(5), || env_b.counters().played > played0),
        "scenario 7: pre-disconnect hear failed"
    );

    log::info!("scenario 7: stopping zenohd …");
    compose_run(&["stop", "zenohd"])?;
    let _restart = RestartZenohd;

    ensure!(
        wait_until(Duration::from_secs(20), || {
            router_zids(sa) == 0 && router_zids(sb) == 0
        }),
        "scenario 7: routers_zid never went empty after Relay stop"
    );
    // Keep feeding while the link is down: routers_zid watch must mute.
    let feed_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < feed_deadline && !env_a.voice.control.mic_muted() {
        feed_mic(dev_a, &mut k, 5);
    }
    ensure!(
        env_a.voice.control.mic_muted(),
        "scenario 7: mic stayed live after Relay stop (routers_zid mute missing)"
    );
    ensure!(
        peer_zids(sa) == 0 && peer_zids(sb) == 0,
        "scenario 7: peer zids appeared while Relay was down (P2P fallback)"
    );

    log::info!("scenario 7: starting zenohd …");
    compose_run(&["start", "zenohd"])?;
    // Drop guard is idempotent if start already succeeded.
    ensure!(
        wait_until(cfg.timeout / 3, || {
            router_zids(sa) >= 1 && router_zids(sb) >= 1
        }),
        "scenario 7: sessions did not see a router after reconnect"
    );
    ensure!(
        peer_zids(sa) == 0 && peer_zids(sb) == 0,
        "scenario 7: peer zids after reconnect (P2P fallback)"
    );

    // Reconnected but muted: settle first so any in-flight gate counters from before the stop
    // are flushed, then feed and require played unchanged.
    settle();
    let played_muted = env_b.counters().played;
    feed_mic(dev_a, &mut k, 50);
    settle();
    ensure!(
        env_b.counters().played == played_muted,
        "scenario 7: mic auto-resumed after reconnect"
    );
    ensure!(
        env_a.voice.control.mic_muted(),
        "scenario 7: mic unmuted itself after reconnect"
    );

    // Explicit unmute + approve resumes.
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    let played_before_up = env_b.counters().played;
    feed_mic(dev_a, &mut k, 50);
    ensure!(
        wait_until(Duration::from_secs(8), || {
            env_b.counters().played > played_before_up
        }),
        "scenario 7: explicit unmute did not resume send after reconnect"
    );
    log::info!("scenario 7 ok: no P2P; mute-on-loss; no auto-resume; explicit unmute works");
    Ok(())
}

fn run_tos_reprompt_scenario(cfg: &Config) -> Result<()> {
    let _ = compose_cmd(&["ps"])?;

    // Restore on failure paths; the success path restores explicitly below (once).
    use std::sync::atomic::AtomicBool;
    struct Restore<'a> {
        cfg: &'a Config,
        done: &'a AtomicBool,
    }
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            if self.done.swap(true, Ordering::AcqRel) {
                return;
            }
            if let Err(err) = restore_builtin_tos(self.cfg) {
                log::error!("scenario 8: failed to restore built-in ToS: {err:#}");
            }
        }
    }
    let restored = AtomicBool::new(false);
    let _restore = Restore {
        cfg,
        done: &restored,
    };

    // Dedicated user so seed alice/bob ToS rows stay on A for re-runs against a kept stack.
    // Username: `[a-zA-Z0-9_]{3,20}` — strip separators from the run suffix.
    let suffix: String = unique_suffix()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let user = format!("t{suffix}");
    ensure!(
        (3..=20).contains(&user.len()),
        "scenario 8: generated username length out of range"
    );
    register_user(&cfg.auth_url, &user, &cfg.password)?;
    let access = login(&cfg.auth_url, &user, &cfg.password)?;
    let shown_a = fetch_tos(&cfg.auth_url, &access)?;
    ensure!(
        !shown_a.tos_version.is_empty() && shown_a.tos_url.contains(&shown_a.tos_version),
        "scenario 8: published ToS pair is inconsistent"
    );

    let room = format!("tos{}", &suffix[..6.min(suffix.len())]);
    create_room(&cfg.world_url, &access, &room)?;
    let signer = generate_signing_key();
    let (code, _) = token_status(
        &cfg.world_url,
        &room,
        &access,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 201 || code == 200,
        "scenario 8: pre-bump token issue failed ({code})"
    );
    // Shared issuance for a later clip-less report: mint a guest Token for bob in the same room
    // *before* the ToS bump (reconsent blocks new Tokens).
    let bob_access = login(&cfg.auth_url, "bob", &cfg.password)?;
    let bob_signer = generate_signing_key();
    let bob_token = fetch_room_token(
        &cfg.world_url,
        &room,
        &bob_access,
        &bob_signer.verifying_key().to_bytes(),
        None,
    )?;
    let reporter_token = fetch_room_token(
        &cfg.world_url,
        &room,
        &access,
        &signer.verifying_key().to_bytes(),
        None,
    )?;
    ensure!(
        bob_token.room_key_epoch == reporter_token.room_key_epoch,
        "scenario 8: reporter/bob issued under different epochs"
    );
    let target_sub = bob_token.sub;

    let version_b = format!("{}-b", shown_a.tos_version);
    let url_b = format!("https://alchemy.frick-eldy.com/terms/{version_b}");
    log::info!("scenario 8: publishing ToS {version_b} (auth then world) …");

    // Auth first (publish order), then world — recreate keeps the postgres volume.
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "auth"])?;
        cmd.env("TOS_VERSION", &version_b);
        cmd.env("TOS_URL", &url_b);
        // Clear world override for auth recreate.
        cmd.env_remove("WORLD_REQUIRED_TOS_VERSION");
        let status = cmd.status().context("recreate auth")?;
        ensure!(status.success(), "recreate auth failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.auth_url.trim_end_matches('/')),
        "auth",
        Duration::from_secs(180),
    )?;
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "world"])?;
        cmd.env("WORLD_REQUIRED_TOS_VERSION", &version_b);
        // Keep auth's published pair visible to the new world process env is independent.
        cmd.env("TOS_VERSION", &version_b);
        cmd.env("TOS_URL", &url_b);
        let status = cmd.status().context("recreate world")?;
        ensure!(status.success(), "recreate world failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.world_url.trim_end_matches('/')),
        "world",
        Duration::from_secs(180),
    )?;

    // Stale accept of A → 409 with B (history unchanged).
    let (code, stale, _) = post_tos(&cfg.auth_url, &access, &shown_a.tos_version)?;
    ensure!(code == 409, "scenario 8: stale accept want 409, got {code}");
    let stale = stale.context("scenario 8: 409 without tos body")?;
    ensure!(
        stale.tos_version == version_b && stale.tos_url == url_b,
        "scenario 8: 409 body is not B ({:?})",
        stale.tos_version
    );

    // Old JWT cannot mint Room Tokens.
    let (code, err) = token_status(
        &cfg.world_url,
        &room,
        &access,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 403,
        "scenario 8: old JWT token issue want 403, got {code}"
    );
    ensure!(
        err.as_deref() == Some("tos_reconsent_required"),
        "scenario 8: want tos_reconsent_required, got {err:?}"
    );

    // Showing B alone must not mint tokens (no auto-accept). Re-login must still carry A.
    let shown_b = fetch_tos(&cfg.auth_url, &access)?;
    ensure!(
        shown_b.tos_version == version_b,
        "scenario 8: GET /tos did not show B"
    );
    let access_after_show = login(&cfg.auth_url, &user, &cfg.password)?;
    let claim_after_show = peek_claim(&access_after_show, "tos_version")?;
    ensure!(
        claim_after_show == shown_a.tos_version,
        "scenario 8: re-login after showing B carries {claim_after_show}, want {}",
        shown_a.tos_version
    );
    let (code, _) = token_status(
        &cfg.world_url,
        &room,
        &access_after_show,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 403,
        "scenario 8: token issue succeeded before accepting B ({code})"
    );

    // Clip-less report still works under reconsent wait (completion condition 8).
    let rid = format!("tos-report-{suffix}");
    match submit_empty_report(&cfg.world_url, &access, &room, &target_sub, &rid)? {
        ReportOutcome::Created(r) if !r.has_clip => {}
        ReportOutcome::Created(_) => bail!("scenario 8: empty report stored a clip"),
        ReportOutcome::Refused(code, err) => {
            bail!("scenario 8: empty report refused during reconsent ({code} {err})")
        }
    }

    // Explicit accept of B → new JWT → tokens work again.
    let (code, _, new_access) = post_tos(&cfg.auth_url, &access, &version_b)?;
    ensure!(
        code == 200 || code == 201,
        "scenario 8: accept B want 2xx, got {code}"
    );
    let new_access = new_access.context("scenario 8: accept B without access_token")?;
    let (code, _) = token_status(
        &cfg.world_url,
        &room,
        &new_access,
        &signer.verifying_key().to_bytes(),
    )?;
    ensure!(
        code == 200 || code == 201,
        "scenario 8: token issue after accept B failed ({code})"
    );

    // Explicit restore must succeed for a green run; mark done so Drop does not recreate again.
    restore_builtin_tos(cfg)?;
    restored.store(true, Ordering::Release);
    let alice_access = login(&cfg.auth_url, "alice", &cfg.password)?;
    let info = fetch_tos(&cfg.auth_url, &alice_access)?;
    ensure!(
        info.tos_version == "2026-07-03",
        "scenario 8: built-in ToS not restored (got {})",
        info.tos_version
    );
    log::info!("scenario 8 ok: stale→409 B, tokens 403, empty report ok, accept B remints");
    Ok(())
}

fn restore_builtin_tos(cfg: &Config) -> Result<()> {
    log::info!("scenario 8: restoring built-in ToS on auth/world …");
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "auth"])?;
        cmd.env("TOS_VERSION", "");
        cmd.env("TOS_URL", "");
        let status = cmd.status().context("restore auth tos")?;
        ensure!(status.success(), "restore auth failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.auth_url.trim_end_matches('/')),
        "auth",
        Duration::from_secs(180),
    )?;
    {
        let mut cmd = compose_cmd(&["up", "-d", "--force-recreate", "--no-deps", "world"])?;
        cmd.env("WORLD_REQUIRED_TOS_VERSION", "");
        cmd.env("TOS_VERSION", "");
        cmd.env("TOS_URL", "");
        let status = cmd.status().context("restore world tos")?;
        ensure!(status.success(), "restore world failed ({status})");
    }
    wait_http_ok(
        &format!("{}/ready", cfg.world_url.trim_end_matches('/')),
        "world",
        Duration::from_secs(180),
    )?;
    Ok(())
}

fn register_user(auth_url: &str, user: &str, password: &str) -> Result<()> {
    let base = auth_url.trim_end_matches('/');
    // Seed-compatible shape used by hermetic stacks; birthday → adult.
    match ureq::post(&format!("{base}/api/v1/auth/register"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(30))
        .send_json(serde_json::json!({
            "username": user,
            "email": format!("{user}@example.com"),
            "password": password,
            "birthday": "1990-01-01",
            "tos_agreed": true,
        })) {
        Ok(_) | Err(ureq::Error::Status(409, _)) => Ok(()),
        Err(err) => Err(err).context(format!("register {user}")),
    }
}
