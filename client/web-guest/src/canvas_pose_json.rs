//! Small, render-only views of already verified wire data for Canvas.

use alchemy_protocol::{
    generation_gate::GenRev, scene_entry_is_user_root, Entity, RenderFrame, USER_ROOT_ENTITY_FIRST,
};
use serde::{Serialize, Serializer};

use crate::guest_session::GuestWireError;

pub(super) fn manifest_json(
    accepted: GenRev,
    generation_changed: bool,
) -> Result<String, GuestWireError> {
    #[derive(Serialize)]
    struct ManifestPoseState {
        host_generation: DecimalU64,
        revision: DecimalU64,
        generation_changed: bool,
    }

    serde_json::to_string(&ManifestPoseState {
        host_generation: DecimalU64(accepted.host_generation),
        revision: DecimalU64(accepted.revision),
        generation_changed,
    })
    .map_err(|_| GuestWireError("manifest_json"))
}

pub(super) fn frame_json(frame: &RenderFrame) -> Result<String, GuestWireError> {
    #[derive(Serialize)]
    struct Poses<'a> {
        tick: DecimalU64,
        #[serde(serialize_with = "serialize_acks")]
        acked_intent_seq: &'a [u64],
        #[serde(serialize_with = "serialize_upserts")]
        upserts: &'a [Entity],
        removes: &'a [u32],
    }
    serde_json::to_string(&Poses {
        tick: DecimalU64(frame.tick),
        acked_intent_seq: &frame.acked_intent_seq,
        upserts: &frame.upserts,
        removes: &frame.removes,
    })
    .map_err(|_| GuestWireError("frame_json"))
}

/// JSON has no BigInt; the consumer parses these exact decimal strings when needed.
struct DecimalU64(u64);

impl Serialize for DecimalU64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

fn serialize_acks<S: Serializer>(values: &[u64], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(values.iter().copied().map(DecimalU64))
}

fn serialize_upserts<S: Serializer>(entities: &[Entity], serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Upsert {
        id: u32,
        x: f64,
        y: f64,
        z: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        user_slot: Option<u32>,
    }
    // Stream from the checked protobuf data, with no second entity buffer.
    serializer.collect_seq(entities.iter().map(|entity| Upsert {
        id: entity.id,
        x: entity.x,
        y: entity.y,
        z: entity.z,
        user_slot: scene_entry_is_user_root(entity.id).then(|| entity.id - USER_ROOT_ENTITY_FIRST),
    }))
}
