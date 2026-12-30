//! IPC command lines, token checks, and legacy discovery LOOKUP framing.

/// Env: shared secret; when set, standalone host binds `127.0.0.1:0` for IPC.
pub const ENV_TOKEN: &str = "ALCHEMY_HOST_IPC_TOKEN";

/// Env: when `1`, host uses parent-child stdin/stdout pipes (HostSupervisor).
/// Not a secret — credentials travel on the pipe.
pub const ENV_PIPE: &str = "ALCHEMY_HOST_PIPE_IPC";

/// Supervised child→parent ready line (no TCP address).
pub const PIPE_READY_LINE: &str = "READY";

/// Upper bound for one IPC / bootstrap line (JWT + framing).
pub const MAX_IPC_LINE_BYTES: usize = 16 * 1024;

/// Env: loopback `host:port` for clients (launcher fills after reading ready file).
pub const ENV_ADDR: &str = "ALCHEMY_HOST_IPC_ADDR";

/// Env: launcher discovery loopback `host:port` (session-fixed; x0072).
pub const ENV_DISCOVERY_ADDR: &str = "ALCHEMY_LAUNCHER_DISCOVERY_ADDR";

/// Env: when `1`, host treats `ALCHEMY_AUTH_TOKEN` as parent-brokered (x009f).
pub const ENV_AUTH_BROKER: &str = "ALCHEMY_AUTH_BROKER";

/// Env: remaining access JWT TTL seconds for ParentBroker bootstrap (x009f).
pub const ENV_AUTH_EXPIRES_IN: &str = "ALCHEMY_AUTH_EXPIRES_IN";

/// Host process exit code when world refused the host Room Token with `tos_reconsent_required`
/// (x014a). The parent (HostSupervisor) maps it to a re-consent prompt instead of a generic
/// `host exited before ready`. Distinct from 78 (fatal host runtime) used inside `host-server`.
pub const EXIT_TOS_RECONSENT_REQUIRED: i32 = 79;

/// Ready-file line prefix announcing the bound IPC address.
pub const READY_IPC_PREFIX: &str = "ipc=";

/// Read one IPC line with a hard cap of [`MAX_IPC_LINE_BYTES`].
///
/// Returns `Ok(None)` on EOF before any byte. Oversize lines fail closed without
/// allocating the remainder of an unbounded `read_line`.
pub fn read_ipc_line<R: std::io::BufRead>(reader: &mut R) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(i) = available.iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&available[..=i]);
            reader.consume(i + 1);
            break;
        }
        buf.extend_from_slice(available);
        let consumed = available.len();
        reader.consume(consumed);
        if buf.len() > MAX_IPC_LINE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "IPC line exceeds MAX_IPC_LINE_BYTES",
            ));
        }
    }
    if buf.len() > MAX_IPC_LINE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "IPC line exceeds MAX_IPC_LINE_BYTES",
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

/// Format the shutdown request line (includes trailing newline).
pub fn shutdown_line(token: &str) -> String {
    format!("SHUTDOWN {token}\n")
}

/// Format parent→host access JWT push (x009f). `expires_in` is remaining seconds (≥1).
///
/// `access_jwt` must not contain whitespace (JWT compact form).
pub fn auth_push_line(token: &str, expires_in: u64, access_jwt: &str) -> String {
    format!("AUTH_PUSH {token} {expires_in} {access_jwt}\n")
}

/// Format parent→host kick eviction (#405). `sub` must not contain whitespace.
pub fn kick_evict_line(token: &str, sub: &str) -> String {
    format!("KICK_EVICT {token} {sub}\n")
}

/// Format the discovery LOOKUP request line (includes trailing newline).
pub fn lookup_line(token: &str) -> String {
    format!("LOOKUP {token}\n")
}

/// True when `addr` is loopback host:port (`127.0.0.1:` or `localhost:`).
pub fn is_loopback_addr(addr: &str) -> bool {
    let addr = addr.trim();
    addr.starts_with("127.0.0.1:") || addr.starts_with("localhost:")
}

/// Parse a single request line; true only when command is SHUTDOWN and token matches.
pub fn authenticates_shutdown(line: &str, expected_token: &str) -> bool {
    let line = line.trim();
    let Some(rest) = line.strip_prefix("SHUTDOWN") else {
        return false;
    };
    let got = rest.trim();
    !got.is_empty() && got == expected_token
}

/// Parsed `AUTH_PUSH` payload after IPC token authentication (x009f).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPush {
    pub expires_in: u64,
    pub access_jwt: String,
}

/// Parse `AUTH_PUSH <token> <expires_in> <access_jwt>`; `None` when malformed or token mismatch.
pub fn parse_auth_push(line: &str, expected_token: &str) -> Option<AuthPush> {
    let line = line.trim();
    let rest = line.strip_prefix("AUTH_PUSH")?;
    let mut parts = rest.split_whitespace();
    let got = parts.next()?;
    if got.is_empty() || got != expected_token {
        return None;
    }
    let expires_in: u64 = parts.next()?.parse().ok()?;
    if expires_in == 0 {
        return None;
    }
    let access_jwt = parts.next()?;
    if access_jwt.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(AuthPush {
        expires_in,
        access_jwt: access_jwt.to_string(),
    })
}

/// Parse `KICK_EVICT <token> <sub>`; `None` when malformed or token mismatch (#405).
pub fn parse_kick_evict(line: &str, expected_token: &str) -> Option<String> {
    let line = line.trim();
    let rest = line.strip_prefix("KICK_EVICT")?;
    let mut parts = rest.split_whitespace();
    let got = parts.next()?;
    if got.is_empty() || got != expected_token {
        return None;
    }
    let sub = parts.next()?;
    if sub.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(sub.to_string())
}

/// Parse a single discovery request line; true only when LOOKUP and token matches.
pub fn authenticates_lookup(line: &str, expected_token: &str) -> bool {
    let line = line.trim();
    let Some(rest) = line.strip_prefix("LOOKUP") else {
        return false;
    };
    let got = rest.trim();
    !got.is_empty() && got == expected_token
}

/// Format a successful discovery reply (`OK gen=… ipc=…\n`).
pub fn format_lookup_ok(gen: u64, ipc_addr: &str) -> String {
    format!("OK gen={gen} ipc={ipc_addr}\n")
}

/// Error reply for discovery (bad token / not ready).
pub fn format_lookup_err() -> String {
    "ERR\n".to_string()
}

/// Parsed discovery OK reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupOk {
    pub gen: u64,
    pub ipc_addr: String,
}

/// LOOKUP failure after (or before) talking to discovery.
#[derive(Debug)]
pub enum LookupError {
    /// Server replied `ERR\n` (not ready / bad token) — connect succeeded.
    ErrReply,
    /// TCP / read / write failure (includes accept-not-ready races).
    Io(std::io::Error),
    /// Connected but reply was neither OK nor ERR.
    InvalidReply(String),
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ErrReply => write!(f, "discovery returned ERR"),
            Self::Io(err) => write!(f, "{err}"),
            Self::InvalidReply(line) => write!(f, "discovery reply not OK: {line:?}"),
        }
    }
}

impl std::error::Error for LookupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::ErrReply | Self::InvalidReply(_) => None,
        }
    }
}

impl LookupError {
    /// True when the server answered the protocol `ERR` line (not a connect failure).
    pub fn is_err_reply(&self) -> bool {
        matches!(self, Self::ErrReply)
    }
}

/// Parse `OK gen=<u64> ipc=<addr>` (with or without trailing newline).
/// `ipc` must be loopback ([`is_loopback_addr`]); non-loopback → `None`.
pub fn parse_lookup_ok(line: &str) -> Option<LookupOk> {
    let line = line.trim();
    let rest = line.strip_prefix("OK")?;
    let rest = rest.trim();
    let mut gen: Option<u64> = None;
    let mut ipc_addr: Option<String> = None;
    for part in rest.split_whitespace() {
        if let Some(g) = part.strip_prefix("gen=") {
            gen = g.parse().ok();
        } else if let Some(a) = part.strip_prefix("ipc=") {
            let a = a.trim();
            if !a.is_empty() {
                ipc_addr = Some(a.to_string());
            }
        }
    }
    let ipc_addr = ipc_addr?;
    if !is_loopback_addr(&ipc_addr) {
        return None;
    }
    Some(LookupOk {
        gen: gen?,
        ipc_addr,
    })
}
