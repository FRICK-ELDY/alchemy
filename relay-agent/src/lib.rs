//! Alchemy Relay Agent (x004e / x0068 / x007a / x0088 / x0157 / P0-4 / P1-5).
//!
//! Guarantees: `POST /v1/allocate` verifies Allocation Token (`aud=alchemy-relay`) via world JWKS
//! (soft refresh + hard TTL), then **signs a client-supplied CSR** with forced CN
//! `alchemy-host` / `alchemy-guest` whose **NotAfter ≈ `expires_in` (300s)**. Response has
//! **no private key** (`key_pem` removed). Non-loopback cleartext bind is refused at startup.
//! Body size, in-flight concurrency, and `jti` reuse are bounded. After JWT verify, **sub + peer
//! IP** epoch short/long throughput (x0088; AlchemyRateLimit-shaped) rejects before OpenSSL.
//! Under loopback/tunnel, peer IP is often `127.0.0.1` so the IP axis is process-wide. Optional
//! loopback `/metrics` + `room_jti` log correlation (x007a).
//!
//! **x0157 / 案 A′:** `POST /v1/wt/allocate` verifies a world-issued **WT ticket** (claim contract
//! from [`alchemy_protocol::wt_ticket`], no local vector copy) + CSR, checks binding
//! `room_id`/`wire_cap`/`aud`/`role`, then signs a guest cert with site CA. Ticket-less CSR is
//! refused on this path; native Allocation allocate remains separate.
//!
//! JWKS fetch uses **ureq** (x00d3 / P2-7; no curl subprocess). OpenSSL remains for CSR signing
//! and must be **3.4+** (`x509 -not_before/-not_after`); startup refuses an older or unknown
//! binary with an explicit error (P1-5, see `openssl_version`).
//!
//! Non-guarantees: distributed cross-process CCU counters, multi-relay auto-discovery, L7 Zenoh
//! proxy, TLS-terminated non-loopback, distributed rate counters, `X-Forwarded-For`, Kick/revoke.

mod agent_state;
mod capacity;
mod csr_signer;
mod http_server;
mod http_wire;
mod metrics;
mod openssl_version;
mod throughput;
mod wt_allocate;

#[cfg(test)]
mod tests;

pub use agent_state::{
    AgentState, AllocClaims, AllocateResponse, JtiDedupe, AUDIENCE, CERT_TTL_SECS, CN_GUEST,
    CN_HOST, ISSUER, JTI_DEDUP_TTL, JWKS_HARD_TTL, JWKS_SOFT_TTL, MAX_BODY_BYTES, MAX_CONNECTIONS,
    MAX_HEADER_BYTES, MAX_IN_FLIGHT, MAX_UNKNOWN_KID_ENTRIES, UNKNOWN_KID_COOLDOWN,
};
pub use capacity::{
    AllocationCapacity, CapacityAcquire, CapacityError, CapacityLimits, CapacitySnapshot,
    DEFAULT_CAPACITY_RETRY_AFTER_SECS, DEFAULT_HARD_LIMIT, DEFAULT_SOFT_LIMIT,
};
pub use csr_signer::asn1_utc_from_unix;
pub use http_server::{handle_client, run};
pub use http_wire::{
    content_length, content_length_over_limit, ensure_bound_loopback, find_body_start,
    is_loopback_listen, write_http, write_http_retry_after,
};

#[cfg(test)]
pub(crate) use agent_state::KeyCache;
#[cfg(test)]
pub(crate) use csr_signer::run_openssl;
