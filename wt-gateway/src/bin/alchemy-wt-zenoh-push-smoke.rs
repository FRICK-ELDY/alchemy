//! x0161: Host frame put → Guest [`ZenohRoomBus`] subscribe → [`NarrowJoinBridge`] drain.
//!
//! Env (all required):
//! - `ZENOH_CONNECT` — e.g. `tls/127.0.0.1:7547`
//! - `ZENOH_TLS_ROOT_CA` — WAN CA PEM path
//! - `ALCHEMY_ALLOWED_PREFIX` — trailing `/` P2 prefix
//! - `ZENOH_HOST_CERT` / `ZENOH_HOST_KEY` — CN=`alchemy-host`
//! - `ZENOH_GUEST_CERT` / `ZENOH_GUEST_KEY` — CN=`alchemy-guest`
//!
//! ```text
//! cargo run -p alchemy-wt-gateway --bin alchemy-wt-zenoh-push-smoke
//! ```

use std::env;
use std::thread;
use std::time::Duration;

use alchemy_protocol::space_transport::{frame_bus_key, PathLimits};
use alchemy_wt_gateway::{open_client_mtls, NarrowJoinBridge, ZenohRoomBus, KIND_FRAME_DELTA};
use zenoh::Wait;

fn require(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| {
        eprintln!("missing env {name}");
        std::process::exit(2);
    })
}

fn main() {
    let endpoint = require("ZENOH_CONNECT");
    let _ca = require("ZENOH_TLS_ROOT_CA"); // applied via env inside open_client_mtls
    let prefix = require("ALCHEMY_ALLOWED_PREFIX");
    let host_cert = require("ZENOH_HOST_CERT");
    let host_key = require("ZENOH_HOST_KEY");
    let guest_cert = require("ZENOH_GUEST_CERT");
    let guest_key = require("ZENOH_GUEST_KEY");

    if !prefix.ends_with('/') {
        eprintln!("ALCHEMY_ALLOWED_PREFIX must end with /");
        std::process::exit(2);
    }

    let frame_key = frame_bus_key(&prefix);
    let payload = b"x0161-zenoh-push-frame";

    let open_deadline = std::time::Instant::now() + Duration::from_secs(30);
    let guest = loop {
        match ZenohRoomBus::open_mtls(&endpoint, &prefix, &guest_cert, &guest_key) {
            Ok(bus) => break bus,
            Err(e) if std::time::Instant::now() < open_deadline => {
                eprintln!("guest open retry: {e}");
                thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                eprintln!("guest open failed: {e}");
                std::process::exit(1);
            }
        }
    };
    let mut bridge = NarrowJoinBridge::new(guest, 1, PathLimits::default());
    bridge.subscribe_room_frame().unwrap_or_else(|e| {
        eprintln!("subscribe failed: {e}");
        std::process::exit(1);
    });

    // Allow interest to propagate on the router before Host put.
    thread::sleep(Duration::from_millis(200));

    let host = loop {
        match open_client_mtls(&endpoint, &host_cert, &host_key) {
            Ok(s) => break s,
            Err(e) if std::time::Instant::now() < open_deadline => {
                eprintln!("host open retry: {e}");
                thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                eprintln!("host open failed: {e}");
                std::process::exit(1);
            }
        }
    };
    host.put(&frame_key, payload.to_vec())
        .wait()
        .unwrap_or_else(|e| {
            eprintln!("host put failed: {e}");
            std::process::exit(1);
        });

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        for out in bridge.drain_frame_outbound() {
            match out {
                alchemy_wt_gateway::BridgeOutcome::DatagramEcho { data }
                | alchemy_wt_gateway::BridgeOutcome::UniEcho { data, .. } => {
                    if data.len() >= 6 {
                        let kind = u16::from_be_bytes([data[0], data[1]]);
                        let body = &data[6..];
                        if kind == KIND_FRAME_DELTA && body == payload {
                            println!("ok: host put → guest KIND_FRAME_DELTA");
                            return;
                        }
                    }
                }
                _ => {}
            }
        }
        if std::time::Instant::now() >= deadline {
            eprintln!("timeout waiting for KIND_FRAME_DELTA");
            std::process::exit(1);
        }
        thread::sleep(Duration::from_millis(20));
    }
}
