//! Room Save orchestration and ledger-to-world patch extraction (`s-1104`).
//!
//! Guarantees: collects live poses + pending spawns/created_nodes/duplicates/despawns/parents/
//! fields/components (excluding volatile session UI subtrees) into a packed-CAS world Save,
//! installs newer canonical scene, and triggers `force_reseal`.
//! Non-guarantees: HTTP writer authorization (enforced by world-server and upstream control gate).

mod apply;
mod extract;
mod pose;

#[cfg(test)]
mod tests;

pub(super) use apply::apply_save;
#[cfg(test)]
pub(super) use extract::save_patches_from_ledger;
