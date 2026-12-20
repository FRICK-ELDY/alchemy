//! Local content-addressed VCS store (x00cd).
//!
//! # Guarantees
//! - Content-addressed local objects and blobs; hash mismatch fails closed.
//! - Local branch / remote-tracking refs reject path traversal and invalid hashes.
//! - `commit` encodes Tree / Commit via `alchemy_protocol::vcs_object`.
//! - `push` runs negotiate → upload missing blobs → push against remote-tracking CAS tip.
//!
//! # Non-guarantees
//! - Clone / fetch / pull / branch switching UI or SSH transport.

mod commit;
mod local;
mod push;
#[cfg(test)]
mod tests;

pub use commit::{CommitRequest, CommitResult, TreeChildSpec};
pub use local::Store;
