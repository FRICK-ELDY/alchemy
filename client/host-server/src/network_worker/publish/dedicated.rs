//! Dedicated cell-mainline keys: Room visual overrides and per-slot grab correction (s-1205).
//!
//! Guarantees: host-only soft-put after a publish-allowed net sample; visual overrides are a
//! full replace, rate-limited to [`VISUAL_OVERRIDES_MIN_INTERVAL`], and skipped changes are
//! carried on the next send; grab correction puts one sample per active grab Intent.
//! Non-guarantees: put reachability; lod carriage; per-tick acks for non-grabbing peers
//! beyond the Room override table.

use super::put_soft;
use crate::network_worker::{GrabCorrectSample, WorkerState};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_grab_correct, sign_visual_overrides, SigningKey};
use alchemy_protocol::{
    grab_correct_key, visual_overrides_key, GrabCorrect, VisualOverridesState,
    VolatileVisualOverride,
};
use prost::Message;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use zenoh::Wait;

/// Cap dedicated override puts to the net-tick cadence (30 Hz).
pub const VISUAL_OVERRIDES_MIN_INTERVAL: Duration = Duration::from_millis(33);

/// Whether a dedicated override put should skip, defer, or send the latest sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::network_worker) enum VisualOverridesPutDecision {
    Skip,
    Defer,
    Send,
}

/// Rate / change gate for `…/visual_overrides` (s-1205). First put always sends.
pub(in crate::network_worker) fn visual_overrides_put_decision(
    changed: bool,
    pending: bool,
    last_put_at: Option<Instant>,
    now: Instant,
) -> VisualOverridesPutDecision {
    let never_sent = last_put_at.is_none();
    if !changed && !pending && !never_sent {
        return VisualOverridesPutDecision::Skip;
    }
    let due = never_sent
        || last_put_at
            .is_some_and(|prev| now.duration_since(prev) >= VISUAL_OVERRIDES_MIN_INTERVAL);
    if due {
        VisualOverridesPutDecision::Send
    } else {
        VisualOverridesPutDecision::Defer
    }
}

/// On-demand publishers for `…/visual_overrides` and `…/grab_correct/{slot}`.
pub(in crate::network_worker) struct AuxPublisherCache {
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    overrides: Option<zenoh::pubsub::Publisher<'static>>,
    grab: HashMap<u8, zenoh::pubsub::Publisher<'static>>,
}

impl AuxPublisherCache {
    pub(in crate::network_worker) fn new(
        session: zenoh::Session,
        room_id: String,
        wire_cap: String,
    ) -> Self {
        Self {
            session,
            room_id,
            wire_cap,
            overrides: None,
            grab: HashMap::new(),
        }
    }

    fn overrides_pub(&mut self) -> Option<&zenoh::pubsub::Publisher<'static>> {
        if self.overrides.is_none() {
            let key = visual_overrides_key(&self.room_id, &self.wire_cap);
            match self.session.declare_publisher(key).wait() {
                Ok(p) => self.overrides = Some(p),
                Err(e) => {
                    log::warn!("declare_publisher visual_overrides failed: {e}");
                    return None;
                }
            }
        }
        self.overrides.as_ref()
    }

    fn grab_pub(&mut self, slot: u8) -> Option<&zenoh::pubsub::Publisher<'static>> {
        if !self.grab.contains_key(&slot) {
            let key = grab_correct_key(&self.room_id, &self.wire_cap, slot);
            match self.session.declare_publisher(key).wait() {
                Ok(p) => {
                    self.grab.insert(slot, p);
                }
                Err(e) => {
                    log::warn!("declare_publisher grab_correct/{slot} failed: {e}");
                    return None;
                }
            }
        }
        self.grab.get(&slot)
    }
}

impl WorkerState {
    /// Soft-put dedicated override / grab keys for a publish-allowed net sample.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::network_worker) fn put_cell_aux_after_sample(
        &mut self,
        aux: &mut AuxPublisherCache,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        tick: u64,
        host_time_ms: u64,
        sim_tick: u64,
        acked_intent_seq: &[u64],
        visual_overrides: &[VolatileVisualOverride],
        grab_corrects: &[GrabCorrectSample],
        now: Instant,
    ) {
        self.put_visual_overrides_if_due(
            aux,
            key,
            room_id,
            room_aead,
            tick,
            host_time_ms,
            sim_tick,
            acked_intent_seq,
            visual_overrides,
            now,
        );
        for sample in grab_corrects {
            self.put_grab_correct(aux, key, room_id, room_aead, tick, sample);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn put_visual_overrides_if_due(
        &mut self,
        aux: &mut AuxPublisherCache,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        tick: u64,
        host_time_ms: u64,
        sim_tick: u64,
        acked_intent_seq: &[u64],
        visual_overrides: &[VolatileVisualOverride],
        now: Instant,
    ) {
        let changed = visual_overrides != self.last_dedicated_overrides.as_slice()
            || acked_intent_seq != self.last_dedicated_acks.as_slice();
        match visual_overrides_put_decision(
            changed,
            self.overrides_put_pending,
            self.last_overrides_put_at,
            now,
        ) {
            VisualOverridesPutDecision::Skip => return,
            VisualOverridesPutDecision::Defer => {
                self.overrides_put_pending = true;
                return;
            }
            VisualOverridesPutDecision::Send => {}
        }
        // Rate gate open: always send the latest sample (skipped changes included).
        let overrides = visual_overrides;
        let acks = acked_intent_seq;

        let mut state = VisualOverridesState {
            tick,
            host_time_ms,
            sim_tick,
            visual_overrides: overrides.to_vec(),
            acked_intent_seq: acks.to_vec(),
            host_sig: Vec::new(),
        };
        sign_visual_overrides(key, &mut state);
        let plain = state.encode_to_vec();
        let env = match host_server::room_aead::seal_shared(
            room_aead,
            room_id,
            AeadKind::VisualOverrides,
            &plain,
        ) {
            Ok(env) => env,
            Err(e) => {
                log::warn!("visual_overrides seal failed: {e}");
                self.overrides_put_pending = true;
                return;
            }
        };
        let Some(pub_) = aux.overrides_pub() else {
            self.overrides_put_pending = true;
            return;
        };
        if put_soft("visual_overrides", pub_, &env) {
            self.last_dedicated_overrides = overrides.to_vec();
            self.last_dedicated_acks = acks.to_vec();
            self.last_overrides_put_at = Some(now);
            self.overrides_put_pending = false;
        } else {
            self.overrides_put_pending = true;
        }
    }

    fn put_grab_correct(
        &mut self,
        aux: &mut AuxPublisherCache,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        tick: u64,
        sample: &GrabCorrectSample,
    ) {
        let pose = sample.pose;
        let mut msg = GrabCorrect {
            slot: u32::from(sample.slot),
            tick,
            acked_intent_seq: sample.acked_intent_seq,
            entity_id: sample.entity_id,
            exists: sample.exists,
            holder: sample.holder,
            x: pose.x,
            y: pose.y,
            z: pose.z,
            qx: pose.qx,
            qy: pose.qy,
            qz: pose.qz,
            qw: pose.qw,
            sx: pose.sx,
            sy: pose.sy,
            sz: pose.sz,
            r: pose.r,
            g: pose.g,
            b: pose.b,
            a: pose.a,
            host_sig: Vec::new(),
        };
        sign_grab_correct(key, &mut msg);
        let plain = msg.encode_to_vec();
        let env = match host_server::room_aead::seal_shared(
            room_aead,
            room_id,
            AeadKind::GrabCorrect,
            &plain,
        ) {
            Ok(env) => env,
            Err(e) => {
                log::warn!("grab_correct/{} seal failed: {e}", sample.slot);
                return;
            }
        };
        let Some(pub_) = aux.grab_pub(sample.slot) else {
            return;
        };
        let _ = put_soft("grab_correct", pub_, &env);
    }
}
