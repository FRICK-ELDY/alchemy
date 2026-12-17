//! Edit-lane to physics-tick inbox (`LiveEditInbox`) and Zenoh `EditCommit` publisher
//! (`LiveCommitPublisher`).
//!
//! Guarantees: `LiveCommitPublisher` seals commits with room AEAD and signs unsigned commits
//! before publishing to Zenoh.
//! Non-guarantees: ledger locking or `tip` sequencing (caller signs under ledger lock).

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_edit_commit, SigningKey};
use alchemy_protocol::{EditCommit, EditProposal, Message};
use zenoh::Wait;

use crate::room_aead::{self, SharedRoomAead};

use super::ReadyLiveEdit;

pub struct LiveEditInbox {
    rx: Mutex<Receiver<ReadyLiveEdit>>,
}

impl LiveEditInbox {
    pub fn pair() -> (Sender<ReadyLiveEdit>, Self) {
        let (tx, rx) = mpsc::channel();
        (tx, Self { rx: Mutex::new(rx) })
    }

    pub fn try_recv(&self) -> Option<ReadyLiveEdit> {
        self.rx.lock().ok()?.try_recv().ok()
    }

    pub fn try_recv_n(&self, max: usize) -> Vec<ReadyLiveEdit> {
        let mut out = Vec::new();
        for _ in 0..max {
            match self.try_recv() {
                Some(r) => out.push(r),
                None => break,
            }
        }
        out
    }

    #[cfg(test)]
    pub fn empty_for_test() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self { rx: Mutex::new(rx) }
    }
}

/// Publishes accept `EditCommit` after barrier (host physics tick).
pub struct LiveCommitPublisher {
    session: zenoh::Session,
    edit_key: String,
    room_id: String,
    room_aead: SharedRoomAead,
    host_key: SigningKey,
}

impl LiveCommitPublisher {
    pub fn new(
        session: zenoh::Session,
        edit_key: String,
        room_id: String,
        room_aead: SharedRoomAead,
        host_key: SigningKey,
    ) -> Self {
        Self {
            session,
            edit_key,
            room_id,
            room_aead,
            host_key,
        }
    }

    /// Publish an already-signed `EditCommit` (used after atomic lock-scoped sign & log · S16).
    pub fn put_signed_commit(&self, commit: &EditCommit) {
        let plain = if commit.host_sig.is_empty() {
            let mut signed = commit.clone();
            sign_edit_commit(&self.host_key, &mut signed);
            signed.encode_to_vec()
        } else {
            commit.encode_to_vec()
        };
        match room_aead::seal_shared(&self.room_aead, &self.room_id, AeadKind::EditCommit, &plain) {
            Ok(env) => {
                if let Err(e) = self.session.put(&self.edit_key, env).wait() {
                    log::warn!("live EditCommit put failed: {e}");
                }
            }
            Err(e) => log::warn!("live EditCommit seal failed: {e}"),
        }
    }

    /// Build an unsigned host-originated `EditCommit` for Dual-AST Ring 1 ops (S15 / S16).
    pub fn make_host_ops_commit(&self, ops: &[alchemy_protocol::EditOp]) -> EditCommit {
        EditCommit {
            scene_rev: 0,
            op_id: 0,
            author_session_pub: alchemy_protocol::wire_crypto::public_key_bytes(&self.host_key)
                .to_vec(),
            accepted: true,
            reject_reason: alchemy_protocol::edit_reject::NONE,
            ops: ops.to_vec(),
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: vec![],
            host_epoch: 0,
        }
    }

    /// Build an unsigned accepted `EditCommit` from a client proposal (S16).
    pub fn make_accept_commit(proposal: &EditProposal, lease_holder_actor_id: u64) -> EditCommit {
        EditCommit {
            scene_rev: 0,
            op_id: proposal.op_id,
            author_session_pub: proposal.session_pub.clone(),
            accepted: true,
            reject_reason: alchemy_protocol::edit_reject::NONE,
            ops: proposal.ops.clone(),
            host_sig: vec![],
            lease_holder_actor_id,
            op_chain_hash: vec![],
            host_epoch: 0,
        }
    }

    /// Queue / barrier / inbox failure NACK (tip unchanged).
    pub fn publish_reject(&self, proposal: &EditProposal, reason: u32, scene_rev: u64) {
        let mut commit = EditCommit {
            scene_rev,
            op_id: proposal.op_id,
            author_session_pub: proposal.session_pub.clone(),
            accepted: false,
            reject_reason: reason,
            ops: proposal.ops.clone(),
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: vec![],
            host_epoch: 0,
        };
        sign_edit_commit(&self.host_key, &mut commit);
        let plain = commit.encode_to_vec();
        match room_aead::seal_shared(&self.room_aead, &self.room_id, AeadKind::EditCommit, &plain) {
            Ok(env) => {
                if let Err(e) = self.session.put(&self.edit_key, env).wait() {
                    log::warn!("live EditCommit reject put failed: {e}");
                }
            }
            Err(e) => log::warn!("live EditCommit reject seal failed: {e}"),
        }
    }
}
