//! Platform-independent client core logic (S21).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`
//! - Compiles cleanly for `wasm32-unknown-unknown --release`
//! - Zero OS / network / window / XR dependencies (`zenoh`, `ureq`, `openxr`, `ash`, `keyring`, `libc`)
//! - Zero `std::thread` or `std::time::Instant` in production code
//!
//! # Non-guarantees
//! - Native transport adapters (`zenoh`, HTTP) and GPU command encoding (`wgpu`) remain in `client/app`.

#![forbid(unsafe_code)]

pub mod clock;
pub mod transport;

pub use clock::{Clock, ManualClock};
pub use transport::{SpaceTransport, SubscriptionId, TransportError};
