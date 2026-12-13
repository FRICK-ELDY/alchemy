//! x0165: static `shell.js` S0 wiring contract (login → tokens → session_sk → lease).
//!
//! # Guarantees
//! - Documents constants the static shell must keep in lockstep with protocol / lease.
//! - [`LEASE_POP_PREFIX`] matches [`alchemy_protocol::wt_lease::lease_pop_signing_bytes`].
//!
//! # Non-guarantees
//! - Browser `fetch` / `SubtleCrypto` execution (shell.js owns that path).
//! - wasm-bindgen packaging; Chrome CI; Remember Me (S1).

use alchemy_protocol::wt_lease::{KIND_LEASE_RENEW, LEASE_RENEW_HINT_SECS};

/// Suggested renew cadence mirrored by `shell.js` (`RENEW_HINT_SECS`).
pub const SHELL_RENEW_HINT_SECS: u64 = LEASE_RENEW_HINT_SECS;

/// Control-stream lease renew kind mirrored by `shell.js`.
pub const SHELL_KIND_LEASE_RENEW: u16 = KIND_LEASE_RENEW;

/// Canonical PoP message prefix (`alchemy/wt-lease/v1|`).
pub const LEASE_POP_PREFIX: &str = "alchemy/wt-lease/v1|";

/// Auth login path suffix used by `login_s0` / shell.
pub const AUTH_LOGIN_PATH: &str = "/api/v1/auth/login";

/// World tokens path template fragment (`/api/v1/rooms/{id}/tokens`).
pub const WORLD_TOKENS_PATH_SUFFIX: &str = "/tokens";

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::wt_lease::lease_pop_signing_bytes;

    #[test]
    fn pop_prefix_matches_protocol_canonical() {
        let msg = lease_pop_signing_bytes("sub", "room", "jti", 1, b"n");
        let prefix = LEASE_POP_PREFIX.as_bytes();
        assert!(msg.starts_with(prefix));
        assert_eq!(SHELL_RENEW_HINT_SECS, 240);
        assert_eq!(SHELL_KIND_LEASE_RENEW, 0x0016);
    }

    #[test]
    fn login_path_is_s0_surface() {
        assert!(AUTH_LOGIN_PATH.ends_with("/login"));
        assert!(WORLD_TOKENS_PATH_SUFFIX.ends_with("/tokens"));
    }
}
