//! Client Intent session key (x0023 / x003e / x0081 / x00b2).
//!
//! Guarantees: bind Intent carries Room Token until enough successful puts; steady
//! Intents are Ed25519-signed thereafter. Room Token must be issued for this
//! session_pub (`cnf.spk`, x003e). Edit-lane Spawn/Despawn/Reparent/SetField/Save (and legacy
//! inventory JSON helpers) reuse the same key with a separate `control_seq` — no Room Token on Zenoh.
//! Non-guarantees: host acceptance ack (Zenoh put ≠ verify); key persistence across restart.

mod edit_ops;
mod session;
#[cfg(test)]
mod tests;

pub use edit_ops::EditReparentSpec;
pub use session::{IntentBody, IntentSession};
