//! x0166 / x0168: serve fixture JWKS for Compose prod-gateway smoke.
//!
//! Env:
//! - `ALCHEMY_JWKS_BIND` — listen addr (default `127.0.0.1:0`)
//! - `ALCHEMY_JWKS_PUBLIC_URL` — advertised URL (default `http://{bind}/.well-known/jwks.json`)
//! - `ALCHEMY_JWKS_URL_FILE` — write the advertised URL then serve
//!
//! ```text
//! cargo run -p alchemy-wt-gateway --bin alchemy-wt-jwks-serve
//! ```

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

const JWKS_BODY: &str = include_str!("../../testdata/jwks/jwks.json");

fn main() {
    let body = Arc::new(JWKS_BODY.to_string());
    let bind = env::var("ALCHEMY_JWKS_BIND").unwrap_or_else(|_| "127.0.0.1:0".into());
    let listener = TcpListener::bind(&bind).unwrap_or_else(|e| {
        eprintln!("bind {bind}: {e}");
        std::process::exit(1);
    });
    let addr = listener.local_addr().expect("addr");
    let url = env::var("ALCHEMY_JWKS_PUBLIC_URL")
        .unwrap_or_else(|_| format!("http://{addr}/.well-known/jwks.json"));
    if let Ok(path) = env::var("ALCHEMY_JWKS_URL_FILE") {
        fs::write(&path, &url).unwrap_or_else(|e| {
            eprintln!("write ALCHEMY_JWKS_URL_FILE: {e}");
            std::process::exit(2);
        });
    }
    eprintln!("alchemy-wt-jwks-serve: {url} (listen {addr})");
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let body = Arc::clone(&body);
        thread::spawn(move || {
            let mut stream = stream;
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let ok = req.starts_with("GET ") && req.contains("/.well-known/jwks.json");
            let (status, payload) = if ok {
                ("200 OK", body.as_str())
            } else {
                ("404 Not Found", "{\"error\":\"not_found\"}")
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });
    }
}
