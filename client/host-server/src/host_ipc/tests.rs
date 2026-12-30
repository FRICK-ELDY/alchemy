use super::handle::{handle_line, ClientResult};
use crate::kick_evict::{shared_denied_subs, KickEvictHandles};
use crate::presence::PresenceIntents;
use alchemy_protocol::host_ipc::{request_auth_push, request_kick_evict, request_shutdown};
use host_server::intent_rate::IntentRateLimiter;
use host_server::room_token::AuthBrokerInbox;
use host_server::session::SessionTable;
use std::io::Cursor;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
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

fn handle_tcp_client_for_test(
    stream: std::net::TcpStream,
    token: &str,
    inbox: &AuthBrokerInbox,
    kick: &KickEvictHandles,
) -> ClientResult {
    use std::io::BufReader;
    let Ok(reader_stream) = stream.try_clone() else {
        return ClientResult::Ignored;
    };
    let mut writer = stream;
    let mut reader = BufReader::new(reader_stream);
    let Ok(Some(line)) = alchemy_protocol::host_ipc::read_ipc_line(&mut reader) else {
        return ClientResult::Ignored;
    };
    handle_line(&line, token, inbox, kick, &mut writer)
}

#[test]
fn shutdown_line_accepts_matching_token() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let barrier = Arc::new(Barrier::new(2));
    let b2 = Arc::clone(&barrier);
    let inbox = AuthBrokerInbox::new();
    let kick = test_kick();
    let handle = thread::spawn(move || {
        b2.wait();
        let (stream, _) = listener.accept().expect("accept");
        matches!(
            handle_tcp_client_for_test(stream, "secret-token", &inbox, &kick),
            ClientResult::Shutdown
        )
    });
    barrier.wait();
    thread::sleep(Duration::from_millis(20));
    request_shutdown(&addr.to_string(), "secret-token").expect("shutdown");
    assert!(handle.join().expect("join"));
}

#[test]
fn shutdown_rejects_bad_token() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let barrier = Arc::new(Barrier::new(2));
    let b2 = Arc::clone(&barrier);
    let inbox = AuthBrokerInbox::new();
    let kick = test_kick();
    let handle = thread::spawn(move || {
        b2.wait();
        let (stream, _) = listener.accept().expect("accept");
        matches!(
            handle_tcp_client_for_test(stream, "secret-token", &inbox, &kick),
            ClientResult::Ignored
        )
    });
    barrier.wait();
    thread::sleep(Duration::from_millis(20));
    request_shutdown(&addr.to_string(), "wrong").expect("shutdown");
    assert!(handle.join().expect("join"));
}

#[test]
fn auth_push_accepts_matching_token_and_stores() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local_addr").to_string();
    let barrier = Arc::new(Barrier::new(2));
    let b2 = Arc::clone(&barrier);
    let inbox = AuthBrokerInbox::new();
    let inbox2 = inbox.clone();
    let kick = test_kick();
    let handle = thread::spawn(move || {
        b2.wait();
        let (stream, _) = listener.accept().expect("accept");
        handle_tcp_client_for_test(stream, "secret-token", &inbox2, &kick)
    });
    barrier.wait();
    thread::sleep(Duration::from_millis(20));
    request_auth_push(&addr, "secret-token", 600, "hdr.payload.sig").expect("auth push");
    assert!(matches!(
        handle.join().expect("join"),
        ClientResult::AuthPushed
    ));
    let got = inbox.take().expect("stored");
    assert_eq!(got.expires_in, 600);
    assert_eq!(got.access_jwt, "hdr.payload.sig");
}

#[test]
fn auth_push_rejects_bad_token() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local_addr").to_string();
    let barrier = Arc::new(Barrier::new(2));
    let b2 = Arc::clone(&barrier);
    let inbox = AuthBrokerInbox::new();
    let inbox2 = inbox.clone();
    let kick = test_kick();
    let handle = thread::spawn(move || {
        b2.wait();
        let (stream, _) = listener.accept().expect("accept");
        handle_tcp_client_for_test(stream, "secret-token", &inbox2, &kick)
    });
    barrier.wait();
    thread::sleep(Duration::from_millis(20));
    let err = request_auth_push(&addr, "wrong", 600, "hdr.payload.sig").expect_err("bad token");
    assert!(err.to_string().contains("not OK") || err.kind() == std::io::ErrorKind::InvalidData);
    assert!(matches!(
        handle.join().expect("join"),
        ClientResult::Ignored
    ));
    assert!(inbox.take().is_none());
}

#[test]
fn kick_evict_accepts_and_denies_sub() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local_addr").to_string();
    let barrier = Arc::new(Barrier::new(2));
    let b2 = Arc::clone(&barrier);
    let inbox = AuthBrokerInbox::new();
    let kick = test_kick();
    let kick2 = kick.clone();
    let handle = thread::spawn(move || {
        b2.wait();
        let (stream, _) = listener.accept().expect("accept");
        handle_tcp_client_for_test(stream, "secret-token", &inbox, &kick2)
    });
    barrier.wait();
    thread::sleep(Duration::from_millis(20));
    request_kick_evict(&addr, "secret-token", "carol").expect("kick");
    assert!(matches!(
        handle.join().expect("join"),
        ClientResult::KickEvicted
    ));
    assert!(crate::kick_evict::is_denied(&kick.denied, "carol"));
    assert!(kick.force_key_sync.load(Ordering::SeqCst));
}

#[test]
fn pipe_handle_line_auth_push_writes_ok() {
    let inbox = AuthBrokerInbox::new();
    let kick = test_kick();
    let mut out = Cursor::new(Vec::new());
    let result = handle_line(
        "AUTH_PUSH secret-token 600 hdr.payload.sig\n",
        "secret-token",
        &inbox,
        &kick,
        &mut out,
    );
    assert!(matches!(result, ClientResult::AuthPushed));
    assert_eq!(String::from_utf8_lossy(out.get_ref()), "OK\n");
    let got = inbox.take().expect("stored");
    assert_eq!(got.access_jwt, "hdr.payload.sig");
}
