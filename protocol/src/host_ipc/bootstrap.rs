//! Supervised pipe bootstrap: cryptographic IPC token and first-line handshake.

use super::lines::MAX_IPC_LINE_BYTES;
use rand::rngs::OsRng;
use rand::RngCore;

/// Cryptographic IPC secret as 32 lowercase hex chars (16 `OsRng` bytes).
pub fn make_ipc_token() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Parent-brokered access JWT delivered on the supervised pipe (never via env).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentBrokerBootstrap {
    pub expires_in: u64,
    pub access_jwt: String,
}

/// First line on the supervised pipe: IPC token plus optional ParentBroker JWT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisedBootstrap {
    pub ipc_token: String,
    pub broker: Option<ParentBrokerBootstrap>,
}

/// Format the supervised bootstrap line (includes trailing newline).
///
/// `broker` is `None` for durable auth. JWT compact form must not contain whitespace.
pub fn bootstrap_line(token: &str, broker: Option<(u64, &str)>) -> String {
    match broker {
        Some((expires_in, jwt)) => format!("BOOTSTRAP {token} 1 {expires_in} {jwt}\n"),
        None => format!("BOOTSTRAP {token} 0 0 -\n"),
    }
}

/// Parse [`bootstrap_line`]. `None` when malformed, token empty, or JWT has whitespace.
pub fn parse_bootstrap(line: &str) -> Option<SupervisedBootstrap> {
    if line.len() > MAX_IPC_LINE_BYTES {
        return None;
    }
    let line = line.trim();
    let rest = line.strip_prefix("BOOTSTRAP")?;
    let mut parts = rest.split_whitespace();
    let token = parts.next()?;
    if token.is_empty() {
        return None;
    }
    let broker_flag = parts.next()?;
    let expires_in: u64 = parts.next()?.parse().ok()?;
    let jwt = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    match broker_flag {
        "0" => {
            if expires_in != 0 || jwt != "-" {
                return None;
            }
            Some(SupervisedBootstrap {
                ipc_token: token.to_string(),
                broker: None,
            })
        }
        "1" => {
            if expires_in == 0 || jwt.is_empty() || jwt == "-" {
                return None;
            }
            Some(SupervisedBootstrap {
                ipc_token: token.to_string(),
                broker: Some(ParentBrokerBootstrap {
                    expires_in,
                    access_jwt: jwt.to_string(),
                }),
            })
        }
        _ => None,
    }
}
