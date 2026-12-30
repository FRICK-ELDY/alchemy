//! Host binary discovery, dev warm build, and OS process spawn (Linux `PR_SET_PDEATHSIG`).

use alchemy_protocol::host_ipc::{self, ENV_AUTH_BROKER, ENV_AUTH_EXPIRES_IN, ENV_PIPE, ENV_TOKEN};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

use super::auth_ipc::parent_env_prefers_durable_auth;

/// Spawned supervised host plus the parent ends of the IPC pipes.
pub(super) struct SpawnedHost {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
}

pub(super) fn spawn_host(
    room_id: &str,
    auth_access_token: Option<&str>,
    auth_expires_in: Option<u64>,
) -> Result<SpawnedHost> {
    let mut cmd = host_command()?;
    cmd.env(ENV_PIPE, "1")
        .env("ROOM_ID", room_id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    cmd.env_remove(ENV_TOKEN);
    cmd.env_remove("ALCHEMY_HOST_READY_FILE");
    cmd.env_remove(ENV_AUTH_BROKER);
    cmd.env_remove(ENV_AUTH_EXPIRES_IN);
    // Durable AUTH_* / existing ALCHEMY_AUTH_TOKEN win; UI access JWT goes on the pipe only.
    let ui_tok = auth_access_token.map(str::trim).filter(|s| !s.is_empty());
    if parent_env_prefers_durable_auth() {
        if ui_tok.is_some() {
            log::info!(
                "host spawn: skipping UI access JWT pipe handoff (parent AUTH_USER and/or ALCHEMY_AUTH_TOKEN set)"
            );
        }
    } else {
        // Supervised child must not inherit a leftover UI / broker token from parent env.
        cmd.env_remove("ALCHEMY_AUTH_TOKEN");
        if ui_tok.is_some() {
            let Some(expires_in) = auth_expires_in.filter(|&e| e >= 1) else {
                bail!(
                    "UI access JWT handoff requires expires_in ≥ 1 (got {:?}); refuse ParentBroker spawn",
                    auth_expires_in
                );
            };
            log::info!(
                "host spawn: ParentBroker JWT will be sent on the supervised pipe (expires_in={expires_in}s; refresh stays on parent)"
            );
        }
    }
    cmd.env_remove(alchemy_protocol::host_ipc::ENV_ADDR);
    cmd.env_remove("ALCHEMY_HOST_CONTROL");
    cmd.env_remove(alchemy_protocol::host_ipc::ENV_DISCOVERY_ADDR);

    #[cfg(target_os = "linux")]
    let mut child = spawn_linux_with_pdeathsig(cmd)?;

    #[cfg(not(target_os = "linux"))]
    let mut child = cmd.spawn().context("spawn host process")?;

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("supervised host stdin pipe missing"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("supervised host stdout pipe missing"))?;
    Ok(SpawnedHost {
        child,
        stdin,
        stdout,
    })
}

/// Linux: set `PR_SET_PDEATHSIG` and `Command::spawn` on a process-lifetime thread.
///
/// `PR_SET_PDEATHSIG` delivers when the **forking thread** exits, not when the
/// parent process exits. Host start runs on ephemeral `auth-http` workers; if those
/// threads forked, the child got SIGTERM as soon as the worker returned (#425).
#[cfg(target_os = "linux")]
pub(super) fn spawn_linux_with_pdeathsig(mut cmd: Command) -> Result<Child> {
    use std::os::unix::process::CommandExt;
    use std::sync::mpsc;
    use std::sync::OnceLock;

    // SAFETY: `pre_exec` runs in the forked child before exec. `PR_SET_PDEATHSIG`
    // survives execve of the *immediate* image only (cargo when using `cargo run`,
    // not the eventual host-server binary).
    unsafe {
        cmd.pre_exec(|| {
            let rc = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if rc != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    struct SpawnReq {
        cmd: Command,
        reply: mpsc::Sender<std::io::Result<Child>>,
    }

    // `OnceLock::get_or_try_init` is still unstable on CI's toolchain; use get/set.
    static SPAWN_TX: OnceLock<Mutex<mpsc::Sender<SpawnReq>>> = OnceLock::new();
    let tx = if let Some(tx) = SPAWN_TX.get() {
        tx
    } else {
        let (tx, rx) = mpsc::channel::<SpawnReq>();
        std::thread::Builder::new()
            .name("host-pdeathsig-spawn".into())
            .spawn(move || {
                while let Ok(mut req) = rx.recv() {
                    let result = req.cmd.spawn();
                    // If the caller dropped before recv, SendError carries the Child —
                    // reap so we do not leave an unsupervised process.
                    if let Err(mpsc::SendError(Ok(mut child))) = req.reply.send(result) {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            })
            .context("spawn host-pdeathsig-spawn helper thread")?;
        // Peer may have won the race; dropping our unused Sender ends the spare helper.
        let _ = SPAWN_TX.set(Mutex::new(tx));
        SPAWN_TX
            .get()
            .expect("host-pdeathsig-spawn OnceLock set by us or peer")
    };

    let (reply_tx, reply_rx) = mpsc::channel();
    tx.lock()
        .map_err(|_| anyhow::anyhow!("host-pdeathsig-spawn tx poisoned"))?
        .send(SpawnReq {
            cmd,
            reply: reply_tx,
        })
        .context("host-pdeathsig-spawn helper thread died")?;
    reply_rx
        .recv()
        .context("host-pdeathsig-spawn helper dropped reply")?
        .context("spawn host process")
}

/// True when `dir` looks like a Cargo artifact folder (`target/debug`, `target/release`, …).
pub(crate) fn is_cargo_artifact_dir(dir: &Path) -> bool {
    let mut saw_target = false;
    for c in dir.components() {
        let s = c.as_os_str();
        if s == "target" {
            saw_target = true;
            continue;
        }
        if saw_target {
            // `target/<profile>` or `target/<triple>/<profile>`
            if s == "debug" || s == "release" || s == "tmp" {
                return true;
            }
        }
    }
    false
}

fn sibling_host_bin(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) {
        "host-server.exe"
    } else {
        "host-server"
    })
}

fn env_host_bin() -> Option<String> {
    std::env::var("ALCHEMY_HOST_BIN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Pure gate for whether dev warm/build should run `cargo build -p host-server` (#433).
///
/// Only build when no `ALCHEMY_HOST_BIN` override is set, the client runs from a Cargo
/// artifact directory (`target/{debug,release,...}`), and the sibling `host-server`
/// binary does not already exist. Existing siblings are reused without mtime-based
/// rebuilds so workspace builds and isolated release environments never invoke `cargo`
/// on every launch.
pub(crate) fn should_build_dev_host_bin(
    env_host_bin: Option<&str>,
    artifact_dir: &Path,
    sibling_exists: bool,
) -> bool {
    let has_override = env_host_bin.map(str::trim).is_some_and(|s| !s.is_empty());
    !has_override && is_cargo_artifact_dir(artifact_dir) && !sibling_exists
}

fn artifact_dir_wants_release(dir: &Path) -> bool {
    dir.components().any(|c| c.as_os_str() == "release")
}

/// Serializes warm + spawn-path builds so two `cargo build`s do not race.
fn host_build_lock() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

/// Build sibling host when missing; no-op if warm already created it under the same lock.
fn ensure_dev_host_bin_present(artifact_dir: &Path) -> Result<()> {
    let _guard = host_build_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let sibling = sibling_host_bin(artifact_dir);
    if sibling.is_file() {
        return Ok(());
    }
    cargo_build_host_server_unlocked(artifact_dir)
}

/// `cargo build -p host-server` into the same profile as the running client (exe, not `run`).
/// Caller must hold [`host_build_lock`].
fn cargo_build_host_server_unlocked(artifact_dir: &Path) -> Result<()> {
    let client_dir = resolve_client_dir();
    let release = artifact_dir_wants_release(artifact_dir);
    log::info!(
        "cargo build -p host-server{} (missing sibling under {})",
        if release { " --release" } else { "" },
        artifact_dir.display()
    );
    let mut cmd = Command::new("cargo");
    cmd.arg("build").arg("-p").arg("host-server");
    if release {
        cmd.arg("--release");
    }
    cmd.arg("--manifest-path")
        .arg(client_dir.join("Cargo.toml"))
        .current_dir(&client_dir);
    let status = cmd.status().context("spawn cargo build -p host-server")?;
    if !status.success() {
        bail!("cargo build -p host-server failed ({status})");
    }
    Ok(())
}

/// Background build of missing sibling `host-server` when running from `target/{debug,release}`.
/// Call once at Desktop surface start so Enter/Host rarely hits a cold sync build.
pub fn spawn_warm_dev_host_bin() {
    match std::thread::Builder::new()
        .name("warm-host-bin".into())
        .spawn(|| {
            if let Err(err) = warm_dev_host_bin() {
                log::warn!("warm host-server: {err:#}");
            }
        }) {
        Ok(_) => {}
        Err(err) => log::warn!("warm host-server thread spawn failed: {err}"),
    }
}

fn warm_dev_host_bin() -> Result<()> {
    let override_bin = env_host_bin();
    let exe = std::env::current_exe().context("current_exe for warm host")?;
    let Some(dir) = exe.parent() else {
        bail!("current_exe has no parent");
    };
    let sibling = sibling_host_bin(dir);
    let sibling_exists = sibling.is_file();
    if !should_build_dev_host_bin(override_bin.as_deref(), dir, sibling_exists) {
        log::debug!(
            "warm host-server skipped (override={} artifact={} sibling_exists={} sibling={})",
            override_bin.is_some(),
            is_cargo_artifact_dir(dir),
            sibling_exists,
            sibling.display()
        );
        return Ok(());
    }
    ensure_dev_host_bin_present(dir)?;
    log::info!("warmed host-server at {}", sibling.display());
    Ok(())
}

fn host_command() -> Result<Command> {
    if let Some(bin) = env_host_bin() {
        return Ok(Command::new(bin));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = sibling_host_bin(dir);
            if sibling.is_file() {
                return Ok(Command::new(sibling));
            }
            if is_cargo_artifact_dir(dir) {
                // Prefer warm thread; still build here if Enter races warm or warm failed.
                log::warn!(
                    "host-server sibling missing under {} — sync cargo build (may take minutes; prefer waiting for warm-host-bin)",
                    dir.display()
                );
                match ensure_dev_host_bin_present(dir) {
                    Ok(()) => {
                        if sibling.is_file() {
                            return Ok(Command::new(sibling));
                        }
                        log::error!(
                            "cargo build -p host-server ok but {} missing",
                            sibling.display()
                        );
                    }
                    Err(err) => log::error!("host-server build failed: {err:#}"),
                }
            }
        }
    }
    bail!(
        "supervised host requires a host-server binary for pipe IPC; set ALCHEMY_HOST_BIN or build the sibling exe (cargo run cannot carry the pipes)"
    )
}

fn resolve_client_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ALCHEMY_CLIENT_DIR") {
        return PathBuf::from(p);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Error text for a host process that exited before announcing pipe `READY`.
///
/// Exit code [`host_ipc::EXIT_TOS_RECONSENT_REQUIRED`] (x014a: world refused the host Room Token
/// for a stale Terms version) is surfaced with the world error code intact so the UI can open the
/// re-consent prompt instead of a generic failure.
pub(super) fn host_exit_message(status: std::process::ExitStatus) -> String {
    if status.code() == Some(host_ipc::EXIT_TOS_RECONSENT_REQUIRED) {
        return format!(
            "{} (403): host could not start - agree to the updated Terms of Service ({status})",
            crate::api::tos_gate::WORLD_ERROR_CODE
        );
    }
    format!("host exited before ready ({status})")
}
