//! Client Intent session key (x0023 / x003e / x0081 / x00b2).
//!
//! Guarantees: bind Intent carries Room Token until enough successful puts; steady
//! Intents are Ed25519-signed thereafter. Room Token must be issued for this
//! session_pub (`cnf.spk`, x003e). Edit-lane Spawn/Despawn/Reparent/SetField/Save (and legacy
//! inventory JSON helpers) reuse the same key with a separate `control_seq` — no Room Token on Zenoh.
//! Non-guarantees: host acceptance ack (Zenoh put ≠ verify); key persistence across restart.

use alchemy_protocol::audio_wire::{sign_audio_checkpoint, sign_audio_frame};
use alchemy_protocol::control_plane::{self, ControlPose};
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{
    generate_signing_key, public_key_bytes, sign_edit_proposal, sign_input,
    sign_inspector_pos_scrub, SigningKey,
};
use alchemy_protocol::{
    AudioCheckpoint, AudioFrame, EditDespawn, EditOp, EditProposal, EditSave, EditSpawn,
    InputEvent, InspectorPosScrub,
};
pub use alchemy_voice_bus::audio_env::AudioSignError;
use base64::Engine;

/// Successful Zenoh puts that must still include `room_token` after join / refresh.
/// Covers put failure retries and brief host reject windows without an ack channel.
const BIND_PUTS_REQUIRED: u32 = 3;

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

/// Non-auth fields for a signed Intent (keeps `signed_intent` under clippy arg limits).
#[derive(Clone, Copy, Default)]
pub struct IntentBody {
    pub client_time_ms: u64,
    pub move_x: f32,
    pub move_y: f32,
    pub move_z: f32,
    pub buttons: u32,
    pub grab_entity_id: u32,
    pub aim_x: f32,
    pub aim_y: f32,
    pub aim_z: f32,
    pub leave: bool,
    /// World-space release linear velocity (m/s) when releasing Grab (x00af).
    pub release_vx: f32,
    pub release_vy: f32,
    pub release_vz: f32,
    /// World-space release angular velocity (rad/s) when releasing Grab (x00af).
    pub release_wx: f32,
    pub release_wy: f32,
    pub release_wz: f32,
    /// Optional desired world-space unit quaternion (xyzw) while grabbing (all-zero = unchanged; #562).
    pub grab_rot: [f32; 4],
}

/// Legacy inventory JSON control signature payload (x0081).
///
/// Not used by x00b2 client publish (see [`IntentSession::sign_edit_spawn`]); retained for
/// host dual-subscribe probes / unit tests of `control_plane` signing.
#[derive(Clone)]
#[allow(dead_code)]
pub struct ControlSig {
    pub session_pub_b64: String,
    pub control_seq: u64,
    pub control_sig_b64: String,
}

#[derive(Clone)]
pub struct IntentSession {
    key: SigningKey,
    seq: u64,
    /// Inventory control-plane sequence (x0081); independent of Intent `intent_seq`.
    control_seq: u64,
    /// Inspector POS volatile scrub sequence (x012a); independent of Intent / control.
    scrub_seq: u64,
    /// Remaining successful puts that must carry `room_token`.
    bind_puts_remaining: u32,
}

impl IntentSession {
    pub fn new() -> Self {
        Self {
            key: generate_signing_key(),
            seq: 0,
            control_seq: 0,
            scrub_seq: 0,
            bind_puts_remaining: BIND_PUTS_REQUIRED,
        }
    }

    pub fn mark_bind_pending(&mut self) {
        self.bind_puts_remaining = BIND_PUTS_REQUIRED;
    }

    pub fn bind_pending(&self) -> bool {
        self.bind_puts_remaining > 0
    }

    /// Raw 32-byte Ed25519 public key (Intent `session_pub`).
    pub fn session_pub(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    /// Sign a voice frame in place (x0151). Fails closed when this session's key is not
    /// `expect_pub` (the key rotated since the caller captured its snapshot), so a frame is never
    /// signed under a key that differs from the `session_pub` it is attributed to.
    pub fn sign_audio_frame(
        &self,
        expect_pub: &[u8; 32],
        room_id: &str,
        sender_sub: &str,
        epoch: u64,
        frame: &mut AudioFrame,
    ) -> Result<(), AudioSignError> {
        if &self.session_pub() != expect_pub {
            return Err(AudioSignError::KeyRotated);
        }
        sign_audio_frame(&self.key, room_id, sender_sub, epoch, frame).map_err(AudioSignError::Wire)
    }

    /// Sign a voice checkpoint in place (x0151); same key-rotation guard as
    /// [`Self::sign_audio_frame`].
    pub fn sign_audio_checkpoint(
        &self,
        expect_pub: &[u8; 32],
        room_id: &str,
        sender_sub: &str,
        epoch: u64,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError> {
        if &self.session_pub() != expect_pub {
            return Err(AudioSignError::KeyRotated);
        }
        sign_audio_checkpoint(&self.key, room_id, sender_sub, epoch, ckpt)
            .map_err(AudioSignError::Wire)
    }

    /// base64url (no pad) for `POST …/tokens` `session_pub` / JWT `cnf.spk` (x003e).
    pub fn session_pub_b64(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.session_pub())
    }

    /// Call only after Zenoh `put` succeeded for an Intent that included `room_token`.
    pub fn note_bind_put_ok(&mut self) {
        self.bind_puts_remaining = self.bind_puts_remaining.saturating_sub(1);
    }

    /// Build a signed Intent. Does **not** clear bind state (caller does after put OK).
    pub fn signed_intent(&mut self, room_token: Option<&str>, body: IntentBody) -> InputEvent {
        self.seq = self.seq.saturating_add(1);
        let include_token = self.bind_puts_remaining > 0;
        let token = if include_token {
            room_token.unwrap_or("").to_string()
        } else {
            String::new()
        };
        let mut event = InputEvent {
            room_token: token,
            client_time_ms: body.client_time_ms,
            move_x: body.move_x,
            move_y: body.move_y,
            move_z: body.move_z,
            buttons: body.buttons,
            grab_entity_id: body.grab_entity_id,
            aim_x: body.aim_x,
            aim_y: body.aim_y,
            aim_z: body.aim_z,
            leave: body.leave,
            session_pub: self.session_pub().to_vec(),
            intent_seq: self.seq,
            intent_sig: vec![],
            release_vx: body.release_vx,
            release_vy: body.release_vy,
            release_vz: body.release_vz,
            release_wx: body.release_wx,
            release_wy: body.release_wy,
            release_wz: body.release_wz,
            grab_rot_x: body.grab_rot[0],
            grab_rot_y: body.grab_rot[1],
            grab_rot_z: body.grab_rot[2],
            grab_rot_w: body.grab_rot[3],
        };
        sign_input(&self.key, &mut event);
        event
    }

    /// Sign legacy inventory JSON spawn (`control_plane` bytes; advances `control_seq`).
    ///
    /// **Dead client publish path (x00b2):** kept for unit tests / dual-subscribe host
    /// compatibility probes. Production UI must use [`Self::sign_edit_spawn`].
    #[allow(dead_code)]
    pub fn sign_control_spawn(
        &mut self,
        room_id: &str,
        blake3_hex: &str,
        pose: ControlPose,
    ) -> ControlSig {
        self.control_seq = self.control_seq.saturating_add(1);
        let blake3 = blake3_hex.to_ascii_lowercase();
        let sig = control_plane::sign_spawn(&self.key, room_id, self.control_seq, &blake3, pose);
        ControlSig {
            session_pub_b64: self.session_pub_b64(),
            control_seq: self.control_seq,
            control_sig_b64: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig),
        }
    }

    /// Sign legacy inventory JSON despawn. Same dead-publish policy as [`Self::sign_control_spawn`].
    #[allow(dead_code)]
    pub fn sign_control_despawn(&mut self, room_id: &str, entity_id: u32) -> ControlSig {
        self.control_seq = self.control_seq.saturating_add(1);
        let sig = control_plane::sign_despawn(&self.key, room_id, self.control_seq, entity_id);
        ControlSig {
            session_pub_b64: self.session_pub_b64(),
            control_seq: self.control_seq,
            control_sig_b64: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig),
        }
    }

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

    /// Build a signed Inspector POS volatile scrub (x012a; advances `scrub_seq` only).
    pub fn sign_inspector_pos_scrub(
        &mut self,
        room_id: &str,
        entity_id: u32,
        xyz: [f64; 3],
        dirty: [bool; 3],
    ) -> InspectorPosScrub {
        self.scrub_seq = self.scrub_seq.saturating_add(1);
        let mut dirty_mask = 0u32;
        if dirty[0] {
            dirty_mask |= alchemy_protocol::scrub_dirty::X;
        }
        if dirty[1] {
            dirty_mask |= alchemy_protocol::scrub_dirty::Y;
        }
        if dirty[2] {
            dirty_mask |= alchemy_protocol::scrub_dirty::Z;
        }
        let mut scrub = InspectorPosScrub {
            session_pub: public_key_bytes(&self.key),
            scrub_seq: self.scrub_seq,
            room_id: room_id.to_string(),
            entity_id,
            x: xyz[0],
            y: xyz[1],
            z: xyz[2],
            dirty_mask,
            sig: vec![],
            ..Default::default()
        };
        sign_inspector_pos_scrub(&self.key, &mut scrub);
        scrub
    }

    /// Build a signed volatile Transform (Pos / Rot / Scale) scrub preview (S4 · §9 / S14).
    pub fn sign_inspector_transform_scrub(
        &mut self,
        room_id: &str,
        entity_id: u32,
        xyz: [f64; 3],
        quat_xyzw: [f64; 4],
        scale: [f64; 3],
        dirty_mask: u32,
    ) -> InspectorPosScrub {
        self.scrub_seq = self.scrub_seq.saturating_add(1);
        let mut scrub = InspectorPosScrub {
            session_pub: public_key_bytes(&self.key),
            scrub_seq: self.scrub_seq,
            room_id: room_id.to_string(),
            entity_id,
            x: xyz[0],
            y: xyz[1],
            z: xyz[2],
            dirty_mask,
            sig: vec![],
            qx: quat_xyzw[0],
            qy: quat_xyzw[1],
            qz: quat_xyzw[2],
            qw: quat_xyzw[3],
            sx: scale[0],
            sy: scale[1],
            sz: scale[2],
        };
        sign_inspector_pos_scrub(&self.key, &mut scrub);
        scrub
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

impl Default for IntentSession {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::edit_op::Op;

    #[test]
    fn bind_clears_only_after_note_put_ok() {
        let mut s = IntentSession::new();
        assert!(s.bind_pending());
        let ev = s.signed_intent(Some("jwt"), IntentBody::default());
        assert!(!ev.room_token.is_empty());
        assert!(s.bind_pending());
        s.note_bind_put_ok();
        assert!(s.bind_pending());
        s.note_bind_put_ok();
        s.note_bind_put_ok();
        assert!(!s.bind_pending());
        let steady = s.signed_intent(Some("jwt"), IntentBody::default());
        assert!(steady.room_token.is_empty());
    }

    /// Regression: positional `expected`/`new` swap → host STALE and orphan Empty (s-717).
    #[test]
    fn sign_edit_reparent_maps_named_expected_and_new_parent() {
        let spec = EditReparentSpec {
            child_entity_id: 42,
            expected_parent_entity_id: 0,
            new_parent_entity_id: 99,
        };
        assert_eq!(
            spec.into_wire(),
            alchemy_protocol::EditReparent {
                child_entity_id: 42,
                expected_parent_entity_id: 0,
                new_parent_entity_id: 99,
            }
        );
        let mut s = IntentSession::new();
        let proposal = s.sign_edit_reparent("room", 7, spec);
        let Some(Op::Reparent(r)) = proposal.ops.first().and_then(|o| o.op.as_ref()) else {
            panic!("expected Reparent op");
        };
        assert_eq!(r.child_entity_id, 42);
        assert_eq!(r.expected_parent_entity_id, 0);
        assert_eq!(r.new_parent_entity_id, 99);
    }
}
