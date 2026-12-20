//! Playback reopen watchdog (`OutputWatch`), Relay health watch (`RelayWatch`), and 1 Hz voice
//! maintenance.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use alchemy_audio_io::backend::{DeviceEvent, DeviceSelector, OutputHealth};
use alchemy_audio_io::engine::{StreamState, VoiceIo};
use alchemy_audio_io::error::Direction;
use alchemy_audio_io::gate::{BlockReason, GateState};
use zenoh::Wait;

use crate::audio_env::VoiceEnv;
use crate::audio_rx::RxPipeline;
use crate::voice_control::{
    DeviceRow, DeviceSelectRequest, DeviceSnapshot, TransmitHaltNotice, MAX_DEVICE_ROWS,
};

/// First wait after a playback reopen attempt; doubles per attempt up to [`REOPEN_BACKOFF_MAX`].
pub(super) const REOPEN_BACKOFF_MIN: Duration = Duration::from_secs(1);
pub(super) const REOPEN_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A reopened stream resets the backoff only after it stayed up this long, so a stream that
/// opens fine and dies again at once cannot make the thread reopen it in a tight loop.
pub(super) const REOPEN_STABLE: Duration = Duration::from_secs(30);
/// Minimum spacing of the "playback counters moved" status line.
const STATUS_LOG_INTERVAL: Duration = Duration::from_secs(30);

pub(super) fn publish_self_mic_from_io(env: &dyn VoiceEnv, io: &VoiceIo) {
    let gate = io.gate_state();
    let gate_open = matches!(gate, GateState::Open);
    // RelayLost is a policy mute with TransmitHaltNotice — keep SelfMicState::Muted so the
    // Mic button stays an unmute affordance (#526). Device / permission faults stay Unavailable.
    let unavailable = match gate {
        GateState::Closed(BlockReason::InputDeviceLost)
        | GateState::Closed(BlockReason::PermissionDenied)
        | GateState::Closed(BlockReason::NoInputDevice) => true,
        _ => !io.input_state().is_active() && !env.control().mic_muted(),
    };
    env.control()
        .publish_self_mic(gate_open, unavailable, env.control().local_speaking());
}

fn to_device_selector(req: DeviceSelectRequest) -> DeviceSelector {
    match req {
        DeviceSelectRequest::Default => DeviceSelector::Default,
        DeviceSelectRequest::ById(id) => DeviceSelector::ById(id),
    }
}

fn refresh_device_snapshot(env: &dyn VoiceEnv, io: &mut VoiceIo) {
    let Ok(list) = io.list_devices() else {
        return;
    };
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for d in list {
        let row = DeviceRow {
            id: d.id,
            name: d.name,
            is_default: d.is_default,
        };
        match d.direction {
            Direction::Input if inputs.len() < MAX_DEVICE_ROWS => inputs.push(row),
            Direction::Output if outputs.len() < MAX_DEVICE_ROWS => outputs.push(row),
            _ => {}
        }
    }
    let selected_input_id = match io.input_state() {
        StreamState::Active(info) => Some(info.device_id.clone()),
        _ => None,
    };
    let selected_output_id = match io.output_state() {
        StreamState::Active(info) => Some(info.device_id.clone()),
        _ => None,
    };
    env.control().publish_devices(DeviceSnapshot {
        inputs,
        outputs,
        selected_input_id,
        selected_output_id,
        mic_test: io.mic_test(),
        ..DeviceSnapshot::default()
    });
}

/// Keeps playback alive and visible (#497). Owned by the voice thread.
///
/// Guarantees: a lost or unavailable playback stream is reopened (the first attempt at once,
/// then with exponential backoff up to [`REOPEN_BACKOFF_MAX`], also between reopens that
/// succeed but do not last, see [`REOPEN_STABLE`]); loss is logged at WARN where it is noticed
/// (with the dead stream's counters), a failed first reopen at WARN, a reopen at INFO; while
/// playback is up, moved xrun / transient-error counters are logged at most once per
/// [`STATUS_LOG_INTERVAL`].
///
/// Non-guarantees: that a reopen succeeds (no device, host down), that audio queued for the lost
/// stream is replayed (it is dropped), and capture recovery: a lost microphone is only logged,
/// because reopening it needs a new explicit transmit approval ([`VoiceIo::reopen_input`]).
pub(super) struct OutputWatch {
    /// Reopen attempts since playback last stayed up for [`REOPEN_STABLE`].
    pub(super) attempts: u32,
    next_try: Instant,
    pub(super) reopened: u64,
    /// When the last successful reopen happened, until it counted as stable.
    up_since: Option<Instant>,
    logged: OutputHealth,
    /// The value of `reopened` when the stream `logged` belongs to was opened.
    logged_generation: u64,
    next_status: Instant,
}

impl OutputWatch {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            attempts: 0,
            next_try: now,
            reopened: 0,
            up_since: None,
            logged: OutputHealth::default(),
            logged_generation: 0,
            next_status: now,
        }
    }

    /// Wait after attempt number `attempts` (1 = the first): 1 s, 2 s, 4 s, … up to the maximum.
    pub(super) fn backoff(attempts: u32) -> Duration {
        REOPEN_BACKOFF_MIN
            .saturating_mul(1u32 << attempts.saturating_sub(1).min(5))
            .min(REOPEN_BACKOFF_MAX)
    }

    /// Reopen playback when it is down and its retry time has come (maintenance tick).
    pub(super) fn recover(&mut self, io: &mut VoiceIo, now: Instant) {
        if io.output_state().is_active() {
            if self
                .up_since
                .is_some_and(|t| now.saturating_duration_since(t) >= REOPEN_STABLE)
            {
                self.attempts = 0;
                self.up_since = None;
                self.next_try = now;
            }
            return;
        }
        self.up_since = None;
        if now < self.next_try {
            return;
        }
        self.attempts += 1;
        self.next_try = now + Self::backoff(self.attempts);
        match io.reopen_output() {
            Ok(()) => {
                self.reopened += 1;
                self.up_since = Some(now);
                log::info!(
                    "voice io: playback stream reopened (output_active=true reopened={})",
                    self.reopened
                );
            }
            Err(err) => {
                // The first failure is the news; the retries every <= 30 s are not.
                if self.attempts == 1 {
                    log::warn!("voice io: playback reopen failed ({err}); will keep retrying");
                } else {
                    log::debug!(
                        "voice io: playback reopen failed ({err}); attempt {}",
                        self.attempts
                    );
                }
            }
        }
    }

    /// Log the playback counters when they moved (at most once per [`STATUS_LOG_INTERVAL`]).
    pub(super) fn log_status(&mut self, io: &VoiceIo, now: Instant) {
        let health = io.output_health();
        // A reopened stream counts from zero again: that is a new baseline, not news.
        if self.logged_generation != self.reopened {
            self.logged = OutputHealth::default();
            self.logged_generation = self.reopened;
        }
        let moved = health.xruns > self.logged.xruns
            || health.transient_errors > self.logged.transient_errors;
        if !io.output_state().is_active() || !moved || now < self.next_status {
            return;
        }
        self.logged = health;
        self.next_status = now + STATUS_LOG_INTERVAL;
        log::info!(
            "voice io: output_active=true xruns={} transient_errors={} reopened={}",
            health.xruns,
            health.transient_errors,
            self.reopened
        );
    }
}

/// Tracks Relay sightings so an empty `routers_zid` mutes a live mic (x0154 Phase 2b / #526).
///
/// Peer-mode unit tests never see a router (`routers_zid` stays empty): we must **not** mute
/// until a router was observed at least once (WAN client / Compose path).
#[derive(Debug, Default)]
pub(super) struct RelayWatch {
    seen_router: bool,
}

impl RelayWatch {
    /// Poll `routers_zid`. Empty **after** a prior sighting ⇒ mute + close the transmit gate.
    /// Non-empty while [`TransmitHaltNotice::RelayLost`] (empty sample **or** live put failure)
    /// ⇒ [`crate::voice_control::VoiceControl::on_relay_restored`] (UI only; no auto-send). Never
    /// opens a peer link. Sub-tick flaps with no empty sample are a non-guarantee.
    pub(super) fn poll(&mut self, session: &zenoh::Session, env: &dyn VoiceEnv, io: &mut VoiceIo) {
        let routers = session.info().routers_zid().wait().count();
        if routers > 0 {
            self.seen_router = true;
            // Covers routers_zid empty→back and put-Failed while routers stayed visible (#526).
            if env.control().transmit_halt_notice() == TransmitHaltNotice::RelayLost {
                env.control().on_relay_restored();
                log::warn!("voice: Relay routers_zid restored — unmute + approve to resume send");
            }
            return;
        }
        if !self.seen_router {
            return;
        }
        let notice = env.control().transmit_halt_notice();
        // Re-empty after RelayRestored must refresh the notice (do not leave "Relay is back").
        let need_halt = !env.control().mic_muted()
            || io.send_control(false).gate_closed.is_none()
            || notice == TransmitHaltNotice::RelayRestored;
        if need_halt {
            env.control().on_relay_lost();
            io.revoke_transmit(BlockReason::RelayLost);
            log::warn!(
                "voice: Relay routers_zid empty — mic muted, transmit gate closed until re-approve"
            );
        }
    }
}

pub(super) fn maintenance(
    env: &dyn VoiceEnv,
    rx: &Mutex<RxPipeline>,
    io: &mut VoiceIo,
    output: &mut OutputWatch,
    session_watch: Option<&zenoh::Session>,
    relay: &mut RelayWatch,
) {
    let (mut output_lost, mut input_lost) = (false, false);
    for ev in io.service() {
        match ev {
            DeviceEvent::OutputLost => output_lost = true,
            DeviceEvent::InputLost => input_lost = true,
            _ => {}
        }
    }
    // Playback loss used to be silent: listeners just heard nothing (#497).
    if output_lost {
        let h = io.output_health();
        log::warn!(
            "voice io: playback stream lost (xruns={} transient_errors={})",
            h.xruns,
            h.transient_errors
        );
    }
    if input_lost {
        log::warn!("voice io: capture stream lost");
        env.control().release_ptt();
        env.control().set_mic_muted(true);
    }
    let mut need_devices = env.control().take_device_refresh();
    if let Some(req) = env.control().take_pending_input() {
        let prefer_default = matches!(req, DeviceSelectRequest::Default);
        match io.select_input(to_device_selector(req)) {
            Ok(()) => env.control().set_prefer_default_input(prefer_default),
            Err(err) => log::warn!("voice: select_input failed: {err}"),
        }
        // Gate closes on input change; Toggle and Hold must both re-unmute explicitly.
        env.control().release_ptt();
        env.control().set_mic_muted(true);
        need_devices = true;
    }
    if let Some(req) = env.control().take_pending_output() {
        let prefer_default = matches!(req, DeviceSelectRequest::Default);
        match io.select_output(to_device_selector(req)) {
            Ok(()) => env.control().set_prefer_default_output(prefer_default),
            Err(err) => log::warn!("voice: select_output failed: {err}"),
        }
        need_devices = true;
    }
    // `list_devices` is not real-time safe — only when Settings asked or after a select.
    if need_devices {
        refresh_device_snapshot(env, io);
    }
    if let Some(session) = session_watch {
        relay.poll(session, env, io);
    }
    let now = Instant::now();
    output.recover(io, now);
    rx.lock().unwrap_or_else(|p| p.into_inner()).gc(env, now);
    env.ring()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .prune(now);
    publish_self_mic_from_io(env, io);
}
