//! Non-blocking local `ai-server` stdio child process lifecycle and reaping (s-998).
//!
//! # Guarantees
//! - Spawns no child process on construction; spawns only on explicit `send_explain`
//!   using a fixed distribution-configured [`AiProcessCommand`] (never chosen from
//!   prompts, models, or world data).
//! - All UI/main-thread operations (`send_explain`, `send_cancel`, `shutdown`,
//!   `try_recv_event`) are non-blocking so slow responses or stop failures never stall
//!   normal client interaction.
//! - On `shutdown`, closes child stdin (EOF), waits briefly for graceful exit, and
//!   falls back to `kill()` + `wait()` on a background thread so no orphan child lingers.
//!
//! # Non-guarantees
//! - Automatic restart or automatic retry of failed requests.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::box_row::{encode_propose_box_row_request, BoxRowProposalId};
use super::observe::ApprovedExplainPayload;
use super::wire::{
    decode_response, encode_cancel_request, encode_explain_request, encode_frame, read_frame,
    valid_request_id, AiServerResponse, WireError,
};

const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(250);
const GRACEFUL_EXIT_POLL: Duration = Duration::from_millis(10);

/// Fixed distribution-configured command used to launch the local `ai-server` Mock process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiProcessCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub current_dir: Option<PathBuf>,
}

impl AiProcessCommand {
    /// Reads the fixed local `ai-server` command from distribution environment configuration.
    ///
    /// Checks `ALCHEMY_AI_SERVER_BIN` / `ALCHEMY_AI_SERVER_ARGS` first, falling back to
    /// `ALCHEMY_AI_MOCK_BIN` / `ALCHEMY_AI_MOCK_ARGS` for s-998 compatibility.
    /// Returns `None` when unconfigured (fail-closed: never auto-discovers binaries or models).
    pub fn from_fixed_env() -> Option<Self> {
        let (program_raw, args_key) = match std::env::var_os("ALCHEMY_AI_SERVER_BIN") {
            Some(v) if !v.is_empty() => (v, "ALCHEMY_AI_SERVER_ARGS"),
            _ => (
                std::env::var_os("ALCHEMY_AI_MOCK_BIN")?,
                "ALCHEMY_AI_MOCK_ARGS",
            ),
        };
        if program_raw.to_str().is_some_and(|s| s.trim().is_empty()) || program_raw.is_empty() {
            return None;
        }
        let args = std::env::var(args_key)
            .ok()
            .map(|raw| {
                raw.split_whitespace()
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Some(Self {
            program: PathBuf::from(program_raw),
            args,
            current_dir: None,
        })
    }
}

/// Asynchronous events emitted from the local AI transport back to the controller.
#[derive(Clone, Debug, PartialEq)]
pub enum AiTransportEvent {
    Response(AiServerResponse),
    /// Response failed schema, candidate allowlist, or free-form/command rejection checks.
    InvalidResponse(String),
    TransportError(String),
    ProcessExited,
}

/// Abstraction over the local AI transport (production stdio child worker or deterministic test stub).
pub trait AiTransport: Send {
    /// Sends an approved explain payload with an opaque `request_id` without blocking the caller.
    fn send_explain(
        &mut self,
        request_id: String,
        payload: ApprovedExplainPayload,
    ) -> Result<(), String>;

    /// Sends an approved `propose_box_row` payload with an opaque `request_id` without blocking.
    fn send_propose_box_row(
        &mut self,
        request_id: String,
        proposal_id: BoxRowProposalId,
    ) -> Result<(), String>;

    /// Sends a best-effort cancel request for `target_request_id` without blocking the caller.
    fn send_cancel(&mut self, cancel_request_id: String, target_request_id: String);

    /// Stops any active child process and reaps it off the UI thread without blocking.
    fn shutdown(&mut self);

    /// Drains one pending event if available without blocking.
    fn try_recv_event(&mut self) -> Option<AiTransportEvent>;

    /// Returns true if a child process is currently active or starting.
    fn is_running(&self) -> bool;
}

enum WorkerCommand {
    WriteFrame(Vec<u8>),
    Shutdown,
}

struct ActiveWorker {
    cmd_tx: Sender<WorkerCommand>,
    event_rx: Receiver<AiTransportEvent>,
    running: Arc<AtomicBool>,
    #[cfg(test)]
    reaped: Arc<AtomicBool>,
    // Detached/reaped on background thread so shutdown never blocks UI.
    _supervisor: Option<JoinHandle<()>>,
}

/// Production non-blocking stdio transport managing a single local `ai-server` child process.
pub struct StdioAiTransport {
    command: Option<AiProcessCommand>,
    active: Option<ActiveWorker>,
    #[cfg(test)]
    last_reaped: Option<Arc<AtomicBool>>,
}

impl StdioAiTransport {
    /// Creates an idle transport with no child process spawned.
    pub fn new(command: Option<AiProcessCommand>) -> Self {
        Self {
            command,
            active: None,
            #[cfg(test)]
            last_reaped: None,
        }
    }

    #[cfg(test)]
    pub(super) fn last_reap_flag(&self) -> Option<Arc<AtomicBool>> {
        self.last_reaped.clone()
    }

    fn ensure_worker(&mut self) -> Result<&mut ActiveWorker, String> {
        let needs_spawn = match &self.active {
            Some(worker) => !worker.running.load(Ordering::Acquire),
            None => true,
        };
        if needs_spawn {
            self.shutdown();
            let spec = self.command.clone().ok_or_else(|| {
                "local AI server executable is not configured in distribution settings".to_string()
            })?;
            let worker = spawn_worker(spec)?;
            #[cfg(test)]
            {
                self.last_reaped = Some(Arc::clone(&worker.reaped));
            }
            self.active = Some(worker);
        }
        self.active
            .as_mut()
            .ok_or_else(|| "failed to initialize AI worker".to_string())
    }
}

impl Drop for StdioAiTransport {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl AiTransport for StdioAiTransport {
    fn send_explain(
        &mut self,
        request_id: String,
        payload: ApprovedExplainPayload,
    ) -> Result<(), String> {
        let json = encode_explain_request(&request_id, &payload).map_err(|e| e.to_string())?;
        let frame = encode_frame(&json).map_err(|e| e.to_string())?;
        let worker = self.ensure_worker()?;
        worker
            .cmd_tx
            .send(WorkerCommand::WriteFrame(frame))
            .map_err(|_| "local AI worker channel closed".to_string())
    }

    fn send_propose_box_row(
        &mut self,
        request_id: String,
        proposal_id: BoxRowProposalId,
    ) -> Result<(), String> {
        if !valid_request_id(&request_id) {
            return Err(WireError::InvalidRequestId.to_string());
        }
        let json =
            encode_propose_box_row_request(&request_id, proposal_id).map_err(|e| e.to_string())?;
        let frame = encode_frame(&json).map_err(|e| e.to_string())?;
        let worker = self.ensure_worker()?;
        worker
            .cmd_tx
            .send(WorkerCommand::WriteFrame(frame))
            .map_err(|_| "local AI worker channel closed".to_string())
    }

    fn send_cancel(&mut self, cancel_request_id: String, target_request_id: String) {
        let Some(worker) = self.active.as_ref() else {
            return;
        };
        if !worker.running.load(Ordering::Acquire) {
            return;
        }
        if let Ok(json) = encode_cancel_request(&cancel_request_id, &target_request_id) {
            if let Ok(frame) = encode_frame(&json) {
                let _ = worker.cmd_tx.send(WorkerCommand::WriteFrame(frame));
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(worker) = self.active.take() {
            let _ = worker.cmd_tx.send(WorkerCommand::Shutdown);
            // Intentionally do NOT join `_supervisor` on the UI thread; the supervisor thread
            // closes stdin, kills if needed, reaps `Child::wait()`, and exits cleanly.
        }
    }

    fn try_recv_event(&mut self) -> Option<AiTransportEvent> {
        let event = self.active.as_ref()?.event_rx.try_recv().ok()?;
        if matches!(event, AiTransportEvent::ProcessExited) {
            if let Some(worker) = &self.active {
                worker.running.store(false, Ordering::Release);
            }
        }
        Some(event)
    }

    fn is_running(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|w| w.running.load(Ordering::Acquire))
    }
}

fn spawn_worker(spec: AiProcessCommand) -> Result<ActiveWorker, String> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if let Some(dir) = &spec.current_dir {
        cmd.current_dir(dir);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn local AI server process: {e}"))?;

    let stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            reap_child_process(&mut child);
            return Err("failed to capture local AI stdin".to_string());
        }
    };
    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            drop(stdin);
            reap_child_process(&mut child);
            return Err("failed to capture local AI stdout".to_string());
        }
    };

    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
    let (event_tx, event_rx) = mpsc::channel::<AiTransportEvent>();
    let running = Arc::new(AtomicBool::new(true));
    let reaped = Arc::new(AtomicBool::new(false));

    let reader_tx = event_tx.clone();
    let reader_cmd_tx = cmd_tx.clone();
    let reader_running = Arc::clone(&running);
    let reader_spawn = thread::Builder::new()
        .name("ai-server-stdout".into())
        .spawn(move || {
            let mut reader = stdout;
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(payload)) => match decode_response(&payload) {
                        Ok(resp) => {
                            if reader_tx.send(AiTransportEvent::Response(resp)).is_err() {
                                break;
                            }
                        }
                        Err(WireError::InvalidResponse(msg)) => {
                            let _ = reader_tx.send(AiTransportEvent::InvalidResponse(msg));
                            break;
                        }
                        Err(err) => {
                            let _ =
                                reader_tx.send(AiTransportEvent::TransportError(err.to_string()));
                            break;
                        }
                    },
                    Ok(None) => break,
                    Err(err) => {
                        let _ = reader_tx.send(AiTransportEvent::TransportError(err.to_string()));
                        break;
                    }
                }
            }
            reader_running.store(false, Ordering::Release);
            // Signal supervisor immediately so a broken/errored child is always reaped
            // and a single ProcessExited event is emitted by the supervisor.
            let _ = reader_cmd_tx.send(WorkerCommand::Shutdown);
        });
    if let Err(err) = reader_spawn {
        drop(stdin);
        reap_child_process(&mut child);
        return Err(format!("failed to spawn AI stdout reader thread: {err}"));
    }

    let sup_running = Arc::clone(&running);
    let sup_reaped = Arc::clone(&reaped);
    let guarded_child = ChildReapGuard {
        stdin: Some(stdin),
        child: Some(child),
    };
    let sup_handle = thread::Builder::new()
        .name("ai-server-supervisor".into())
        .spawn(move || {
            run_supervisor_loop(guarded_child, cmd_rx, event_tx, sup_running, sup_reaped);
        });
    let supervisor = match sup_handle {
        Ok(h) => Some(h),
        Err(err) => {
            // `guarded_child` drops stdin first (EOF) then reaps the OS child cleanly.
            return Err(format!("failed to spawn AI supervisor thread: {err}"));
        }
    };

    Ok(ActiveWorker {
        cmd_tx,
        event_rx,
        running,
        #[cfg(test)]
        reaped,
        _supervisor: supervisor,
    })
}

struct ChildReapGuard {
    stdin: Option<std::process::ChildStdin>,
    child: Option<Child>,
}

impl Drop for ChildReapGuard {
    fn drop(&mut self) {
        // Always close stdin BEFORE reaping so the child observes EOF immediately.
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            reap_child_process(&mut child);
        }
    }
}

fn run_supervisor_loop(
    mut guarded_child: ChildReapGuard,
    cmd_rx: Receiver<WorkerCommand>,
    event_tx: Sender<AiTransportEvent>,
    running: Arc<AtomicBool>,
    reaped: Arc<AtomicBool>,
) {
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            WorkerCommand::WriteFrame(frame) => {
                if let Some(writer) = guarded_child.stdin.as_mut() {
                    if let Err(err) = writer.write_all(&frame).and_then(|()| writer.flush()) {
                        let _ = event_tx.send(AiTransportEvent::TransportError(format!(
                            "write to local AI server failed: {err}"
                        )));
                        break;
                    }
                } else {
                    break;
                }
            }
            WorkerCommand::Shutdown => {
                break;
            }
        }
    }

    // Close stdin first to signal clean EOF to `ai-server`.
    drop(guarded_child.stdin.take());
    if let Some(mut child) = guarded_child.child.take() {
        reap_child_process(&mut child);
    }
    reaped.store(true, Ordering::Release);
    running.store(false, Ordering::Release);
    let _ = event_tx.send(AiTransportEvent::ProcessExited);
}

fn reap_child_process(child: &mut Child) {
    let deadline = Instant::now() + GRACEFUL_EXIT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(GRACEFUL_EXIT_POLL);
            }
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
