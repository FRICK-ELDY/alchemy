//! x0166: live WT client against **production** `alchemy-wt-gateway` + real relay-agent allocate.
//!
//! Env (all required unless noted):
//! - `WT_GATEWAY_URL` — e.g. `https://127.0.0.1:4433/wt`
//! - `WT_GATEWAY_CERTHASH` — base64url SHA-256 of gateway self-signed cert
//! - `WT_GATEWAY_ORIGIN` — Origin allowlist entry (default `https://app.example`)
//! - `ROOM_ID` / `WIRE_CAP` — optional ticket claims (default `demo-room` / `wirecap01abcdef`)
//! - `ZENOH_CONNECT` / `ZENOH_TLS_ROOT_CA` / host cert+key — Host frame put (`ok` mode)
//! - `ALCHEMY_ALLOWED_PREFIX` — trailing `/` (must match ticket room/wire_cap)
//! - `SMOKE_MODE` — `ok` (default) or `forged`
//!
//! ```text
//! cargo run -p alchemy-wt-gateway --features live-wt --bin alchemy-wt-prod-gateway-smoke
//! ```

use std::env;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use alchemy_protocol::space_transport::{
    decode_space_frame, encode_space_frame, frame_bus_key, KIND_FRAME_DELTA, KIND_INPUT,
    KIND_JOIN_READY,
};
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::wt_control::{encode_auth_ticket_frame, WtCloseCode, WT_PROTOCOL_PIN};
use alchemy_wt_gateway::{base64url_decode_nopad, open_client_mtls, spk_hash_hex};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde_json::json;
use wtransport::endpoint::ConnectOptions;
use wtransport::error::ConnectionError;
use wtransport::tls::Sha256Digest;
use wtransport::{ClientConfig, Endpoint, VarInt};
use zenoh::Wait;

fn require(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| {
        eprintln!("missing env {name}");
        std::process::exit(2);
    })
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}

fn testdata_jwks_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/jwks")
}

fn encoding_key() -> EncodingKey {
    let pem = std::fs::read(testdata_jwks_dir().join("jwt.key.pem")).expect("jwt.key.pem");
    EncodingKey::from_rsa_pem(&pem).expect("EncodingKey")
}

fn sign_guest_jwt(
    endpoint: &str,
    spk_hash: &str,
    jti: &str,
    room_id: &str,
    wire_cap: &str,
    forged: bool,
) -> String {
    let now = now_unix();
    let claims = json!({
        "iss": "alchemy-world",
        "aud": endpoint,
        "sub": "11111111-2222-3333-4444-555555555555",
        "room_id": room_id,
        "wire_cap": wire_cap,
        "role": "guest",
        "jti": jti,
        "iat": now,
        "exp": now + 300,
        "renewable_until": now + 8 * 3600,
        "spk_hash": spk_hash,
    });
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("x0163-test".into());
    let key = if forged {
        EncodingKey::from_rsa_pem(
            &std::fs::read(testdata_jwks_dir().join("forged.key.pem")).expect("forged.key.pem"),
        )
        .expect("forged EncodingKey")
    } else {
        encoding_key()
    };
    encode(&header, &claims, &key).expect("sign jwt")
}

fn is_auth_failed_close(err: &ConnectionError) -> bool {
    match err {
        ConnectionError::ApplicationClosed(close) => {
            let code = close.code().into_inner() as u32;
            matches!(
                WtCloseCode::from_u32(code),
                Some(WtCloseCode::AuthFailed) | Some(WtCloseCode::AuthTimeout)
            )
        }
        _ => false,
    }
}

#[tokio::main]
async fn main() {
    let mode = env::var("SMOKE_MODE").unwrap_or_else(|_| "ok".into());
    let url = require("WT_GATEWAY_URL");
    let certhash = require("WT_GATEWAY_CERTHASH");
    let origin = env::var("WT_GATEWAY_ORIGIN").unwrap_or_else(|_| "https://app.example".into());
    let room_id = env::var("ROOM_ID").unwrap_or_else(|_| "demo-room".into());
    let wire_cap = env::var("WIRE_CAP").unwrap_or_else(|_| "wirecap01abcdef".into());
    let hash_bytes = base64url_decode_nopad(&certhash).unwrap_or_else(|e| {
        eprintln!("WT_GATEWAY_CERTHASH decode: {e}");
        std::process::exit(2);
    });
    let digest: [u8; 32] = hash_bytes.as_slice().try_into().unwrap_or_else(|_| {
        eprintln!(
            "WT_GATEWAY_CERTHASH must decode to 32 bytes, got {}",
            hash_bytes.len()
        );
        std::process::exit(2);
    });

    let session_sk = generate_signing_key();
    let session_pub = public_key_bytes(&session_sk);
    let spk = spk_hash_hex(&session_pub).expect("spk_hash");
    let forged = mode == "forged";
    let jwt = sign_guest_jwt(
        &url,
        &spk,
        if forged {
            "ffffffff-bbbb-4ccc-8ddd-eeeeeeeeeeee"
        } else {
            "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
        },
        &room_id,
        &wire_cap,
        forged,
    );

    let client_config = ClientConfig::builder()
        .with_bind_default()
        .with_server_certificate_hashes([Sha256Digest::new(digest)])
        .max_idle_timeout(Some(Duration::from_secs(30)))
        .unwrap()
        .build();
    let client = Endpoint::client(client_config).expect("client");
    let connect_opts = ConnectOptions::builder(&url)
        .add_header("origin", origin)
        .add_header("wt-available-protocols", WT_PROTOCOL_PIN)
        .build();
    let conn = match client.connect(connect_opts).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("connect failed: {e}");
            std::process::exit(1);
        }
    };

    let (mut send, mut recv) = match conn.open_bi().await {
        Ok(f) => match f.await {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("bi ready failed: {e}");
                std::process::exit(1);
            }
        },
        Err(e) => {
            eprintln!("open bi failed: {e}");
            std::process::exit(1);
        }
    };

    let frame = encode_auth_ticket_frame(&jwt).expect("ticket frame");
    if let Err(e) = send.write_all(&frame).await {
        eprintln!("write ticket failed: {e}");
        std::process::exit(1);
    }

    if forged {
        let closed = tokio::time::timeout(Duration::from_secs(8), conn.closed()).await;
        match closed {
            Ok(err) if is_auth_failed_close(&err) => {
                println!("ok: forged ticket rejected (AuthFailed/AuthTimeout)");
                return;
            }
            Ok(err) => {
                eprintln!("forged ticket closed with unexpected error: {err:?}");
                std::process::exit(1);
            }
            Err(_) => {
                eprintln!("forged ticket did not close within timeout");
                std::process::exit(1);
            }
        }
    }

    let ready = tokio::time::timeout(
        Duration::from_secs(8),
        alchemy_wt_gateway::read_space_frame(&mut recv),
    )
    .await
    .expect("join-ready timeout")
    .expect("join-ready read");
    assert_eq!(ready, (KIND_JOIN_READY, Vec::new()));

    let intent = encode_space_frame(KIND_INPUT, b"x0166-intent").unwrap();
    if let Err(e) = conn.send_datagram(intent) {
        eprintln!("intent datagram failed: {e}");
        std::process::exit(1);
    }

    let zenoh = require("ZENOH_CONNECT");
    let _ca = require("ZENOH_TLS_ROOT_CA");
    let prefix = require("ALCHEMY_ALLOWED_PREFIX");
    let host_cert = require("ZENOH_HOST_CERT");
    let host_key = require("ZENOH_HOST_KEY");
    if !prefix.ends_with('/') {
        eprintln!("ALCHEMY_ALLOWED_PREFIX must end with /");
        std::process::exit(2);
    }
    let expected_prefix = format!("alchemy/dev/room/{room_id}/{wire_cap}/");
    if prefix != expected_prefix {
        eprintln!(
            "ALCHEMY_ALLOWED_PREFIX={prefix} must match ROOM_ID/WIRE_CAP → {expected_prefix}"
        );
        std::process::exit(2);
    }

    let payload = b"x0166-prod-gateway-frame";
    let frame_key = frame_bus_key(&prefix);
    let open_deadline = std::time::Instant::now() + Duration::from_secs(30);
    let host = loop {
        match open_client_mtls(&zenoh, &host_cert, &host_key) {
            Ok(s) => break s,
            Err(e) if std::time::Instant::now() < open_deadline => {
                eprintln!("host open retry: {e}");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(e) => {
                eprintln!("host open failed: {e}");
                std::process::exit(1);
            }
        }
    };

    // Retry Host puts until Gateway Zenoh subscribe is ready (no fixed sleep).
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut last_put = std::time::Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);
    loop {
        if last_put.elapsed() >= Duration::from_millis(400) {
            if let Err(e) = host.put(&frame_key, payload.to_vec()).wait() {
                eprintln!("host put failed: {e}");
                std::process::exit(1);
            }
            last_put = std::time::Instant::now();
        }
        if let Ok(Ok(dgram)) =
            tokio::time::timeout(Duration::from_millis(50), conn.receive_datagram()).await
        {
            let data = dgram.to_vec();
            if let Ok((k, p)) = decode_space_frame(&data) {
                if k == KIND_FRAME_DELTA && p == payload {
                    println!("ok: prod gateway allocate + host put → KIND_FRAME_DELTA");
                    conn.close(VarInt::from_u32(0), b"done");
                    return;
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            eprintln!("timeout waiting for KIND_FRAME_DELTA via prod gateway");
            std::process::exit(1);
        }
    }
}
