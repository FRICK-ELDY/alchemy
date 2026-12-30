//! Standalone host ready-file body helpers (`ALCHEMY_HOST_READY_FILE`).

use super::lines::READY_IPC_PREFIX;

/// Build ready-file body: `ready\n` plus optional `ipc=…\n`.
pub fn ready_file_body(ipc_addr: Option<&str>) -> String {
    match ipc_addr {
        Some(addr) if !addr.is_empty() => format!("ready\n{READY_IPC_PREFIX}{addr}\n"),
        _ => "ready\n".to_string(),
    }
}

/// Extract `ipc=host:port` from a ready-file body, if present.
pub fn parse_ready_ipc_addr(body: &str) -> Option<String> {
    for line in body.lines() {
        let line = line.trim();
        if let Some(addr) = line.strip_prefix(READY_IPC_PREFIX) {
            let addr = addr.trim();
            if !addr.is_empty() {
                return Some(addr.to_string());
            }
        }
    }
    None
}
