//! Parent-side supervised pipe: BOOTSTRAP / READY / SHUTDOWN / AUTH_PUSH / KICK_EVICT.

use alchemy_protocol::host_ipc::{
    auth_push_line, bootstrap_line, kick_evict_line, read_ipc_line, shutdown_line, PIPE_READY_LINE,
};
use anyhow::{bail, Context, Result};
use std::io::{BufReader, Read, Write};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const READY_TIMEOUT: Duration = Duration::from_secs(180);
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// Duplex pipe to a supervised host. Stdout lines arrive on a reader thread.
pub(super) struct HostPipeIpc {
    stdin: Mutex<Box<dyn Write + Send>>,
    replies: Mutex<Receiver<std::result::Result<String, String>>>,
    /// Serializes a full request/response so AUTH_PUSH and KICK_EVICT cannot swap `OK`s.
    rpc: Mutex<()>,
    /// Set after timeout, close, or a non-`OK` reply so a late `OK` cannot satisfy the next RPC.
    desynced: AtomicBool,
    reply_timeout: Duration,
}

impl HostPipeIpc {
    pub(super) fn start(stdin: ChildStdin, stdout: ChildStdout) -> Self {
        Self::start_io(stdin, stdout, REPLY_TIMEOUT)
    }

    pub(super) fn start_io<W, R>(stdin: W, stdout: R, reply_timeout: Duration) -> Self
    where
        W: Write + Send + 'static,
        R: Read + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("host-pipe-read".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_ipc_line(&mut reader) {
                        Ok(None) => {
                            let _ = tx.send(Err("host pipe stdout closed".into()));
                            break;
                        }
                        Ok(Some(line)) => {
                            if tx.send(Ok(line)).is_err() {
                                break;
                            }
                        }
                        Err(err) => {
                            let _ = tx.send(Err(format!("host pipe read: {err}")));
                            break;
                        }
                    }
                }
            });
        Self {
            stdin: Mutex::new(Box::new(stdin)),
            replies: Mutex::new(rx),
            rpc: Mutex::new(()),
            desynced: AtomicBool::new(false),
            reply_timeout,
        }
    }

    pub(super) fn write_bootstrap(&self, token: &str, broker: Option<(u64, &str)>) -> Result<()> {
        if let Some((expires_in, jwt)) = broker {
            if jwt.chars().any(char::is_whitespace) {
                bail!("ParentBroker JWT must not contain whitespace");
            }
            if expires_in == 0 {
                bail!("ParentBroker expires_in must be ≥ 1");
            }
        }
        let _rpc = self
            .rpc
            .lock()
            .map_err(|_| anyhow::anyhow!("host pipe rpc mutex poisoned"))?;
        self.ensure_synced()?;
        self.write_line(&bootstrap_line(token, broker))
    }

    pub(super) fn wait_ready(
        &self,
        cancel: &AtomicBool,
        mut try_wait_host: impl FnMut() -> Result<Option<std::process::ExitStatus>>,
    ) -> Result<()> {
        let start = Instant::now();
        while start.elapsed() < READY_TIMEOUT {
            if cancel.load(Ordering::SeqCst) {
                bail!("shutdown requested while waiting for host ready");
            }
            if let Some(status) = try_wait_host()? {
                bail!("{}", super::spawn::host_exit_message(status));
            }
            match self.recv_line(Duration::from_millis(200)) {
                Ok(line) if line.trim() == PIPE_READY_LINE => return Ok(()),
                Ok(line) => {
                    log::warn!(
                        "host pipe: unexpected line before READY (len={})",
                        line.len()
                    );
                }
                Err(RecvWait::Timeout) => {}
                Err(RecvWait::Closed(msg)) => {
                    self.mark_desynced();
                    bail!("{msg}");
                }
            }
        }
        self.mark_desynced();
        bail!("timed out waiting for supervised host READY on pipe")
    }

    /// Write `SHUTDOWN` even after a timed-out or unexpected reply.
    ///
    /// SHUTDOWN has no reply line, so a desynced stdout cannot make the parent
    /// mis-attribute a later `OK`. AUTH_PUSH / KICK_EVICT stay refused until restart.
    pub(super) fn request_shutdown(&self, token: &str) -> Result<()> {
        let _rpc = self
            .rpc
            .lock()
            .map_err(|_| anyhow::anyhow!("host pipe rpc mutex poisoned"))?;
        self.write_line(&shutdown_line(token))
    }

    pub(super) fn is_desynced(&self) -> bool {
        self.desynced.load(Ordering::SeqCst)
    }

    pub(super) fn request_auth_push(
        &self,
        token: &str,
        expires_in: u64,
        access_jwt: &str,
    ) -> Result<()> {
        let _rpc = self
            .rpc
            .lock()
            .map_err(|_| anyhow::anyhow!("host pipe rpc mutex poisoned"))?;
        self.ensure_synced()?;
        self.write_line(&auth_push_line(token, expires_in, access_jwt))?;
        self.expect_ok("AUTH_PUSH")
    }

    pub(super) fn request_kick_evict(&self, token: &str, sub: &str) -> Result<()> {
        let _rpc = self
            .rpc
            .lock()
            .map_err(|_| anyhow::anyhow!("host pipe rpc mutex poisoned"))?;
        self.ensure_synced()?;
        self.write_line(&kick_evict_line(token, sub))?;
        self.expect_ok("KICK_EVICT")
    }

    fn expect_ok(&self, op: &str) -> Result<()> {
        match self.recv_line(self.reply_timeout) {
            Ok(line) if line.trim() == "OK" => Ok(()),
            Ok(line) => {
                // Fail-closed: an extra/ERR line means a later `OK` must not satisfy
                // the next AUTH_PUSH / KICK_EVICT (no request id on the wire).
                self.mark_desynced();
                bail!("{op} reply not OK (len={})", line.len())
            }
            Err(RecvWait::Timeout) => {
                self.mark_desynced();
                bail!("{op} timed out waiting for OK")
            }
            Err(RecvWait::Closed(msg)) => {
                self.mark_desynced();
                bail!("{msg}")
            }
        }
    }

    fn ensure_synced(&self) -> Result<()> {
        if self.desynced.load(Ordering::SeqCst) {
            bail!("host pipe IPC desynchronized after a timed-out, closed, or unexpected reply");
        }
        Ok(())
    }

    fn mark_desynced(&self) {
        self.desynced.store(true, Ordering::SeqCst);
        self.drain_replies();
    }

    fn drain_replies(&self) {
        let Ok(rx) = self.replies.lock() else {
            return;
        };
        while rx.try_recv().is_ok() {}
    }

    fn write_line(&self, line: &str) -> Result<()> {
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("host pipe stdin mutex poisoned"))?;
        stdin
            .write_all(line.as_bytes())
            .context("write host pipe")?;
        stdin.flush().context("flush host pipe")?;
        Ok(())
    }

    fn recv_line(&self, timeout: Duration) -> std::result::Result<String, RecvWait> {
        let rx = self
            .replies
            .lock()
            .map_err(|_| RecvWait::Closed("host pipe replies mutex poisoned".into()))?;
        match rx.recv_timeout(timeout) {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(msg)) => Err(RecvWait::Closed(msg)),
            Err(RecvTimeoutError::Timeout) => Err(RecvWait::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                Err(RecvWait::Closed("host pipe reader thread ended".into()))
            }
        }
    }
}

enum RecvWait {
    Timeout,
    Closed(String),
}
