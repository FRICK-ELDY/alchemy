//! Open a Zenoh client session with mTLS (Apache layer copy of zenoh-connect helpers).
//!
//! # Guarantees
//! - One call → one `zenoh::Session` (no connection pooling / `allowPooling` share).
//! - Uses `ZENOH_TLS_ROOT_CA` when set; explicit cert/key paths for guest identity.
//!
//! # Non-guarantees
//! - CDN / remote edge (D3d: Gateway co-located with zenohd on loopback).
//! - Endpoint validation beyond string insert.

use zenoh::Config;
use zenoh::Wait;

#[derive(Debug)]
pub enum ZenohOpenError {
    Config(String),
    Open(String),
}

impl std::fmt::Display for ZenohOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(s) => write!(f, "zenoh config: {s}"),
            Self::Open(s) => write!(f, "zenoh open: {s}"),
        }
    }
}

impl std::error::Error for ZenohOpenError {}

fn apply_connect_endpoint(config: &mut Config, endpoint: &str) -> Result<(), ZenohOpenError> {
    config
        .insert_json5("mode", r#""client""#)
        .map_err(|e| ZenohOpenError::Config(format!("mode: {e}")))?;
    let endpoints = serde_json::to_string(&vec![endpoint])
        .map_err(|e| ZenohOpenError::Config(format!("endpoints json: {e}")))?;
    config
        .insert_json5("connect/endpoints", &endpoints)
        .map_err(|e| ZenohOpenError::Config(format!("connect: {e}")))?;
    Ok(())
}

fn apply_tls_root_ca(config: &mut Config) -> Result<(), ZenohOpenError> {
    let Ok(ca) = std::env::var("ZENOH_TLS_ROOT_CA") else {
        return Ok(());
    };
    if ca.is_empty() {
        return Ok(());
    }
    let value = serde_json::to_string(&ca)
        .map_err(|e| ZenohOpenError::Config(format!("root ca json: {e}")))?;
    config
        .insert_json5("transport/link/tls/root_ca_certificate", &value)
        .map_err(|e| ZenohOpenError::Config(format!("root ca: {e}")))?;
    Ok(())
}

fn apply_mtls(
    config: &mut Config,
    connect_cert: &str,
    connect_key: &str,
) -> Result<(), ZenohOpenError> {
    config
        .insert_json5("transport/link/tls/enable_mtls", "true")
        .map_err(|e| ZenohOpenError::Config(format!("enable_mtls: {e}")))?;
    let cert = serde_json::to_string(connect_cert)
        .map_err(|e| ZenohOpenError::Config(format!("cert json: {e}")))?;
    let key = serde_json::to_string(connect_key)
        .map_err(|e| ZenohOpenError::Config(format!("key json: {e}")))?;
    config
        .insert_json5("transport/link/tls/connect_certificate", &cert)
        .map_err(|e| ZenohOpenError::Config(format!("connect_certificate: {e}")))?;
    config
        .insert_json5("transport/link/tls/connect_private_key", &key)
        .map_err(|e| ZenohOpenError::Config(format!("connect_private_key: {e}")))?;
    Ok(())
}

/// Open a client session with explicit mTLS PEMs (1 WT = 1 Session).
pub fn open_client_mtls(
    endpoint: &str,
    connect_cert: &str,
    connect_key: &str,
) -> Result<zenoh::Session, ZenohOpenError> {
    let mut config = Config::default();
    apply_connect_endpoint(&mut config, endpoint)?;
    apply_tls_root_ca(&mut config)?;
    apply_mtls(&mut config, connect_cert, connect_key)?;
    zenoh::open(config)
        .wait()
        .map_err(|e| ZenohOpenError::Open(e.to_string()))
}
