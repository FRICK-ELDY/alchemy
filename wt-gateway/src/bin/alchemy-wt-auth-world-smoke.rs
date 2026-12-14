//! x0167: live WT against prod gateway using **auth+world** minted `wt_ticket`.
//!
//! Env:
//! - `AUTH_URL` / `WORLD_URL` (e.g. http://127.0.0.1:4102 / :4103)
//! - `AUTH_USER` / `AUTH_PASSWORD` (default alice / Password1)
//! - `ROOM_ID` (default x0167-room)
//! - `WT_GATEWAY_*` / Zenoh host put envs — same as prod-gateway-smoke `ok` mode
//! - `SMOKE_MODE` — `ok` | `forged`
//!
//! ```text
//! cargo run -p alchemy-wt-gateway --features live-wt --bin alchemy-wt-auth-world-smoke
//! ```

use std::env;
use std::path::PathBuf;
use std::time::Duration;

use alchemy_protocol::space_transport::{
    decode_space_frame, encode_space_frame, frame_bus_key, KIND_FRAME_DELTA, KIND_INPUT,
    KIND_JOIN_READY,
};
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::wt_control::{encode_auth_ticket_frame, WtCloseCode, WT_PROTOCOL_PIN};
use alchemy_wt_gateway::{base64url_decode_nopad, base64url_nopad, open_client_mtls, spk_hash_hex};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde_json::{json, Value};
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

fn testdata_jwks_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/jwks")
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

fn login(auth_url: &str, user: &str, password: &str) -> String {
    let url = format!("{}/api/v1/auth/login", auth_url.trim_end_matches('/'));
    let body = json!({
        "identifier": user,
        "password": password,
        "remember_me": false,
    });
    let resp: Value = ureq::post(&url)
        .set("content-type", "application/json")
        .send_json(body)
        .unwrap_or_else(|e| {
            eprintln!("login failed: {e}");
            std::process::exit(1);
        })
        .into_json()
        .unwrap_or_else(|e| {
            eprintln!("login json: {e}");
            std::process::exit(1);
        });
    resp.get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| {
            eprintln!("login missing access_token: {resp}");
            std::process::exit(1);
        })
        .to_string()
}

fn ensure_room(world_url: &str, access: &str, room_id: &str) {
    let url = format!("{}/api/v1/rooms", world_url.trim_end_matches('/'));
    let body = json!({ "room_id": room_id, "visibility": "public" });
    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &format!("Bearer {access}"))
        .send_json(body)
    {
        Ok(_) => {}
        Err(ureq::Error::Status(409, _)) => {}
        Err(e) => {
            eprintln!("create room failed: {e}");
            std::process::exit(1);
        }
    }
}

fn fetch_guest_ticket(
    world_url: &str,
    access: &str,
    room_id: &str,
    session_pub_b64: &str,
) -> (String, String, String, String) {
    let url = format!(
        "{}/api/v1/rooms/{}/tokens",
        world_url.trim_end_matches('/'),
        room_id
    );
    let body = json!({
        "role": "guest",
        "session_pub": session_pub_b64,
    });
    let resp: Value = ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &format!("Bearer {access}"))
        .send_json(body)
        .unwrap_or_else(|e| {
            eprintln!("tokens failed: {e}");
            std::process::exit(1);
        })
        .into_json()
        .unwrap_or_else(|e| {
            eprintln!("tokens json: {e}");
            std::process::exit(1);
        });
    let wt_ticket = resp
        .get("wt_ticket")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| {
            eprintln!("tokens missing wt_ticket: {resp}");
            std::process::exit(1);
        })
        .to_string();
    let wt_endpoint = resp
        .get("wt_endpoint")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| {
            eprintln!("tokens missing wt_endpoint: {resp}");
            std::process::exit(1);
        })
        .to_string();
    let wire_cap = resp
        .get("wire_cap")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| {
            eprintln!("tokens missing wire_cap: {resp}");
            std::process::exit(1);
        })
        .to_string();
    let room = resp
        .get("room_id")
        .and_then(|v| v.as_str())
        .unwrap_or(room_id)
        .to_string();
    (wt_ticket, wt_endpoint, wire_cap, room)
}

fn forged_ticket(endpoint: &str, spk_hash: &str) -> String {
    let claims = json!({
        "iss": "alchemy-world",
        "aud": endpoint,
        "sub": "11111111-2222-3333-4444-555555555555",
        "room_id": "x0167-room",
        "wire_cap": "wirecap01abcdef",
        "role": "guest",
        "jti": "ffffffff-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        "iat": 1_700_000_000,
        "exp": 1_900_000_000,
        "renewable_until": 1_900_000_000i64 + 8 * 3600,
        "spk_hash": spk_hash,
    });
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("x0163-test".into());
    let key = EncodingKey::from_rsa_pem(
        &std::fs::read(testdata_jwks_dir().join("forged.key.pem")).expect("forged.key.pem"),
    )
    .expect("forged EncodingKey");
    encode(&header, &claims, &key).expect("sign forged")
}

#[tokio::main]
async fn main() {
    let mode = env::var("SMOKE_MODE").unwrap_or_else(|_| "ok".into());
    let auth_url = env::var("AUTH_URL").unwrap_or_else(|_| "http://127.0.0.1:4102".into());
    let world_url = env::var("WORLD_URL").unwrap_or_else(|_| "http://127.0.0.1:4103".into());
    let user = env::var("AUTH_USER").unwrap_or_else(|_| "alice".into());
    let password = env::var("AUTH_PASSWORD").unwrap_or_else(|_| "Password1".into());
    let room_id = env::var("ROOM_ID").unwrap_or_else(|_| "x0167-room".into());
    let origin = env::var("WT_GATEWAY_ORIGIN").unwrap_or_else(|_| "https://app.example".into());
    let certhash = require("WT_GATEWAY_CERTHASH");
    let gateway_url_override = env::var("WT_GATEWAY_URL").ok();

    let hash_bytes = base64url_decode_nopad(&certhash).unwrap_or_else(|e| {
        eprintln!("WT_GATEWAY_CERTHASH decode: {e}");
        std::process::exit(2);
    });
    let digest: [u8; 32] = hash_bytes.as_slice().try_into().unwrap_or_else(|_| {
        eprintln!("WT_GATEWAY_CERTHASH must be 32 bytes");
        std::process::exit(2);
    });

    let session_sk = generate_signing_key();
    let session_pub = public_key_bytes(&session_sk);
    let spk = spk_hash_hex(&session_pub).expect("spk_hash");
    let spk_b64 = base64url_nopad(&session_pub);

    let access = login(&auth_url, &user, &password);
    ensure_room(&world_url, &access, &room_id);
    let (real_ticket, wt_endpoint, wire_cap, room) =
        fetch_guest_ticket(&world_url, &access, &room_id, &spk_b64);

    let url = gateway_url_override.unwrap_or(wt_endpoint.clone());
    let forged = mode == "forged";
    let jwt = if forged {
        forged_ticket(&url, &spk)
    } else {
        real_ticket
    };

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
    let conn = client.connect(connect_opts).await.unwrap_or_else(|e| {
        eprintln!("connect failed: {e}");
        std::process::exit(1);
    });

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .expect("open bi")
        .await
        .expect("bi ready");
    let frame = encode_auth_ticket_frame(&jwt).expect("ticket frame");
    send.write_all(&frame).await.expect("write ticket");

    if forged {
        let closed = tokio::time::timeout(Duration::from_secs(8), conn.closed()).await;
        match closed {
            Ok(err) if is_auth_failed_close(&err) => {
                println!("ok: forged ticket rejected (AuthFailed/AuthTimeout)");
                return;
            }
            Ok(err) => {
                eprintln!("forged closed unexpected: {err:?}");
                std::process::exit(1);
            }
            Err(_) => {
                eprintln!("forged timeout");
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

    conn.send_datagram(encode_space_frame(KIND_INPUT, b"x0167-intent").unwrap())
        .expect("intent datagram");

    let zenoh = require("ZENOH_CONNECT");
    let _ca = require("ZENOH_TLS_ROOT_CA");
    let host_cert = require("ZENOH_HOST_CERT");
    let host_key = require("ZENOH_HOST_KEY");
    let prefix = format!("alchemy/dev/room/{room}/{wire_cap}/");
    if let Ok(p) = env::var("ALCHEMY_ALLOWED_PREFIX") {
        if p != prefix {
            eprintln!("ALCHEMY_ALLOWED_PREFIX={p} != minted {prefix}");
            std::process::exit(2);
        }
    }

    let payload = b"x0167-auth-world-frame";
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

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut last_put = std::time::Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);
    loop {
        if last_put.elapsed() >= Duration::from_millis(400) {
            host.put(&frame_key, payload.to_vec())
                .wait()
                .unwrap_or_else(|e| {
                    eprintln!("host put failed: {e}");
                    std::process::exit(1);
                });
            last_put = std::time::Instant::now();
        }
        if let Ok(Ok(dgram)) =
            tokio::time::timeout(Duration::from_millis(50), conn.receive_datagram()).await
        {
            let data = dgram.to_vec();
            if let Ok((k, p)) = decode_space_frame(&data) {
                if k == KIND_FRAME_DELTA && p == payload {
                    println!("ok: auth+world mint → allocate → KIND_FRAME_DELTA");
                    conn.close(VarInt::from_u32(0), b"done");
                    return;
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            eprintln!("timeout waiting for KIND_FRAME_DELTA");
            std::process::exit(1);
        }
    }
}
