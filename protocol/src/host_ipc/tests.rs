use super::*;

#[test]
fn shutdown_line_roundtrip_auth() {
    let line = shutdown_line("tok");
    assert!(authenticates_shutdown(&line, "tok"));
    assert!(!authenticates_shutdown(&line, "other"));
    assert!(!authenticates_shutdown("PING tok\n", "tok"));
}

#[test]
fn auth_push_line_roundtrip() {
    let line = auth_push_line("tok", 900, "hdr.payload.sig");
    assert_eq!(
        parse_auth_push(&line, "tok"),
        Some(AuthPush {
            expires_in: 900,
            access_jwt: "hdr.payload.sig".into(),
        })
    );
    assert!(parse_auth_push(&line, "other").is_none());
    assert!(parse_auth_push("AUTH_PUSH tok 0 jwt\n", "tok").is_none());
    assert!(parse_auth_push("AUTH_PUSH tok 9\n", "tok").is_none());
    assert!(parse_auth_push("SHUTDOWN tok\n", "tok").is_none());
}

#[test]
fn kick_evict_line_roundtrip() {
    let line = kick_evict_line("tok", "carol");
    assert_eq!(parse_kick_evict(&line, "tok").as_deref(), Some("carol"));
    assert!(parse_kick_evict(&line, "other").is_none());
    assert!(parse_kick_evict("KICK_EVICT tok\n", "tok").is_none());
    assert!(parse_kick_evict("KICK_EVICT tok a b\n", "tok").is_none());
    assert!(parse_kick_evict("SHUTDOWN tok\n", "tok").is_none());
}

#[test]
fn lookup_line_roundtrip_auth() {
    let line = lookup_line("tok");
    assert!(authenticates_lookup(&line, "tok"));
    assert!(!authenticates_lookup(&line, "other"));
    assert!(!authenticates_lookup("SHUTDOWN tok\n", "tok"));
    assert!(!authenticates_lookup("LOOKUP\n", "tok"));
}

#[test]
fn lookup_ok_roundtrip() {
    let line = format_lookup_ok(3, "127.0.0.1:45555");
    assert_eq!(
        parse_lookup_ok(&line),
        Some(LookupOk {
            gen: 3,
            ipc_addr: "127.0.0.1:45555".into(),
        })
    );
    assert!(parse_lookup_ok("ERR\n").is_none());
    assert!(parse_lookup_ok("OK ipc=127.0.0.1:1\n").is_none());
    assert!(parse_lookup_ok("OK gen=1\n").is_none());
    assert!(parse_lookup_ok("OK gen=1 ipc=192.168.0.1:9\n").is_none());
}

#[test]
fn lookup_error_err_reply_flag() {
    assert!(LookupError::ErrReply.is_err_reply());
    assert!(!LookupError::InvalidReply("x".into()).is_err_reply());
    assert!(!LookupError::Io(std::io::Error::other("connect")).is_err_reply());
}

#[test]
fn loopback_check() {
    assert!(is_loopback_addr("127.0.0.1:9"));
    assert!(is_loopback_addr("localhost:9"));
    assert!(!is_loopback_addr("192.168.0.1:9"));
    assert!(!is_loopback_addr(""));
}

#[test]
fn ready_file_ipc_roundtrip() {
    let body = ready_file_body(Some("127.0.0.1:45555"));
    assert!(body.starts_with("ready\n"));
    assert_eq!(
        parse_ready_ipc_addr(&body).as_deref(),
        Some("127.0.0.1:45555")
    );
    assert!(parse_ready_ipc_addr("ready\n").is_none());
}

#[test]
fn make_ipc_token_is_hex32_and_varies() {
    let a = make_ipc_token();
    let b = make_ipc_token();
    assert_eq!(a.len(), 32);
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}

#[test]
fn bootstrap_line_roundtrip() {
    let durable = bootstrap_line("tok", None);
    assert_eq!(
        parse_bootstrap(&durable),
        Some(SupervisedBootstrap {
            ipc_token: "tok".into(),
            broker: None,
        })
    );
    let broker = bootstrap_line("tok", Some((900, "hdr.payload.sig")));
    assert_eq!(
        parse_bootstrap(&broker),
        Some(SupervisedBootstrap {
            ipc_token: "tok".into(),
            broker: Some(ParentBrokerBootstrap {
                expires_in: 900,
                access_jwt: "hdr.payload.sig".into(),
            }),
        })
    );
    assert!(parse_bootstrap("BOOTSTRAP tok 1 0 jwt\n").is_none());
    assert!(parse_bootstrap("BOOTSTRAP tok 1 9\n").is_none());
    assert!(parse_bootstrap("BOOTSTRAP  0 0 -\n").is_none());
    assert!(parse_bootstrap("SHUTDOWN tok\n").is_none());
}

#[test]
fn read_ipc_line_caps_and_eof() {
    let mut ok = std::io::Cursor::new(b"READY\nNEXT\n".to_vec());
    match read_ipc_line(&mut ok) {
        Ok(Some(line)) => assert_eq!(line, "READY\n"),
        other => panic!("first line: {other:?}"),
    }
    match read_ipc_line(&mut ok) {
        Ok(Some(line)) => assert_eq!(line, "NEXT\n"),
        other => panic!("second line: {other:?}"),
    }
    match read_ipc_line(&mut ok) {
        Ok(None) => {}
        other => panic!("eof: {other:?}"),
    }

    let mut huge = vec![b'a'; MAX_IPC_LINE_BYTES + 1];
    huge.push(b'\n');
    let mut over = std::io::Cursor::new(huge);
    match read_ipc_line(&mut over) {
        Err(err) => assert_eq!(err.kind(), std::io::ErrorKind::InvalidData),
        other => panic!("oversize should fail: {other:?}"),
    }
}
