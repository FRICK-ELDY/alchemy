//! Host-signed `EditCommit` ring buffer, `op_chain_hash` folding, and `…/edit_log` catchup queries (S16).
//!
//! Guarantees: `bump_tip_sign_and_log` advances `tip`, folds `op_chain_hash`, signs, and
//! logs atomically under one ledger lock.
//! Non-guarantees: Zenoh transport delivery (handled by [`super::LiveCommitPublisher`]).

use alchemy_protocol::wire_crypto::{sign_edit_commit, SigningKey};
use alchemy_protocol::EditCommit;
use alchemy_shared_sim::{fold_edit_ops_chain, fold_op_chain, CrdtOp, SequencedOp};

use super::{LiveEditLedger, MAX_COMMIT_LOG_LEN};

impl LiveEditLedger {
    /// Configure initial `host_epoch` and host signing key so accepted commits are folded,
    /// signed, and appended to `commit_log` atomically under one ledger lock (S16).
    pub fn configure_host_chain(&mut self, host_epoch: u64, host_key: SigningKey) {
        self.host_epoch = host_epoch;
        self.host_signing_key = Some(host_key);
    }

    /// Advance `tip`, fold `commit.ops` into `op_chain_hash`, sign (if key configured), and
    /// append to `commit_log` atomically under the caller's `&mut self` lock (S16).
    ///
    /// Callers can publish the returned `EditCommit` over Zenoh **after** releasing the lock
    /// without risking out-of-order `commit_log` insertion across `edit_listener` and `host_loop`.
    pub fn bump_tip_sign_and_log(&mut self, mut commit: EditCommit) -> EditCommit {
        let (tip, epoch, hash) = self.bump_tip_and_fold_ops(&commit.ops);
        commit.scene_rev = tip;
        commit.host_epoch = epoch;
        commit.op_chain_hash = hash.to_vec();
        if let Some(ref key) = self.host_signing_key {
            sign_edit_commit(key, &mut commit);
            self.push_signed_commit(commit.clone());
        }
        commit
    }

    /// Advance `tip` by 1 and fold the accepted commit's wire `ops` into [`Self::op_chain_hash`] (S16).
    pub fn bump_tip_and_fold_ops(
        &mut self,
        ops: &[alchemy_protocol::EditOp],
    ) -> (u64, u64, [u8; 32]) {
        let tip = self.bump_tip();
        let epoch = self.host_epoch;
        self.op_chain_hash = fold_edit_ops_chain(&self.op_chain_hash, epoch, tip, ops);
        (tip, epoch, self.op_chain_hash)
    }

    /// Append a host-signed accepted `EditCommit` to the bounded incremental catchup log (S16).
    pub fn push_signed_commit(&mut self, commit: EditCommit) {
        if !commit.accepted || commit.scene_rev == 0 {
            return;
        }
        if let Some(last) = self.commit_log.back() {
            if commit.scene_rev <= last.scene_rev {
                return;
            }
            if commit.scene_rev != last.scene_rev.saturating_add(1) {
                // Non-contiguous gap inside host log: drop stale prefix so queries fail closed.
                self.commit_log.clear();
            }
        }
        self.commit_log.push_back(commit);
        while self.commit_log.len() > MAX_COMMIT_LOG_LEN {
            self.commit_log.pop_front();
        }
    }

    /// Answer an incremental catchup query for commits strictly after `from_scene_rev` (S16).
    ///
    /// Fail-closed: returns `snapshot_required = true` whenever `from_scene_rev == 0` or the
    /// bounded ring buffer no longer covers `from_scene_rev + 1..=self.tip`.
    pub fn query_commits_since(
        &self,
        from_scene_rev: u64,
    ) -> alchemy_protocol::EditCatchupResponse {
        if from_scene_rev == 0 || from_scene_rev > self.tip {
            // Cold client (`from_scene_rev == 0`) or client ahead of host tip
            // (e.g. host restart / generation mismatch): fail closed.
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        if from_scene_rev == self.tip {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: false,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        let wanted_first = from_scene_rev.saturating_add(1);
        let can_serve = self
            .commit_log
            .front()
            .is_some_and(|c| c.scene_rev <= wanted_first)
            && self
                .commit_log
                .back()
                .is_some_and(|c| c.scene_rev == self.tip);
        if !can_serve {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        let commits: Vec<EditCommit> = self
            .commit_log
            .iter()
            .filter(|c| c.scene_rev >= wanted_first)
            .cloned()
            .collect();
        let Ok(expected_len) = usize::try_from(self.tip - from_scene_rev) else {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        };
        if commits.len() != expected_len {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        alchemy_protocol::EditCatchupResponse {
            commits,
            snapshot_required: false,
            latest_scene_rev: self.tip,
            latest_op_chain_hash: self.op_chain_hash.to_vec(),
        }
    }

    /// Fold a confirmed op into [`Self::op_chain_hash`] and return the matching
    /// [`SequencedOp`] (hash + payload are the same fold).
    ///
    /// Call **after** [`Self::bump_tip`] so `room_seq` matches the accepted
    /// `scene_rev`. Does not publish to Zenoh / EditCommit (枠 only).
    ///
    /// Edit* → [`CrdtOp`] rebuild map (host_loop tip wiring):
    /// - Spawn → [`CrdtOp::SpawnNode`]
    /// - Despawn / [`NoteLiveDespawn::Trashed`] → [`CrdtOp::MoveNode`] to
    ///   trash (`TRASH_ENTITY_ID`)
    /// - Despawn / [`NoteLiveDespawn::SessionRecycled`] → hard remove + freelist
    ///   (unsaved session cancel). **Not** MoveNode(TRASH). `bump_tip` may
    ///   still run; do **not** fold a TRASH MoveNode for this path (dedicated
    ///   chain expression undefined — skip fold until one exists).
    /// - Reparent → [`CrdtOp::MoveNode`]
    /// - SetField → [`CrdtOp::SetProperty`]
    // x00e5 枠: host_loop tip-path fold not wired yet (bin dead_code; used in tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn fold_confirmed_op(&mut self, host_epoch: u64, op: CrdtOp) -> SequencedOp {
        debug_assert!(
            self.tip > 0,
            "fold_confirmed_op requires bump_tip first (room_seq must be > 0)"
        );
        self.op_chain_hash = fold_op_chain(&self.op_chain_hash, host_epoch, self.tip, &op);
        SequencedOp {
            host_epoch,
            room_seq: self.tip,
            op_chain_hash: self.op_chain_hash,
            op,
        }
    }
}
