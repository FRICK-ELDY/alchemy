//! Small, render-only views of already verified wire data for Canvas.

use alchemy_protocol::{
    generation_gate::GenRev, scene_entry_is_user_root, Entity, RenderFrame, USER_ROOT_ENTITY_FIRST,
};
use serde::{Serialize, Serializer};

use crate::guest_session::GuestWireError;

/// Minimal borrowed pose item for Canvas JSON serialization (s-898: compatible with both
/// Protobuf slices and FlatBuffers `Vector` iterators).
#[derive(Debug, Clone, Copy)]
pub(super) struct CanvasPoseUpsert {
    pub(super) id: u32,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) z: f64,
}

impl From<&Entity> for CanvasPoseUpsert {
    #[inline]
    fn from(entity: &Entity) -> Self {
        Self {
            id: entity.id,
            x: entity.x,
            y: entity.y,
            z: entity.z,
        }
    }
}

impl From<&alchemy_protocol::frame_delta::EntityPose> for CanvasPoseUpsert {
    #[inline]
    fn from(pose: &alchemy_protocol::frame_delta::EntityPose) -> Self {
        let pos = pose.pos();
        Self {
            id: pose.id(),
            x: pos.x(),
            y: pos.y(),
            z: pos.z(),
        }
    }
}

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

/// Serialize a verified 30Hz Frame delta (`AeadKind::Frame`) from iterator inputs without
/// requiring contiguous slices (s-898 / s-941).
pub(super) fn frame_delta_json<A, U, R>(
    tick: u64,
    acked_intent_seq: A,
    upserts: U,
    removes: R,
) -> Result<String, GuestWireError>
where
    A: IntoIterator<Item = u64> + Clone,
    U: IntoIterator<Item = CanvasPoseUpsert> + Clone,
    R: IntoIterator<Item = u32> + Clone,
{
    #[derive(Serialize)]
    #[serde(
        bound = "A: IntoIterator<Item = u64> + Clone, U: IntoIterator<Item = CanvasPoseUpsert> + Clone, R: IntoIterator<Item = u32> + Clone"
    )]
    struct Poses<A, U, R> {
        tick: DecimalU64,
        acked_intent_seq: DecimalU64Seq<A>,
        upserts: UpsertSeq<U>,
        removes: U32Seq<R>,
    }
    serde_json::to_string(&Poses {
        tick: DecimalU64(tick),
        acked_intent_seq: DecimalU64Seq(acked_intent_seq),
        upserts: UpsertSeq(upserts),
        removes: U32Seq(removes),
    })
    .map_err(|_| GuestWireError("frame_json"))
}

/// Serialize a verified Protobuf Snapshot (`AeadKind::Snapshot`) to Canvas pose JSON.
pub(super) fn snapshot_json(frame: &RenderFrame) -> Result<String, GuestWireError> {
    frame_delta_json(
        frame.tick,
        frame.acked_intent_seq.iter().copied(),
        frame.upserts.iter().map(CanvasPoseUpsert::from),
        frame.removes.iter().copied(),
    )
}

/// JSON has no BigInt; the consumer parses these exact decimal strings when needed.
struct DecimalU64(u64);

impl Serialize for DecimalU64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

struct DecimalU64Seq<I>(I);

impl<I> Serialize for DecimalU64Seq<I>
where
    I: IntoIterator<Item = u64> + Clone,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.clone().into_iter().map(DecimalU64))
    }
}

struct U32Seq<I>(I);

impl<I> Serialize for U32Seq<I>
where
    I: IntoIterator<Item = u32> + Clone,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.clone())
    }
}

struct UpsertSeq<I>(I);

impl<I> Serialize for UpsertSeq<I>
where
    I: IntoIterator<Item = CanvasPoseUpsert> + Clone,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Upsert {
            id: u32,
            x: f64,
            y: f64,
            z: f64,
            #[serde(skip_serializing_if = "Option::is_none")]
            user_slot: Option<u32>,
        }
        // Stream from the checked wire data, with no second entity buffer.
        serializer.collect_seq(self.0.clone().into_iter().map(|entity| Upsert {
            id: entity.id,
            x: entity.x,
            y: entity.y,
            z: entity.z,
            user_slot:
                scene_entry_is_user_root(entity.id).then(|| entity.id - USER_ROOT_ENTITY_FIRST),
        }))
    }
}
