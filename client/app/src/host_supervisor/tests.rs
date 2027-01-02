use super::auth_ipc::{
    make_token, prefers_durable_auth, same_room_auth_push_inner, SameRoomAuthAction,
};
use super::spawn::{host_exit_message, is_cargo_artifact_dir, should_build_dev_host_bin};
use super::supervisor::Phase;
use super::*;
use alchemy_protocol::host_ipc;
use std::path::Path;

fn exit_status(code: i32) -> std::process::ExitStatus {
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code as u32)
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code << 8)
    }
}

#[test]
fn host_exit_tos_reconsent_code_reaches_the_ui_marker() {
    let msg = host_exit_message(exit_status(host_ipc::EXIT_TOS_RECONSENT_REQUIRED));
    assert!(crate::api::tos_gate::is_reconsent_error(&msg), "{msg}");

    for code in [1, 78] {
        let msg = host_exit_message(exit_status(code));
        assert!(msg.starts_with("host exited before ready"), "{msg}");
        assert!(!crate::api::tos_gate::is_reconsent_error(&msg));
    }
}

#[test]
fn make_token_is_hex32() {
    let t = make_token();
    assert_eq!(t.len(), 32);
    assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    let u = make_token();
    assert_ne!(t, u);
}

#[test]
fn prefers_durable_auth_pure() {
    assert!(!prefers_durable_auth(None, None, None));
    assert!(!prefers_durable_auth(None, Some("Password1"), None));
    assert!(prefers_durable_auth(Some("alice"), None, None));
    assert!(prefers_durable_auth(Some("alice"), Some("Password1"), None));
    assert!(prefers_durable_auth(None, None, Some("tok")));
    assert!(!prefers_durable_auth(Some("  "), None, None));
}

#[test]
fn same_room_auth_push_refuses_token_without_expires_in() {
    assert_eq!(
        same_room_auth_push_inner(false, None, None).unwrap(),
        SameRoomAuthAction::None
    );
    assert_eq!(
        same_room_auth_push_inner(true, Some("jwt"), None).unwrap(),
        SameRoomAuthAction::None
    );
    assert_eq!(
        same_room_auth_push_inner(false, Some("jwt"), Some(900)).unwrap(),
        SameRoomAuthAction::Push {
            token: "jwt".into(),
            expires_in: 900,
        }
    );
    let err = same_room_auth_push_inner(false, Some("jwt"), None).unwrap_err();
    assert!(err.to_string().contains("expires_in"));
    let err0 = same_room_auth_push_inner(false, Some("jwt"), Some(0)).unwrap_err();
    assert!(err0.to_string().contains("expires_in"));
}

#[test]
fn handover_stub_does_not_panic() {
    request_handover_stub();
}

#[test]
fn idle_shutdown_is_noop() {
    let s = HostSupervisor::default();
    s.shutdown_graceful();
    assert!(!s.is_running());
    assert!(!s.owns_local_host());
    assert!(!s.is_exit_latched());
}

#[test]
fn idle_async_shutdown_is_noop_and_does_not_latch() {
    let s = HostSupervisor::default();
    s.shutdown_graceful_async();
    s.shutdown_graceful();
    assert!(!s.is_running());
    assert!(!s.owns_local_host());
    assert!(!s.is_exit_latched());
}

#[test]
fn idle_shutdown_clears_outstanding_gate() {
    let s = HostSupervisor::default();
    s.shutdown_graceful_async();
    s.shutdown_graceful();
    assert_eq!(s.shutdown_gate.outstanding(), 0);
    let started = std::time::Instant::now();
    s.shutdown_gate.wait();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "idle shutdown gate wait must return immediately"
    );
}

#[test]
fn exit_latch_blocks_ensure_even_after_cancel_would_clear() {
    let s = HostSupervisor::default();
    // Simulate Exit during Start HTTP (before ensure): latch then a later ensure.
    s.latch_exit_and_shutdown();
    assert!(s.is_exit_latched());
    let err = s
        .ensure_running()
        .expect_err("latched exit must block ensure");
    assert!(
        err.to_string().contains("exit latched"),
        "unexpected error: {err:#}"
    );
}

#[test]
fn parent_broker_missing_expires_clears_reserved() {
    if prefers_durable_auth(
        std::env::var("AUTH_USER").ok().as_deref(),
        std::env::var("AUTH_PASSWORD").ok().as_deref(),
        std::env::var("ALCHEMY_AUTH_TOKEN").ok().as_deref(),
    ) {
        return;
    }
    let s = HostSupervisor::default();
    let err = match s.ensure_running_for_room("local", Some("hdr.payload.sig"), None) {
        Err(err) => err,
        Ok(()) => panic!("ParentBroker spawn requires expires_in"),
    };
    assert!(err.to_string().contains("expires_in"), "{err:#}");
    assert!(
        !s.owns_local_host(),
        "failed ParentBroker gate must not leave Reserved/Starting"
    );
}

#[test]
fn failed_start_shutdown_does_not_latch() {
    let s = HostSupervisor::default();
    s.shutdown_graceful();
    assert!(
        !s.is_exit_latched(),
        "failed-Start shutdown must allow a later ensure (cancel may clear; latch must not)"
    );
}

#[test]
fn cargo_artifact_dir_detects_target_profiles() {
    assert!(is_cargo_artifact_dir(Path::new(
        "D:/github/frick/alchemy/client/target/debug"
    )));
    assert!(is_cargo_artifact_dir(Path::new(
        "/home/u/alchemy/client/target/release"
    )));
    assert!(is_cargo_artifact_dir(Path::new(
        "D:/repo/client/target/x86_64-pc-windows-msvc/debug"
    )));
    assert!(!is_cargo_artifact_dir(Path::new(
        "D:/github/frick/alchemy/dist/alchemy-windows-x64-v0.0.0-dev"
    )));
    assert!(!is_cargo_artifact_dir(Path::new("/usr/local/bin")));
}

#[test]
fn should_build_dev_host_bin_rules() {
    let release_dir = Path::new("/home/u/alchemy/client/target/release");
    let dist_dir = Path::new("/opt/alchemy/bin");

    assert!(
        should_build_dev_host_bin(None, release_dir, false),
        "missing sibling in target/release should trigger build"
    );
    assert!(
        !should_build_dev_host_bin(None, release_dir, true),
        "existing sibling in target/release must not trigger cargo build (#433)"
    );
    assert!(
        !should_build_dev_host_bin(Some("/custom/host-server"), release_dir, false),
        "ALCHEMY_HOST_BIN override skips dev warm build"
    );
    assert!(
        should_build_dev_host_bin(Some("   "), release_dir, false),
        "blank ALCHEMY_HOST_BIN does not count as override"
    );
    assert!(
        !should_build_dev_host_bin(None, dist_dir, false),
        "distributed bundle directory must never run cargo build"
    );
    assert!(
        !should_build_dev_host_bin(None, dist_dir, true),
        "distributed bundle directory with sibling must never run cargo build"
    );
}

/// Regression #425: PDEATHSIG must not fire when the *caller* thread exits.
#[cfg(target_os = "linux")]
#[test]
fn pdeathsig_child_survives_ephemeral_caller_thread() {
    use super::spawn::spawn_linux_with_pdeathsig;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;
    let (tx, rx) = mpsc::channel();
    let caller = std::thread::Builder::new()
        .name("ephemeral-host-caller".into())
        .spawn(move || {
            let mut cmd = Command::new("/bin/sleep");
            cmd.arg("30")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = spawn_linux_with_pdeathsig(cmd).expect("spawn sleep");
            tx.send(child).expect("send child");
        })
        .expect("spawn ephemeral caller");
    let mut child = rx.recv().expect("recv child");
    caller.join().expect("join ephemeral caller");
    // If PDEATHSIG were tied to the caller thread, SIGTERM arrives here.
    std::thread::sleep(Duration::from_millis(300));
    match child.try_wait().expect("try_wait") {
        None => {
            let _ = child.kill();
            let _ = child.wait();
        }
        Some(status) => panic!(
            "child exited after ephemeral caller ended ({status}); PDEATHSIG must track the helper thread (#425)"
        ),
    }
}

fn pipe_pair() -> (
    std::io::PipeReader,
    std::io::PipeWriter,
    std::io::PipeReader,
    std::io::PipeWriter,
) {
    let (parent_read, child_write) = match std::io::pipe() {
        Ok(pair) => pair,
        Err(err) => panic!("child stdout pipe: {err}"),
    };
    let (child_read, parent_write) = match std::io::pipe() {
        Ok(pair) => pair,
        Err(err) => panic!("child stdin pipe: {err}"),
    };
    (parent_read, parent_write, child_read, child_write)
}

#[test]
fn pipe_bootstrap_ready_auth_push_kick_and_shutdown() {
    use alchemy_protocol::host_ipc::{parse_bootstrap, read_ipc_line, PIPE_READY_LINE};
    use std::io::{BufReader, Write};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let (parent_read, parent_write, child_read, mut child_write) = pipe_pair();
    let host = match std::thread::Builder::new()
        .name("pipe-host-stub".into())
        .spawn(move || {
            let mut reader = BufReader::new(child_read);
            let boot = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("bootstrap: {other:?}"),
            };
            let parsed = match parse_bootstrap(&boot) {
                Some(p) => p,
                None => panic!("malformed bootstrap"),
            };
            assert_eq!(parsed.ipc_token, "tok");
            if let Err(err) = writeln!(child_write, "{PIPE_READY_LINE}") {
                panic!("READY: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush READY: {err}");
            }
            loop {
                let line = match read_ipc_line(&mut reader) {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(err) => panic!("host read: {err}"),
                };
                if line.starts_with("SHUTDOWN ") {
                    break;
                }
                if line.starts_with("AUTH_PUSH ") || line.starts_with("KICK_EVICT ") {
                    if let Err(err) = child_write.write_all(b"OK\n") {
                        panic!("OK: {err}");
                    }
                    if let Err(err) = child_write.flush() {
                        panic!("flush OK: {err}");
                    }
                }
            }
        }) {
        Ok(h) => h,
        Err(err) => panic!("spawn stub: {err}"),
    };

    let ipc = super::pipe::HostPipeIpc::start_io(parent_write, parent_read, Duration::from_secs(1));
    match ipc.write_bootstrap("tok", Some((600, "hdr.payload.sig"))) {
        Ok(()) => {}
        Err(err) => panic!("bootstrap write: {err:#}"),
    }
    let cancel = AtomicBool::new(false);
    match ipc.wait_ready(&cancel, || Ok(None)) {
        Ok(()) => {}
        Err(err) => panic!("READY: {err:#}"),
    }
    match ipc.request_auth_push("tok", 600, "hdr.payload.sig") {
        Ok(()) => {}
        Err(err) => panic!("AUTH_PUSH: {err:#}"),
    }
    match ipc.request_kick_evict("tok", "carol") {
        Ok(()) => {}
        Err(err) => panic!("KICK_EVICT: {err:#}"),
    }
    match ipc.request_shutdown("tok") {
        Ok(()) => {}
        Err(err) => panic!("SHUTDOWN: {err:#}"),
    }
    match host.join() {
        Ok(()) => {}
        Err(_) => panic!("host stub panicked"),
    }
}

#[test]
fn pipe_reply_timeout_refuses_later_ok() {
    use alchemy_protocol::host_ipc::{parse_bootstrap, read_ipc_line, PIPE_READY_LINE};
    use std::io::{BufReader, Write};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let (parent_read, parent_write, child_read, mut child_write) = pipe_pair();
    let host = match std::thread::Builder::new()
        .name("pipe-late-ok".into())
        .spawn(move || {
            let mut reader = BufReader::new(child_read);
            let boot = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("bootstrap: {other:?}"),
            };
            if parse_bootstrap(&boot).is_none() {
                panic!("malformed bootstrap");
            }
            if let Err(err) = writeln!(child_write, "{PIPE_READY_LINE}") {
                panic!("READY: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush READY: {err}");
            }
            let _first = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("first cmd: {other:?}"),
            };
            std::thread::sleep(Duration::from_millis(250));
            if let Err(err) = child_write.write_all(b"OK\n") {
                panic!("late OK: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush late OK: {err}");
            }
            // Keep the pipe open so the parent can attempt a second RPC.
            std::thread::sleep(Duration::from_millis(400));
        }) {
        Ok(h) => h,
        Err(err) => panic!("spawn stub: {err}"),
    };

    let ipc =
        super::pipe::HostPipeIpc::start_io(parent_write, parent_read, Duration::from_millis(80));
    match ipc.write_bootstrap("tok", None) {
        Ok(()) => {}
        Err(err) => panic!("bootstrap write: {err:#}"),
    }
    let cancel = AtomicBool::new(false);
    match ipc.wait_ready(&cancel, || Ok(None)) {
        Ok(()) => {}
        Err(err) => panic!("READY: {err:#}"),
    }
    let first = ipc.request_auth_push("tok", 600, "hdr.payload.sig");
    match first {
        Err(err) => assert!(err.to_string().contains("timed out"), "{err:#}"),
        Ok(()) => panic!("first AUTH_PUSH should time out"),
    }
    std::thread::sleep(Duration::from_millis(300));
    let second = ipc.request_kick_evict("tok", "carol");
    match second {
        Err(err) => assert!(
            err.to_string().contains("desynchronized"),
            "late OK must not satisfy the next RPC: {err:#}"
        ),
        Ok(()) => panic!("second RPC must not consume a late OK"),
    }
    match host.join() {
        Ok(()) => {}
        Err(_) => panic!("late-ok stub panicked"),
    }
}

#[test]
fn pipe_timeout_still_allows_shutdown() {
    use alchemy_protocol::host_ipc::{parse_bootstrap, read_ipc_line, PIPE_READY_LINE};
    use std::io::{BufReader, Write};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let (parent_read, parent_write, child_read, mut child_write) = pipe_pair();
    let host = match std::thread::Builder::new()
        .name("pipe-timeout-shutdown".into())
        .spawn(move || {
            let mut reader = BufReader::new(child_read);
            let boot = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("bootstrap: {other:?}"),
            };
            if parse_bootstrap(&boot).is_none() {
                panic!("malformed bootstrap");
            }
            if let Err(err) = writeln!(child_write, "{PIPE_READY_LINE}") {
                panic!("READY: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush READY: {err}");
            }
            let first = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("first cmd: {other:?}"),
            };
            if !first.starts_with("AUTH_PUSH ") {
                panic!("expected AUTH_PUSH, got {first}");
            }
            // Delay past the parent reply timeout, then accept SHUTDOWN.
            std::thread::sleep(Duration::from_millis(250));
            if let Err(err) = child_write.write_all(b"OK\n") {
                panic!("late OK: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush late OK: {err}");
            }
            let second = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("shutdown cmd: {other:?}"),
            };
            if !second.starts_with("SHUTDOWN ") {
                panic!("desynced pipe must still accept SHUTDOWN, got {second}");
            }
        }) {
        Ok(h) => h,
        Err(err) => panic!("spawn stub: {err}"),
    };

    let ipc =
        super::pipe::HostPipeIpc::start_io(parent_write, parent_read, Duration::from_millis(80));
    match ipc.write_bootstrap("tok", None) {
        Ok(()) => {}
        Err(err) => panic!("bootstrap write: {err:#}"),
    }
    let cancel = AtomicBool::new(false);
    match ipc.wait_ready(&cancel, || Ok(None)) {
        Ok(()) => {}
        Err(err) => panic!("READY: {err:#}"),
    }
    match ipc.request_auth_push("tok", 600, "hdr.payload.sig") {
        Err(err) => assert!(err.to_string().contains("timed out"), "{err:#}"),
        Ok(()) => panic!("AUTH_PUSH should time out"),
    }
    match ipc.request_shutdown("tok") {
        Ok(()) => {}
        Err(err) => panic!("SHUTDOWN must be writable while desynced: {err:#}"),
    }
    match host.join() {
        Ok(()) => {}
        Err(_) => panic!("timeout-shutdown stub panicked"),
    }
}

#[test]
fn pipe_unexpected_reply_refuses_later_ok() {
    use alchemy_protocol::host_ipc::{parse_bootstrap, read_ipc_line, PIPE_READY_LINE};
    use std::io::{BufReader, Write};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let (parent_read, parent_write, child_read, mut child_write) = pipe_pair();
    let host = match std::thread::Builder::new()
        .name("pipe-unexpected-ok".into())
        .spawn(move || {
            let mut reader = BufReader::new(child_read);
            let boot = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("bootstrap: {other:?}"),
            };
            if parse_bootstrap(&boot).is_none() {
                panic!("malformed bootstrap");
            }
            if let Err(err) = writeln!(child_write, "{PIPE_READY_LINE}") {
                panic!("READY: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush READY: {err}");
            }
            let _first = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("first cmd: {other:?}"),
            };
            if let Err(err) = child_write.write_all(b"ERR\nOK\n") {
                panic!("ERR then OK: {err}");
            }
            if let Err(err) = child_write.flush() {
                panic!("flush ERR/OK: {err}");
            }
            let second = match read_ipc_line(&mut reader) {
                Ok(Some(line)) => line,
                other => panic!("shutdown cmd: {other:?}"),
            };
            if !second.starts_with("SHUTDOWN ") {
                panic!("desynced pipe must still accept SHUTDOWN, got {second}");
            }
        }) {
        Ok(h) => h,
        Err(err) => panic!("spawn stub: {err}"),
    };

    let ipc = super::pipe::HostPipeIpc::start_io(parent_write, parent_read, Duration::from_secs(1));
    match ipc.write_bootstrap("tok", None) {
        Ok(()) => {}
        Err(err) => panic!("bootstrap write: {err:#}"),
    }
    let cancel = AtomicBool::new(false);
    match ipc.wait_ready(&cancel, || Ok(None)) {
        Ok(()) => {}
        Err(err) => panic!("READY: {err:#}"),
    }
    match ipc.request_auth_push("tok", 600, "hdr.payload.sig") {
        Err(err) => assert!(err.to_string().contains("not OK"), "{err:#}"),
        Ok(()) => panic!("ERR reply must fail AUTH_PUSH"),
    }
    match ipc.request_kick_evict("tok", "carol") {
        Err(err) => assert!(
            err.to_string().contains("desynchronized"),
            "trailing OK after ERR must not satisfy the next RPC: {err:#}"
        ),
        Ok(()) => panic!("second RPC must not consume OK after an unexpected reply"),
    }
    match ipc.request_shutdown("tok") {
        Ok(()) => {}
        Err(err) => panic!("SHUTDOWN must be writable after unexpected reply: {err:#}"),
    }
    match host.join() {
        Ok(()) => {}
        Err(_) => panic!("unexpected-ok stub panicked"),
    }
}

fn with_missing_host_bin<R>(f: impl FnOnce() -> R) -> R {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = match LOCK.lock() {
        Ok(g) => g,
        Err(_) => panic!("host bin env lock poisoned"),
    };
    let prev = std::env::var_os("ALCHEMY_HOST_BIN");
    std::env::set_var(
        "ALCHEMY_HOST_BIN",
        "alchemy-missing-host-server-for-desync-test",
    );
    let out = f();
    match prev {
        Some(v) => std::env::set_var("ALCHEMY_HOST_BIN", v),
        None => std::env::remove_var("ALCHEMY_HOST_BIN"),
    }
    out
}

fn skip_if_durable_parent_env() -> bool {
    prefers_durable_auth(
        std::env::var("AUTH_USER").ok().as_deref(),
        std::env::var("AUTH_PASSWORD").ok().as_deref(),
        std::env::var("ALCHEMY_AUTH_TOKEN").ok().as_deref(),
    )
}

fn spawn_silent_pipe_child() -> std::process::Child {
    use std::process::{Command, Stdio};
    let mut cmd = {
        #[cfg(windows)]
        {
            let mut c = Command::new("powershell");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "while (($line = [Console]::In.ReadLine()) -ne $null) { if ($line.StartsWith('SHUTDOWN')) { exit 0 } }",
            ]);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                "while IFS= read -r line; do case \"$line\" in SHUTDOWN*) exit 0;; esac; done",
            ]);
            c
        }
    };
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match cmd.spawn() {
        Ok(child) => child,
        Err(err) => panic!("spawn silent pipe child: {err}"),
    }
}

fn attach_dummy_running_host(
    s: &HostSupervisor,
    room: &str,
) -> std::sync::Arc<super::pipe::HostPipeIpc> {
    let mut child = spawn_silent_pipe_child();
    let stdin = match child.stdin.take() {
        Some(h) => h,
        None => panic!("dummy stdin"),
    };
    let stdout = match child.stdout.take() {
        Some(h) => h,
        None => panic!("dummy stdout"),
    };
    let pipe = std::sync::Arc::new(super::pipe::HostPipeIpc::start(stdin, stdout));
    #[cfg(windows)]
    let job = match super::winjob::JobObject::create() {
        Ok(j) => j,
        Err(err) => panic!("job: {err:#}"),
    };
    #[cfg(windows)]
    if let Err(err) = job.assign_pid(child.id()) {
        panic!("assign job: {err:#}");
    }
    let mut g = match s.state.lock() {
        Ok(g) => g,
        Err(_) => panic!("host_supervisor state poisoned"),
    };
    g.active_room_id = Some(room.to_string());
    g.phase = Phase::Running {
        child,
        ipc_token: "tok".into(),
        pipe: std::sync::Arc::clone(&pipe),
        #[cfg(windows)]
        job,
    };
    pipe
}

#[test]
fn pipe_desync_recovery_reentry_is_refused() {
    if skip_if_durable_parent_env() {
        return;
    }
    with_missing_host_bin(|| {
        let s = HostSupervisor::default();
        let pipe = attach_dummy_running_host(&s, "local");
        match pipe.request_auth_push("tok", 600, "hdr.payload.sig") {
            Err(_) => {}
            Ok(()) => panic!("silent child must not OK AUTH_PUSH"),
        }
        if !pipe.is_desynced() {
            panic!("timeout/close must desync the dummy pipe");
        }
        s.pipe_recovery
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let err = match s.push_access_token("hdr.payload.sig", 600) {
            Err(err) => err,
            Ok(()) => panic!("nested recovery must fail"),
        };
        assert!(
            err.to_string().contains("already in progress")
                || format!("{err:#}").contains("already in progress"),
            "{err:#}"
        );
        s.shutdown_graceful();
    });
}

#[test]
fn pipe_desync_restart_failure_is_not_auth_push_success() {
    if skip_if_durable_parent_env() {
        return;
    }
    with_missing_host_bin(|| {
        let s = HostSupervisor::default();
        let pipe = attach_dummy_running_host(&s, "local");
        match pipe.request_auth_push("tok", 600, "hdr.payload.sig") {
            Err(_) => {}
            Ok(()) => panic!("silent child must not OK AUTH_PUSH"),
        }
        match s.push_access_token("hdr.payload.sig", 600) {
            Ok(()) => panic!("missing host bin must make desync restart fail"),
            Err(_) => assert!(
                !s.is_running(),
                "failed desync restart must not report success or leave Running"
            ),
        }
        s.shutdown_graceful();
    });
}

#[test]
fn same_room_ensure_fails_when_desync_restart_fails() {
    if skip_if_durable_parent_env() {
        return;
    }
    with_missing_host_bin(|| {
        let s = HostSupervisor::default();
        let pipe = attach_dummy_running_host(&s, "local");
        match pipe.request_auth_push("tok", 600, "hdr.payload.sig") {
            Err(_) => {}
            Ok(()) => panic!("silent child must not OK AUTH_PUSH"),
        }
        match s.ensure_running_for_room("local", Some("hdr.payload.sig"), Some(600)) {
            Err(_) => assert!(
                !s.is_running(),
                "failed same-room desync restart must not look like a successful Host"
            ),
            Ok(()) => panic!("same-room ensure must fail when desync restart cannot spawn"),
        }
        s.shutdown_graceful();
    });
}
