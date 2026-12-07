//! x0154 Phase 2a: Compose WAN voice E2E probe — no GUI, real mTLS zenohd + world + auth.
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
//!
//! Non-guarantees: Presence / host-server (peer session keys come from the issuance the probe
//! performed itself — Presence delivery is a non-guarantee of the voice bus), latency or loss
//! under WAN conditions (Phase 2c), Relay disconnect / key-epoch switch (Phase 2b), real devices,
//! playback *content* (only that audio reached the device).
//!
//! Configuration (environment): `AUTH_URL`, `WORLD_URL`, `ZENOH_CONNECT` (`tls/…`),
//! `ZENOH_TLS_ROOT_CA` (required by `zenoh-connect` for TLS), `VOICE_ROOM_ID` (default `wanv`),
//! `AUTH_PASSWORD`, `VOICE_E2E_AUDIT_FILE`, `E2E_TIMEOUT_SECS`, `RUST_LOG`.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::env;
use std::io::Write as _;
use std::path::{Path, PathBuf};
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

fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

fn client_time_ms() -> u64 {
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

fn login(auth_url: &str, user: &str, password: &str) -> Result<String> {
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

fn create_room(world_url: &str, access: &str, room_id: &str) -> Result<()> {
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
}

/// [`VoiceEnv`] of one probe participant: always armed for its issued room / key; peers are the
/// other participants' issued session keys.
struct ProbeEnv {
    sub: String,
    signer: SigningKey,
    room_id: Arc<str>,
    wire_cap: Arc<str>,
    room_key: Arc<[u8; ROOM_KEY_LEN]>,
    epoch: u64,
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
            room_key: Arc::new(p.room_key),
            epoch: p.epoch,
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
}

impl VoiceEnv for ProbeEnv {
    fn fingerprint(&self) -> VoiceFingerprint {
        VoiceFingerprint {
            armed: true,
            generation: 1,
            host_generation: 1,
            epoch: self.epoch,
            session_pub: self.signer.verifying_key().to_bytes(),
        }
    }

    fn session(&self) -> Option<Arc<VoiceSession>> {
        Some(Arc::new(VoiceSession {
            fp: self.fingerprint(),
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
            room_key: Arc::clone(&self.room_key),
            epoch: self.epoch,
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
    }
}

/// One logged-in user holding a guest Room Token (+ world-issued mTLS identity when `pems`).
struct Participant {
    name: &'static str,
    access: String,
    sub: String,
    signer: SigningKey,
    room_id: String,
    wire_cap: String,
    room_key: [u8; ROOM_KEY_LEN],
    epoch: u64,
    token: String,
    allow_p2p: bool,
    pems: Option<TempPems>,
}

impl Participant {
    fn join(cfg: &Config, name: &'static str, with_mtls: bool) -> Result<Self> {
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
            name,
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

    fn session_pub(&self) -> [u8; PUBLIC_KEY_LENGTH] {
        self.signer.verifying_key().to_bytes()
    }

    fn open_zenoh(&self, endpoint: &str) -> Result<zenoh::Session> {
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
    fn envelope(&self, key_sub: &str, seq: u64, payload: &[u8]) -> Result<Vec<u8>> {
        let mut frame = AudioFrame {
            seq,
            capture_tick: seq,
            timestamp_ms: client_time_ms(),
            codec: AudioCodec::Opus as i32,
            payload: payload.to_vec(),
            sig: Vec::new(),
        };
        sign_audio_frame(&self.signer, &self.room_id, key_sub, self.epoch, &mut frame)
            .map_err(|e| anyhow!("sign frame: {e:?}"))?;
        wire_aead::seal(
            &self.room_key,
            &self.room_id,
            self.epoch,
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
        let key = audio_key(&self.room_id, &self.wire_cap, key_sub);
        for i in 0..n {
            let seq = first_seq + i;
            let env = self.envelope(key_sub, seq, &packets[seq as usize % packets.len()])?;
            session
                .put(key.as_str(), env)
                .wait()
                .map_err(|e| anyhow!("{}: put audio: {e}", self.name))?;
            thread::sleep(TICK);
        }
        Ok(())
    }
}

// ---- probe ---------------------------------------------------------------------------------

struct Config {
    auth_url: String,
    world_url: String,
    zenoh_connect: String,
    room_id: String,
    password: String,
    timeout: Duration,
    audit_file: Option<PathBuf>,
}

impl Config {
    fn from_env() -> Result<Self> {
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
    let cfg = Config::from_env()?;
    log::info!(
        "voice-e2e-probe (x0154 2a): zenoh={} room={}",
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

    env_a.voice.on_room_left();
    env_b.voice.on_room_left();
    for s in [sa, sb, sc] {
        let _ = s.close().wait();
    }
    log::info!("voice-e2e-probe: ok (hear + spoof + minor/audit + report + mute)");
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
