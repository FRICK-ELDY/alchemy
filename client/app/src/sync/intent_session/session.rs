//! Client Ed25519 session key lifecycle, Intent/Audio/Scrub signing, and legacy control-plane signing.

use alchemy_protocol::audio_wire::{sign_audio_checkpoint, sign_audio_frame};
use alchemy_protocol::control_plane::{self, ControlPose};
use alchemy_protocol::wire_crypto::{
    generate_signing_key, public_key_bytes, sign_input, sign_inspector_pos_scrub, SigningKey,
};
use alchemy_protocol::{AudioCheckpoint, AudioFrame, InputEvent, InspectorPosScrub};
use alchemy_voice_bus::audio_env::AudioSignError;
use base64::Engine;

/// Successful Zenoh puts that must still include `room_token` after join / refresh.
/// Covers put failure retries and brief host reject windows without an ack channel.
const BIND_PUTS_REQUIRED: u32 = 3;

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
    pub(super) key: SigningKey,
    seq: u64,
    /// Inventory control-plane sequence (x0081); independent of Intent `intent_seq`.
    pub(super) control_seq: u64,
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
}

impl Default for IntentSession {
    fn default() -> Self {
        Self::new()
    }
}
