use super::auth_ipc::{
    make_token, prefers_durable_auth, same_room_auth_push_inner, SameRoomAuthAction,
};
use super::spawn::{host_exit_message, is_cargo_artifact_dir, should_build_dev_host_bin};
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
