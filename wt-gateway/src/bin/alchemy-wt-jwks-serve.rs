//! x0166: serve `testdata/jwks/jwks.json` on loopback for Compose prod-gateway smoke.
//!
//! Env:
//! - `ALCHEMY_JWKS_URL_FILE` — write `http://127.0.0.1:PORT/.well-known/jwks.json` then serve
//!
//! ```text
//! cargo run -p alchemy-wt-gateway --bin alchemy-wt-jwks-serve
//! ```

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

fn main() {
    let body = Arc::new(
        fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/jwks/jwks.json"),
        )
        .expect("testdata/jwks/jwks.json"),
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind jwks");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}/.well-known/jwks.json");
    if let Ok(path) = env::var("ALCHEMY_JWKS_URL_FILE") {
        fs::write(&path, &url).unwrap_or_else(|e| {
            eprintln!("write ALCHEMY_JWKS_URL_FILE: {e}");
            std::process::exit(2);
        });
    }
    eprintln!("alchemy-wt-jwks-serve: {url}");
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
