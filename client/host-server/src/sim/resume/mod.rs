//! Sim state export / resume (`sim_state` import).
//!
//! Guarantees: quantum-free `SimState` export and fail-closed resume with SceneSnapshot
//! entity materialization, attribute sync, parent bake, and grab restore.
//! Non-guarantees: `drot` restore or network transport.

mod snapshot;
mod state;
