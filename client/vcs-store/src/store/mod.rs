//! Local content-addressed VCS store (x00cd).
//!
//! # Guarantees
//! - Content-addressed local objects and blobs; hash mismatch fails closed.
//! - CAS path components accept only 64-char hex; writes publish via temp-file rename.
//! - Local branch / remote-tracking refs reject path traversal and invalid hashes.
//! - `commit` encodes Tree / Commit via `alchemy_protocol::vcs_object`.
//! - `push` runs negotiate → upload missing blobs → push against remote-tracking CAS tip.
//! - Negotiate replies may name only hashes from the request; blob / object bytes are
//!   re-hashed before upload.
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
