//! Fail-closed Room `put` / AEAD seal helpers and Manifest / Presence publishers.

use crate::network_worker::publish::{
    encode_and_seal_frame_delta, FrameDeltaBatch, FrameWireScratch,
};
use crate::network_worker::{ManifestJob, ManifestReason, PresenceJob, WorkerState};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_presence, SigningKey};
use alchemy_protocol::Message;
use zenoh::Wait;

pub(super) fn put_or_die(
    label: &str,
    pub_: &zenoh::pubsub::Publisher<'_>,
    bytes: impl Into<zenoh::bytes::ZBytes>,
) {
    if let Err(e) = pub_.put(bytes).wait() {
        log::error!("{label} publish failed: {e}");
        std::process::exit(78);
    }
}

pub(super) fn seal_or_die(
    kind: AeadKind,
    room_id: &str,
    room_aead: &host_server::room_aead::SharedRoomAead,
    plaintext: Vec<u8>,
) -> Vec<u8> {
    match host_server::room_aead::seal_shared(room_aead, room_id, kind, &plaintext) {
        Ok(env) => env,
        Err(e) => {
            log::error!("AEAD seal {kind:?} failed: {e}");
            std::process::exit(78);
        }
    }
}

/// Fail-closed 30Hz Room frame sign + encode + AEAD seal via reusable `scratch` (s-898 / s-899 / s-941).
pub(super) fn seal_frame_or_die<'a>(
    key: &SigningKey,
    room_id: &str,
    room_aead: &host_server::room_aead::SharedRoomAead,
    batch: &FrameDeltaBatch<'_>,
    scratch: &'a mut FrameWireScratch,
) -> &'a [u8] {
    match encode_and_seal_frame_delta(key, room_id, room_aead, batch, scratch) {
        Ok(env) => env,
        Err(e) => {
            log::error!("AEAD seal {:?} failed: {e}", AeadKind::Frame);
            std::process::exit(78);
        }
    }
}

impl WorkerState {
    pub(in crate::network_worker) fn handle_manifest(
        &mut self,
        pub_: &zenoh::pubsub::Publisher<'_>,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        job: ManifestJob,
    ) {
        let env = seal_or_die(AeadKind::Manifest, room_id, room_aead, job.bytes);
        put_or_die("manifest", pub_, env);
        match job.reason {
            ManifestReason::Epoch => log::info!(
                "published SceneManifest revision={} (credential worker epoch={})",
                job.revision,
                job.epoch
            ),
            ManifestReason::Republish => log::info!(
                "republished SceneManifest revision={} (late-joiner assist)",
                job.revision
            ),
            ManifestReason::JoinAssist => log::info!(
                "republished SceneManifest revision={} (presence join assist)",
                job.revision
            ),
        }
    }

    pub(in crate::network_worker) fn handle_presence(
        &mut self,
        pub_: &zenoh::pubsub::Publisher<'_>,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        mut job: PresenceJob,
    ) {
        let n = job.state.assignments.len();
        let rev = job.state.revision;
        sign_presence(key, &mut job.state);
        let env = seal_or_die(
            AeadKind::Presence,
            room_id,
            room_aead,
            job.state.encode_to_vec(),
        );
        put_or_die("presence", pub_, env);
        if job.republish {
            log::info!(
                "republished PresenceState revision={rev} assignments={n} (late-joiner assist)"
            );
        } else {
            log::info!("published PresenceState revision={rev} assignments={n}");
        }
    }
}
