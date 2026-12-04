//! Localhost TCP shutdown + parent auth broker + kick eviction for client `HostSupervisor`
//! (x0032 IPC / x009f AUTH_PUSH / #405 KICK_EVICT).
//!
//! Guarantees: when `ALCHEMY_HOST_IPC_TOKEN` is set, bind `127.0.0.1:0` (no TOCTOU),
//! accept matching `SHUTDOWN <token>\n` (sets [`shutdown_requested`]),
//! `AUTH_PUSH <token> <expires_in> <access_jwt>\n` (stores into the shared
//! [`AuthBrokerInbox`] passed to [`spawn_listener`]; `OK` = inbox accepted), or
//! `KICK_EVICT <token> <sub>\n` (#405: deny + Presence reclaim + force key sync; `OK`).
//!
//! **x009f asymmetry:** IPC `OK` does **not** mean the credential worker applied the
//! push. Non-`ParentBroker` hosts reject at `apply_parent_auth_push` (push is consumed).
//! Parent must only AUTH_PUSH when the child was spawned as ParentBroker (symmetric with
//! skipping push when parent env prefers durable `AUTH_USER` / long-lived token).
//!
//! Non-guarantees: remote hosts, TLS, JWT signature verification (parent trust boundary),
//! Zenoh host_control (separate); kick without IPC still relies on ≈3s epoch probe.

use crate::kick_evict::KickEvictHandles;
use alchemy_protocol::host_ipc::{
    authenticates_shutdown, parse_auth_push, parse_kick_evict, ENV_TOKEN,
};
use anyhow::{Context, Result};
use host_server::room_token::AuthBrokerInbox;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static BOUND_ADDR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn bound_slot() -> &'static Mutex<Option<String>> {
    BOUND_ADDR.get_or_init(|| Mutex::new(None))
}

/// True after an authenticated IPC SHUTDOWN (main should break and return Ok).
pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
}

/// Bound `127.0.0.1:port` after [`spawn_listener`], if IPC is enabled.
#[allow(dead_code)] // retained for diagnostics / future local probes
pub fn bound_addr() -> Option<String> {
    bound_slot().lock().ok().and_then(|g| g.clone())
}

/// Bind loopback ephemeral port when token env is set. Holds the listener until process end.
pub fn spawn_listener(
    auth_broker: AuthBrokerInbox,
    kick_evict: KickEvictHandles,
) -> Result<()> {
    let Ok(token) = std::env::var(ENV_TOKEN) else {
        log::info!("{ENV_TOKEN} unset — host IPC shutdown/broker disabled");
        // CI ready-file waiters still need a signal when IPC is off.
        write_ready_file_if_configured(None);
        return Ok(());
    };
    let token = token.trim().to_string();
    if token.is_empty() {
        log::info!("{ENV_TOKEN} empty — host IPC shutdown/broker disabled");
        write_ready_file_if_configured(None);
        return Ok(());
    }

    // Bind and *keep* the socket — parent never pre-reserves the port (x0032 TOCTOU fix).
    let listener = TcpListener::bind("127.0.0.1:0").context("bind host IPC 127.0.0.1:0")?;
    let bound = listener
        .local_addr()
        .context("host IPC local_addr")?
        .to_string();
    {
        let mut slot = bound_slot().lock().expect("BOUND_ADDR mutex");
        *slot = Some(bound.clone());
    }
    log::info!("host IPC listening on {bound}");

    // Ready as soon as IPC is bound (before ensure_sealed_manifest / first put).
    // Parent Start must not wait for first frame; WAN smoke watches HOST_PID while probe runs.
    write_ready_file_if_configured(Some(&bound));

    std::thread::Builder::new()
        .name("host-ipc".into())
        .spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(stream) => match handle_client(stream, &token, &auth_broker, &kick_evict) {
                        ClientResult::Shutdown => {
                            log::info!("host IPC: authenticated shutdown — signaling main loop");
                            SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
                            break;
                        }
                        ClientResult::AuthPushed
                        | ClientResult::KickEvicted
                        | ClientResult::Ignored => {}
                    },
                    Err(err) => log::warn!("host IPC accept: {err}"),
                }
            }
        })
        .context("spawn host-ipc thread")?;
    Ok(())
}

fn write_ready_file_if_configured(ipc: Option<&str>) {
    let Ok(path) = std::env::var("ALCHEMY_HOST_READY_FILE") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let body = alchemy_protocol::host_ipc::ready_file_body(ipc);
    match std::fs::write(&path, body.as_bytes()) {
        Ok(()) => log::info!("host ready file written (after IPC bind): {path}"),
        Err(err) => log::warn!("ALCHEMY_HOST_READY_FILE write failed ({path}): {err}"),
    }
}

enum ClientResult {
    Shutdown,
    AuthPushed,
    KickEvicted,
    Ignored,
}

fn handle_client(
    stream: TcpStream,
    expected_token: &str,
    inbox: &AuthBrokerInbox,
    kick: &KickEvictHandles,
) -> ClientResult {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Ok(reader_stream) = stream.try_clone() else {
        return ClientResult::Ignored;
    };
    let mut writer = stream;
    let mut reader = BufReader::new(reader_stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return ClientResult::Ignored;
    }

    if authenticates_shutdown(&line, expected_token) {
        return ClientResult::Shutdown;
    }
    if let Some(push) = parse_auth_push(&line, expected_token) {
        match inbox.store(push) {
            Ok(()) => {
                let _ = writer.write_all(b"OK\n");
                let _ = writer.flush();
                log::info!("host IPC: accepted AUTH_PUSH from parent broker");
                return ClientResult::AuthPushed;
            }
            Err(err) => {
                let _ = writer.write_all(b"ERR\n");
                let _ = writer.flush();
                log::error!("host IPC: AUTH_PUSH store failed ({err}); replied ERR");
                return ClientResult::Ignored;
            }
        }
    }
    if let Some(sub) = parse_kick_evict(&line, expected_token) {
        kick.deny_and_evict(&sub);
        let _ = writer.write_all(b"OK\n");
        let _ = writer.flush();
        log::info!("host IPC: accepted KICK_EVICT sub={sub}");
        return ClientResult::KickEvicted;
    }
    // Malformed / wrong token AUTH_PUSH / KICK_EVICT or unknown command.
    if line.trim_start().starts_with("AUTH_PUSH") || line.trim_start().starts_with("KICK_EVICT") {
        let _ = writer.write_all(b"ERR\n");
        let _ = writer.flush();
    }
    log::warn!("host IPC: ignored unauthenticated or malformed line");
    ClientResult::Ignored
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kick_evict::{shared_denied_subs, KickEvictHandles};
    use crate::presence::PresenceIntents;
    use alchemy_protocol::host_ipc::{request_auth_push, request_kick_evict, request_shutdown};
    use host_server::intent_rate::IntentRateLimiter;
    use host_server::session::SessionTable;
    use std::net::TcpListener;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    fn test_kick() -> KickEvictHandles {
        KickEvictHandles {
            presence: Arc::new(std::sync::Mutex::new(PresenceIntents::with_slots(2))),
            sessions: Arc::new(std::sync::Mutex::new(SessionTable::default())),
            rates: Arc::new(std::sync::Mutex::new(IntentRateLimiter::new())),
            denied: shared_denied_subs(),
            force_key_sync: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn shutdown_line_accepts_matching_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let inbox = AuthBrokerInbox::new();
        let kick = test_kick();
        let handle = thread::spawn(move || {
            b2.wait();
            let (stream, _) = listener.accept().unwrap();
            matches!(
                handle_client(stream, "secret-token", &inbox, &kick),
                ClientResult::Shutdown
            )
        });
        barrier.wait();
        thread::sleep(Duration::from_millis(20));
        request_shutdown(&addr.to_string(), "secret-token").unwrap();
        assert!(handle.join().unwrap());
    }

    #[test]
    fn shutdown_rejects_bad_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let inbox = AuthBrokerInbox::new();
        let kick = test_kick();
        let handle = thread::spawn(move || {
            b2.wait();
            let (stream, _) = listener.accept().unwrap();
            matches!(
                handle_client(stream, "secret-token", &inbox, &kick),
                ClientResult::Ignored
            )
        });
        barrier.wait();
        thread::sleep(Duration::from_millis(20));
        request_shutdown(&addr.to_string(), "wrong").unwrap();
        assert!(handle.join().unwrap());
    }

    #[test]
    fn auth_push_accepts_matching_token_and_stores() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let barrier = Arc::new(Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let inbox = AuthBrokerInbox::new();
        let inbox2 = inbox.clone();
        let kick = test_kick();
        let handle = thread::spawn(move || {
            b2.wait();
            let (stream, _) = listener.accept().unwrap();
            handle_client(stream, "secret-token", &inbox2, &kick)
        });
        barrier.wait();
        thread::sleep(Duration::from_millis(20));
        request_auth_push(&addr, "secret-token", 600, "hdr.payload.sig").unwrap();
        assert!(matches!(handle.join().unwrap(), ClientResult::AuthPushed));
        let got = inbox.take().expect("stored");
        assert_eq!(got.expires_in, 600);
        assert_eq!(got.access_jwt, "hdr.payload.sig");
    }

    #[test]
    fn auth_push_rejects_bad_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let barrier = Arc::new(Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let inbox = AuthBrokerInbox::new();
        let inbox2 = inbox.clone();
        let kick = test_kick();
        let handle = thread::spawn(move || {
            b2.wait();
            let (stream, _) = listener.accept().unwrap();
            handle_client(stream, "secret-token", &inbox2, &kick)
        });
        barrier.wait();
        thread::sleep(Duration::from_millis(20));
        let err = request_auth_push(&addr, "wrong", 600, "hdr.payload.sig").unwrap_err();
        assert!(
            err.to_string().contains("not OK") || err.kind() == std::io::ErrorKind::InvalidData
        );
        assert!(matches!(handle.join().unwrap(), ClientResult::Ignored));
        assert!(inbox.take().is_none());
    }

    #[test]
    fn kick_evict_accepts_and_denies_sub() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let barrier = Arc::new(Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let inbox = AuthBrokerInbox::new();
        let kick = test_kick();
        let kick2 = kick.clone();
        let handle = thread::spawn(move || {
            b2.wait();
            let (stream, _) = listener.accept().unwrap();
            handle_client(stream, "secret-token", &inbox, &kick2)
        });
        barrier.wait();
        thread::sleep(Duration::from_millis(20));
        request_kick_evict(&addr, "secret-token", "carol").unwrap();
        assert!(matches!(handle.join().unwrap(), ClientResult::KickEvicted));
        assert!(crate::kick_evict::is_denied(&kick.denied, "carol"));
        assert!(kick.force_key_sync.load(Ordering::SeqCst));
    }
}
