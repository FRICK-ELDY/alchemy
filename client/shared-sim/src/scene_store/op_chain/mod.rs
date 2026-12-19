//! Host-sequenced op chain hash (x00e5 / S16).
//!
//! Guarantees: deterministic [`digest_crdt_op`] / [`digest_edit_ops`] +
//! [`fold_op_chain_hash`] / [`fold_edit_ops_chain`]; domain-separated canonical
//! bytes ([`OP_CHAIN_DOMAIN`]); [`SequencedOp`] data shape matching roadmap §6
//! (Phase 1b `EntityId` keys). Carried on `EditCommit.op_chain_hash` and
//! verified on live commits & incremental `edit_log` catchup (S16).
//! Non-guarantees: World.Verifier Spot-Check stats (Proprietary — OSS Behaviour
//! injection only).
//!
//! Hash primitive: [`alchemy_protocol::blake3_hash_32`] (general BLAKE3), **not**
//! SetField [`alchemy_protocol::field_value_hash`] semantics. Same blake3 crate
//! via protocol; do not treat SetField lock-hash format changes as op_chain
//! schema changes (domain prefix owns the op_chain schema).

use alchemy_protocol::blake3_hash_32;

use super::{CrdtOp, OpTimestamp, PropValue};

/// Domain separation prefix for op_chain digests / folds (v1).
///
/// Bump / rename when tag numbering or canonical layout changes incompatibly
/// (before PROTOCOL_PIN carriage).
pub const OP_CHAIN_DOMAIN: &[u8] = b"alchemy.op_chain.v1\0";

/// Confirmed Scene Store op with host sequencing + chain tip (roadmap §6).
///
/// Wire today remains `EditCommit` / `scene_rev`; this type is the in-process
/// skeleton for Late Join / Verifier inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct SequencedOp {
    /// ↔ `host_generation`.
    pub host_epoch: u64,
    /// ↔ `scene_rev` / `LiveEditLedger.tip`.
    pub room_seq: u64,
    /// Chain tip **after** folding this op.
    pub op_chain_hash: [u8; 32],
    pub op: CrdtOp,
}

/// BLAKE3 digest of a [`CrdtOp`] (deterministic canonical bytes).
///
/// Allocates a scratch `Vec` — fine for 枠 / tests. Prefer
/// [`digest_crdt_op_into`] on a hot tip path to reuse the buffer.
pub fn digest_crdt_op(op: &CrdtOp) -> [u8; 32] {
    let mut buf = Vec::with_capacity(OP_CHAIN_DOMAIN.len() + 64);
    digest_crdt_op_into(op, &mut buf)
}

/// Like [`digest_crdt_op`] but reuses `buf` (cleared then filled).
pub fn digest_crdt_op_into(op: &CrdtOp, buf: &mut Vec<u8>) -> [u8; 32] {
    buf.clear();
    buf.extend_from_slice(OP_CHAIN_DOMAIN);
    append_crdt_op(buf, op);
    blake3_hash_32(buf)
}

/// Fixed fold payload size: domain + prev(32) + epoch(8) + seq(8) + digest(32).
const FOLD_BUF_LEN: usize = OP_CHAIN_DOMAIN.len() + 32 + 8 + 8 + 32;

/// Fold one confirmed op into the chain tip.
///
/// `prev` is the hash **before** this op; result is the tip **after**.
/// Bytes: `OP_CHAIN_DOMAIN ‖ prev ‖ host_epoch_le ‖ room_seq_le ‖ op_digest`
/// (stack buffer — no heap alloc).
pub fn fold_op_chain_hash(
    prev: &[u8; 32],
    host_epoch: u64,
    room_seq: u64,
    op_digest: &[u8; 32],
) -> [u8; 32] {
    let mut buf = [0u8; FOLD_BUF_LEN];
    let mut i = 0;
    buf[i..i + OP_CHAIN_DOMAIN.len()].copy_from_slice(OP_CHAIN_DOMAIN);
    i += OP_CHAIN_DOMAIN.len();
    buf[i..i + 32].copy_from_slice(prev);
    i += 32;
    buf[i..i + 8].copy_from_slice(&host_epoch.to_le_bytes());
    i += 8;
    buf[i..i + 8].copy_from_slice(&room_seq.to_le_bytes());
    i += 8;
    buf[i..i + 32].copy_from_slice(op_digest);
    blake3_hash_32(&buf)
}

/// Convenience: digest + fold in one step (allocates digest scratch only).
pub fn fold_op_chain(prev: &[u8; 32], host_epoch: u64, room_seq: u64, op: &CrdtOp) -> [u8; 32] {
    fold_op_chain_hash(prev, host_epoch, room_seq, &digest_crdt_op(op))
}

/// Like [`fold_op_chain`] with a reusable **digest** scratch buffer.
///
/// Fold payload itself is always a stack array ([`fold_op_chain_hash`]).
pub fn fold_op_chain_into(
    prev: &[u8; 32],
    host_epoch: u64,
    room_seq: u64,
    op: &CrdtOp,
    digest_buf: &mut Vec<u8>,
) -> [u8; 32] {
    let digest = digest_crdt_op_into(op, digest_buf);
    fold_op_chain_hash(prev, host_epoch, room_seq, &digest)
}

/// Deterministic BLAKE3 digest of wire [`alchemy_protocol::EditOp`] entries carried by an
/// accepted `EditCommit` (S16).
///
/// Length-prefixed protobuf encodings under [`OP_CHAIN_DOMAIN`] so host and client fold
/// identical hashes for every accepted `EditCommit` (including batch, duplicate, prefab,
/// and Dual-AST host ops).
pub fn digest_edit_ops(ops: &[alchemy_protocol::EditOp]) -> [u8; 32] {
    use alchemy_protocol::Message;
    let mut buf = Vec::with_capacity(OP_CHAIN_DOMAIN.len() + 8 + ops.len() * 32);
    buf.extend_from_slice(OP_CHAIN_DOMAIN);
    append_u8(&mut buf, 0xE0); // distinct tag from CrdtOp tags (1..=7)
    append_u32(&mut buf, ops.len() as u32);
    let mut item_buf = Vec::with_capacity(64);
    for op in ops {
        item_buf.clear();
        let _ = op.encode(&mut item_buf);
        append_u32(&mut buf, item_buf.len() as u32);
        buf.extend_from_slice(&item_buf);
    }
    blake3_hash_32(&buf)
}

/// Fold an accepted wire `EditCommit`'s `ops` into `prev` using [`fold_op_chain_hash`] (S16).
#[must_use]
pub fn fold_edit_ops_chain(
    prev: &[u8; 32],
    host_epoch: u64,
    scene_rev: u64,
    ops: &[alchemy_protocol::EditOp],
) -> [u8; 32] {
    let digest = digest_edit_ops(ops);
    fold_op_chain_hash(prev, host_epoch, scene_rev, &digest)
}

fn append_u8(buf: &mut Vec<u8>, v: u8) {
    buf.push(v);
}

fn append_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn append_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn append_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_bits().to_le_bytes());
}

fn append_ts(buf: &mut Vec<u8>, ts: OpTimestamp) {
    append_u64(buf, ts.lamport);
    append_u64(buf, ts.actor_id);
}

fn append_opt_entity(buf: &mut Vec<u8>, id: Option<u32>) {
    match id {
        None => append_u8(buf, 0),
        Some(e) => {
            append_u8(buf, 1);
            append_u32(buf, e);
        }
    }
}

fn append_prop_value(buf: &mut Vec<u8>, value: &PropValue) {
    match value {
        PropValue::Bool(v) => {
            append_u8(buf, 1);
            append_u8(buf, u8::from(*v));
        }
        PropValue::U32(v) => {
            append_u8(buf, 2);
            append_u32(buf, *v);
        }
        PropValue::F32(v) => {
            append_u8(buf, 3);
            append_f32(buf, *v);
        }
        PropValue::F32x3(v) => {
            append_u8(buf, 4);
            for x in v {
                append_f32(buf, *x);
            }
        }
        PropValue::F32x4(v) => {
            append_u8(buf, 5);
            for x in v {
                append_f32(buf, *x);
            }
        }
        PropValue::Bytes(v) => {
            append_u8(buf, 6);
            let len = u32::try_from(v.len())
                .expect("PropValue::Bytes length exceeds u32::MAX (op_chain digest contract)");
            append_u32(buf, len);
            buf.extend_from_slice(v);
        }
        PropValue::Blake3(v) => {
            append_u8(buf, 7);
            buf.extend_from_slice(v);
        }
        PropValue::EntityRef(id) => {
            append_u8(buf, 8);
            append_u32(buf, *id);
        }
        PropValue::ComponentRef(id) => {
            append_u8(buf, 9);
            append_u64(buf, *id);
        }
    }
}

fn append_crdt_op(buf: &mut Vec<u8>, op: &CrdtOp) {
    match op {
        CrdtOp::SpawnNode { ts, node, parent } => {
            append_u8(buf, 1);
            append_ts(buf, *ts);
            append_u32(buf, *node);
            append_opt_entity(buf, *parent);
        }
        CrdtOp::MoveNode {
            ts,
            node,
            new_parent,
        } => {
            append_u8(buf, 2);
            append_ts(buf, *ts);
            append_u32(buf, *node);
            append_opt_entity(buf, *new_parent);
        }
        CrdtOp::SetProperty {
            ts,
            node,
            prop_key,
            value,
        } => {
            append_u8(buf, 3);
            append_ts(buf, *ts);
            append_u32(buf, *node);
            append_u32(buf, *prop_key);
            append_prop_value(buf, value);
        }
        CrdtOp::AttachComponent {
            ts,
            component_id,
            owner,
            kind,
        } => {
            append_u8(buf, 4);
            append_ts(buf, *ts);
            append_u64(buf, *component_id);
            append_u32(buf, *owner);
            buf.extend_from_slice(&kind.as_u16().to_le_bytes());
        }
        CrdtOp::DetachComponent { ts, component_id } => {
            append_u8(buf, 5);
            append_ts(buf, *ts);
            append_u64(buf, *component_id);
        }
        CrdtOp::SetComponentEnabled {
            ts,
            component_id,
            enabled,
        } => {
            append_u8(buf, 6);
            append_ts(buf, *ts);
            append_u64(buf, *component_id);
            append_u8(buf, u8::from(*enabled));
        }
        CrdtOp::SetComponentProperty {
            ts,
            component_id,
            prop_key,
            value,
        } => {
            append_u8(buf, 7);
            append_ts(buf, *ts);
            append_u64(buf, *component_id);
            append_u32(buf, *prop_key);
            append_prop_value(buf, value);
        }
    }
}

#[cfg(test)]
mod tests;
