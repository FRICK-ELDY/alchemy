//! Signed `EditProposal` builders for [`IntentSession`] (Spawn / Despawn / Reparent / SetField / Components / Save / Batch).

use alchemy_protocol::control_plane::ControlPose;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{EditDespawn, EditOp, EditProposal, EditSave, EditSpawn};

use super::session::IntentSession;

/// Wire ids for [`IntentSession::sign_edit_reparent`] (named fields prevent CAS/destination swap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditReparentSpec {
    pub child_entity_id: u32,
    /// Current parent CAS (`0` = world root).
    pub expected_parent_entity_id: u32,
    /// Destination parent (`0` = world root).
    pub new_parent_entity_id: u32,
}

impl EditReparentSpec {
    pub fn into_wire(self) -> alchemy_protocol::EditReparent {
        alchemy_protocol::EditReparent {
            child_entity_id: self.child_entity_id,
            expected_parent_entity_id: self.expected_parent_entity_id,
            new_parent_entity_id: self.new_parent_entity_id,
        }
    }
}

impl IntentSession {
    /// Build a signed `EditProposal` Spawn (x00b2; advances `control_seq`).
    ///
    /// `base_scene_rev` must be the last observed host live `EditCommit.scene_rev` (or 0).
    pub fn sign_edit_spawn(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        blake3_hex: &str,
        pose: ControlPose,
        spawn_ticket: &str,
    ) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let blake3 = blake3_hex.to_ascii_lowercase();
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops: vec![EditOp {
                op: Some(Op::Spawn(EditSpawn {
                    blake3,
                    x: pose[0],
                    y: pose[1],
                    z: pose[2],
                    qx: pose[3],
                    qy: pose[4],
                    qz: pose[5],
                    qw: pose[6],
                    sx: pose[7],
                    sy: pose[8],
                    sz: pose[9],
                    spawn_ticket: spawn_ticket.to_string(),
                })),
            }],
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed `EditProposal` Despawn (x00b2; advances `control_seq`).
    pub fn sign_edit_despawn(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        entity_id: u32,
    ) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops: vec![EditOp {
                op: Some(Op::Despawn(EditDespawn { entity_id })),
            }],
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed `EditProposal` Reparent (x00b3; advances `control_seq`).
    ///
    /// Use [`EditReparentSpec`] named fields so `expected_parent` / `new_parent` cannot be
    /// silently swapped (positional swap → host `STALE_PRECONDITION` · s-717).
    pub fn sign_edit_reparent(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        spec: EditReparentSpec,
    ) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops: vec![EditOp {
                op: Some(Op::Reparent(spec.into_wire())),
            }],
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed `EditProposal` SetField (x00b3; advances `control_seq`).
    pub fn sign_edit_set_field(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        entity_id: u32,
        field_id: u32,
        value: Vec<u8>,
        expected_value_hash: Vec<u8>,
    ) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops: vec![EditOp {
                op: Some(Op::SetField(alchemy_protocol::EditSetField {
                    entity_id,
                    field_id,
                    value,
                    expected_value_hash,
                    component_id: 0,
                })),
            }],
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed multi-axis POS SetField proposal (x00f4).
    ///
    /// Advances `control_seq` / `op_id` **once** per proposal regardless of axis count.
    pub fn sign_edit_set_fields_pos(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        entity_id: u32,
        axes: &[crate::spatial_lens::inspector_edit::PosAxisCommit],
    ) -> EditProposal {
        debug_assert!(!axes.is_empty());
        debug_assert!(axes.len() <= 3);
        self.control_seq = self.control_seq.saturating_add(1);
        let ops = axes
            .iter()
            .map(|a| EditOp {
                op: Some(Op::SetField(alchemy_protocol::EditSetField {
                    entity_id,
                    field_id: a.field_id,
                    value: alchemy_protocol::encode_f64(a.value).to_vec(),
                    expected_value_hash: a.expected_hash.to_vec(),
                    component_id: 0,
                })),
            })
            .collect();
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops,
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed multi-op `EditSetField` proposal (S9 atomic Undo / Redo).
    ///
    /// Advances `control_seq` / `op_id` **once** per proposal regardless of op count.
    pub fn sign_edit_set_fields(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        fields: Vec<alchemy_protocol::EditSetField>,
    ) -> EditProposal {
        debug_assert!(!fields.is_empty());
        self.control_seq = self.control_seq.saturating_add(1);
        let ops = fields
            .into_iter()
            .map(|f| EditOp {
                op: Some(Op::SetField(f)),
            })
            .collect();
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops,
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed `EditProposal` Save (x00b7; advances `control_seq`).
    pub fn sign_edit_save(&mut self, room_id: &str, base_scene_rev: u64) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops: vec![EditOp {
                op: Some(Op::Save(EditSave {})),
            }],
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    fn sign_single_edit_op(&mut self, room_id: &str, base_scene_rev: u64, op: Op) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            base_scene_rev,
            op_id: self.control_seq,
            ops: vec![EditOp { op: Some(op) }],
            sig: vec![],
            room_id: room_id.to_string(),
        };
        sign_edit_proposal(&self.key, &mut proposal);
        proposal
    }

    /// Build a signed component-level `EditProposal` SetField (S6; advances `control_seq`).
    #[allow(clippy::too_many_arguments)]
    pub fn sign_edit_set_component_field(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        entity_id: u32,
        component_id: u64,
        field_id: u32,
        value: Vec<u8>,
        expected_value_hash: Vec<u8>,
    ) -> EditProposal {
        self.sign_single_edit_op(
            room_id,
            base_scene_rev,
            Op::SetField(alchemy_protocol::EditSetField {
                entity_id,
                field_id,
                value,
                expected_value_hash,
                component_id,
            }),
        )
    }

    /// Build a signed `EditProposal` AttachComponent (S6; advances `control_seq`).
    pub fn sign_edit_attach_component(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        entity_id: u32,
        component_id: u64,
        component_kind: u32,
    ) -> EditProposal {
        self.sign_single_edit_op(
            room_id,
            base_scene_rev,
            Op::AttachComponent(alchemy_protocol::EditAttachComponent {
                entity_id,
                component_id,
                component_kind,
            }),
        )
    }

    /// Build a signed `EditProposal` DetachComponent (S6; advances `control_seq`).
    pub fn sign_edit_detach_component(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        component_id: u64,
    ) -> EditProposal {
        self.sign_single_edit_op(
            room_id,
            base_scene_rev,
            Op::DetachComponent(alchemy_protocol::EditDetachComponent { component_id }),
        )
    }

    /// Build a signed `EditProposal` SetComponentEnabled (S6; advances `control_seq`).
    pub fn sign_edit_set_component_enabled(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        component_id: u64,
        enabled: bool,
    ) -> EditProposal {
        self.sign_single_edit_op(
            room_id,
            base_scene_rev,
            Op::SetComponentEnabled(alchemy_protocol::EditSetComponentEnabled {
                component_id,
                enabled,
            }),
        )
    }

    /// Build a signed `EditProposal` Duplicate for a grabbed subtree (S11; advances `control_seq`).
    pub fn sign_edit_duplicate(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        source_entity_id: u32,
        offset_xyz: [f64; 3],
    ) -> EditProposal {
        self.sign_single_edit_op(
            room_id,
            base_scene_rev,
            Op::Duplicate(alchemy_protocol::EditDuplicate {
                source_entity_id,
                offset_x: offset_xyz[0],
                offset_y: offset_xyz[1],
                offset_z: offset_xyz[2],
                new_root_entity_id: 0,
                entity_remap: Vec::new(),
                component_remap: Vec::new(),
            }),
        )
    }

    /// Build a signed `EditProposal` CreateNode (S13; advances `control_seq`).
    pub fn sign_edit_create_node(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        mut op: alchemy_protocol::EditCreateNode,
    ) -> EditProposal {
        op.new_entity_id = 0; // Host assigns new_entity_id; fail-closed if non-zero.
        self.sign_single_edit_op(room_id, base_scene_rev, Op::CreateNode(op))
    }

    /// Build a signed `EditProposal` RestoreFromTrash (S13; advances `control_seq`).
    pub fn sign_edit_restore_from_trash(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        entity_id: u32,
        restore_parent_entity_id: u32,
    ) -> EditProposal {
        self.sign_single_edit_op(
            room_id,
            base_scene_rev,
            Op::RestoreFromTrash(alchemy_protocol::EditRestoreFromTrash {
                entity_id,
                restore_parent_entity_id,
            }),
        )
    }

    /// Build a signed `EditProposal` SpawnPrefab (S13; advances `control_seq`).
    pub fn sign_edit_spawn_prefab(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        mut op: alchemy_protocol::EditSpawnPrefab,
    ) -> EditProposal {
        op.new_root_entity_id = 0;
        op.entity_remap.clear();
        op.component_remap.clear();
        self.sign_single_edit_op(room_id, base_scene_rev, Op::SpawnPrefab(op))
    }

    /// Build a signed multi-op atomic `EditProposal` batch (S13; advances `control_seq`).
    pub fn sign_edit_batch(
        &mut self,
        room_id: &str,
        base_scene_rev: u64,
        ops: Vec<alchemy_protocol::EditOp>,
    ) -> EditProposal {
        self.control_seq = self.control_seq.saturating_add(1);
        let mut p = EditProposal {
            room_id: room_id.to_string(),
            op_id: self.control_seq,
            base_scene_rev,
            session_pub: public_key_bytes(&self.key),
            control_seq: self.control_seq,
            ops,
            sig: Vec::new(),
        };
        sign_edit_proposal(&self.key, &mut p);
        p
    }
}
