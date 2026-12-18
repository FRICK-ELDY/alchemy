//! SoftLease visibility cache from EditCommit (x00f3 / F1-2).
//!
//! Guarantees: short-lived per-entity holder hints from Commit
//! (`lease_holder_actor_id` + SoftLease-gated ops); TTL ≈ host SoftLease at **60Hz**
//! (`SOFT_LEASE_TTL_TICKS` wall-clock). Despawn accept clears the entity hint.
//! Non-guarantees: full SoftLease table sync; Presence display names; physical Grab;
//! exact sync with host when physics Hz ≠ 60 (chrome may drop early / linger briefly).

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::time::{Duration, Instant};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::EditCommit;
use alchemy_shared_sim::SOFT_LEASE_TTL_TICKS;

/// Wall-clock TTL matching host SoftLease (~60 ticks @ **assumed 60Hz**).
///
/// Host `lease_tick` advances with physics Hz; if the host runs slower/faster than
/// 60Hz, chrome expiry drifts from the real SoftLease table (documented non-guarantee).
pub const SOFT_LEASE_HINT_TTL: Duration = Duration::from_millis(SOFT_LEASE_TTL_TICKS * 1000 / 60);

/// One SoftLease chrome hint for an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftLeaseHint {
    pub holder_actor_id: u64,
    pub expires_at: Instant,
}

/// Co-editing 3D presence classification for an active SoftLease holder (S10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoeditPresenceKind {
    /// Local user currently holds the entity SoftLease.
    SelfEditing,
    /// Another peer currently holds the entity SoftLease.
    PeerEditing,
}

impl SoftLeaseHint {
    #[inline]
    pub fn is_active(self, now: Instant) -> bool {
        self.expires_at > now && self.holder_actor_id != 0
    }
}

/// Local SoftLease visibility table (Published / Epoch 非汚染).
#[derive(Clone, Debug, Default)]
pub struct SoftLeaseHintTable {
    by_entity: HashMap<u32, SoftLeaseHint>,
}

impl SoftLeaseHintTable {
    /// Drop all expired entries (call on Commit fold / chrome refresh).
    pub fn purge_expired(&mut self, now: Instant) {
        self.by_entity.retain(|_, h| h.is_active(now));
    }

    /// Active holder for `entity_id`, if any (purges expired globally first).
    pub fn holder_of(&mut self, entity_id: u32, now: Instant) -> Option<u64> {
        self.purge_expired(now);
        self.by_entity
            .get(&entity_id)
            .map(|h| h.holder_actor_id)
            .filter(|&id| id != 0)
    }

    /// Fill `out` with all active co-editing SoftLease presences classified against `local_actor_id` (S10).
    ///
    /// Clears `out` first and reuses its allocation so per-frame render paths avoid heap churn.
    pub fn fill_active_presence(
        &mut self,
        now: Instant,
        local_actor_id: u64,
        out: &mut HashMap<u32, CoeditPresenceKind>,
    ) {
        out.clear();
        self.purge_expired(now);
        for (&entity_id, hint) in &self.by_entity {
            if hint.holder_actor_id == 0 {
                continue;
            }
            let kind = if local_actor_id != 0 && hint.holder_actor_id == local_actor_id {
                CoeditPresenceKind::SelfEditing
            } else {
                CoeditPresenceKind::PeerEditing
            };
            out.insert(entity_id, kind);
        }
    }

    /// Snapshot of all active co-editing SoftLease presences classified against `local_actor_id` (S10).
    #[cfg(test)]
    pub fn active_presence(
        &mut self,
        now: Instant,
        local_actor_id: u64,
    ) -> HashMap<u32, CoeditPresenceKind> {
        let mut out = HashMap::with_capacity(self.by_entity.len());
        self.fill_active_presence(now, local_actor_id, &mut out);
        out
    }

    /// Fold an EditCommit into the hint table.
    pub fn note_commit(&mut self, commit: &EditCommit, now: Instant) {
        self.purge_expired(now);

        // Accepted Despawn: entity is gone — drop stale chrome before id reuse.
        if commit.accepted {
            if let Some(Op::Despawn(d)) = commit.ops.first().and_then(|o| o.op.as_ref()) {
                self.by_entity.remove(&d.entity_id);
                return;
            }
        }

        let holder = commit.lease_holder_actor_id;
        if holder == 0 {
            return;
        }
        let Some(entity_id) = soft_lease_entity_from_commit(commit) else {
            return;
        };
        // Accept of SoftLease-gated ops, or SOFT_LEASE reject — both name a holder.
        let soft_lease_reject =
            !commit.accepted && commit.reject_reason == alchemy_protocol::edit_reject::SOFT_LEASE;
        if !(commit.accepted || soft_lease_reject) {
            return;
        }
        self.by_entity.insert(
            entity_id,
            SoftLeaseHint {
                holder_actor_id: holder,
                expires_at: now + SOFT_LEASE_HINT_TTL,
            },
        );
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_entity.len()
    }
}

/// Entity SoftLease applies to (Reparent child / SetField target).
pub fn soft_lease_entity_from_commit(commit: &EditCommit) -> Option<u32> {
    let op = commit.ops.first()?.op.as_ref()?;
    match op {
        Op::Reparent(r) => Some(r.child_entity_id),
        Op::SetField(f) => Some(f.entity_id),
        Op::AttachComponent(a) => Some(a.entity_id),
        Op::Duplicate(d) => (d.new_root_entity_id != 0).then_some(d.new_root_entity_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::{EditDespawn, EditOp, EditSetField};

    fn set_field_commit_for(
        entity_id: u32,
        accepted: bool,
        reason: u32,
        holder: u64,
    ) -> EditCommit {
        EditCommit {
            scene_rev: 1,
            op_id: 1,
            author_session_pub: vec![],
            accepted,
            reject_reason: reason,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id,
                    field_id: 1,
                    value: vec![],
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            }],
            host_sig: vec![],
            lease_holder_actor_id: holder,
            op_chain_hash: vec![],
            host_epoch: 0,
        }
    }

    fn set_field_commit(accepted: bool, reason: u32, holder: u64) -> EditCommit {
        set_field_commit_for(42, accepted, reason, holder)
    }

    fn despawn_accept(entity_id: u32) -> EditCommit {
        EditCommit {
            scene_rev: 2,
            op_id: 2,
            author_session_pub: vec![],
            accepted: true,
            reject_reason: 0,
            ops: vec![EditOp {
                op: Some(Op::Despawn(EditDespawn { entity_id })),
            }],
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: vec![],
            host_epoch: 0,
        }
    }

    #[test]
    fn soft_lease_reject_stores_holder() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        table.note_commit(
            &set_field_commit(false, alchemy_protocol::edit_reject::SOFT_LEASE, 99),
            now,
        );
        assert_eq!(table.holder_of(42, now), Some(99));
        assert_eq!(table.holder_of(7, now), None);
    }

    #[test]
    fn accept_with_holder_stores_hint() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        table.note_commit(&set_field_commit(true, 0, 7), now);
        assert_eq!(table.holder_of(42, now), Some(7));
    }

    #[test]
    fn zero_holder_ignored() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        table.note_commit(
            &set_field_commit(false, alchemy_protocol::edit_reject::SOFT_LEASE, 0),
            now,
        );
        assert_eq!(table.len(), 0);
    }

    #[test]
    fn expired_hint_cleared() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        table.note_commit(&set_field_commit(true, 0, 3), now);
        let later = now + SOFT_LEASE_HINT_TTL + Duration::from_millis(1);
        assert_eq!(table.holder_of(42, later), None);
        assert_eq!(
            table.len(),
            0,
            "purge drops expired without selecting that entity"
        );
    }

    #[test]
    fn despawn_accept_clears_hint() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        table.note_commit(&set_field_commit(true, 0, 7), now);
        assert_eq!(table.holder_of(42, now), Some(7));
        table.note_commit(&despawn_accept(42), now);
        assert_eq!(table.holder_of(42, now), None);
    }

    #[test]
    fn purge_expired_on_unrelated_read() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        table.note_commit(&set_field_commit(true, 0, 3), now);
        let later = now + SOFT_LEASE_HINT_TTL + Duration::from_millis(1);
        // Reading a different entity still purges the expired one.
        assert_eq!(table.holder_of(99, later), None);
        assert_eq!(table.len(), 0);
    }

    #[test]
    fn active_presence_classifies_self_and_peer_and_purges_expired() {
        let mut table = SoftLeaseHintTable::default();
        let now = Instant::now();
        let c_self = set_field_commit_for(100, true, 0, 10);
        let c_peer = set_field_commit_for(200, true, 0, 20);
        table.note_commit(&c_self, now);
        table.note_commit(&c_peer, now);

        let presence = table.active_presence(now, 10);
        assert_eq!(presence.get(&100), Some(&CoeditPresenceKind::SelfEditing));
        assert_eq!(presence.get(&200), Some(&CoeditPresenceKind::PeerEditing));
        assert_eq!(presence.len(), 2);

        // Local actor unknown (0) treats all active holders as peer editing.
        let presence_unknown = table.active_presence(now, 0);
        assert_eq!(
            presence_unknown.get(&100),
            Some(&CoeditPresenceKind::PeerEditing)
        );

        let expired = now + SOFT_LEASE_HINT_TTL + Duration::from_millis(1);
        assert!(table.active_presence(expired, 10).is_empty());
    }
}
