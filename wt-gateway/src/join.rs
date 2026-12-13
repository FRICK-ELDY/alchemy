//! Post-auth narrow join bus (x015a): Intent put / frame sub / snapshot query.
//!
//! # Guarantees
//! - Uses [`alchemy_protocol::space_transport`] kinds / keys (no local dialect).
//! - [`KIND_INPUT`] on Datagram → put `{prefix}input` (no Echo of Intent).
//! - [`KIND_SNAPSHOT_QUERY`] on control Stream → query `{prefix}snapshot` → control reply.
//! - Subscribed `{prefix}frame` or `{prefix}frame/cell/…` samples leave as
//!   [`KIND_FRAME_DELTA`] (InMemory or live [`ZenohRoomBus`](crate::ZenohRoomBus)).
//! - Prefix-foreign keys are rejected by the bus gate.
//! - [`BridgeEvent::HostGenerationChanged`] does **not** close the WT session (D14).
//! - One [`NarrowJoinBridge`] owns one [`RoomBus`] (no pooling across WT connections).
//! - [`replace_bus`] re-subscribes the previous frame key after lease mTLS swap (x0161).
//!
//! # Non-guarantees
//! - Live `wtransport` bind without feature `live-wt`; full Moore Interest; voice / edit.
//! - Space-frame payloads above [`alchemy_protocol::space_transport::MAX_SPACE_PAYLOAD_BYTES`]
//!   (64 KiB; native frame ceiling may be higher).

use alchemy_protocol::space_transport::{
    assert_inbound_carriage, decode_space_frame, encode_space_frame, frame_bus_key,
    frame_cell_bus_key, input_bus_key, required_carriage, snapshot_bus_key, Carriage,
    CarriageError, PathLimits, KIND_FRAME_DELTA, KIND_INPUT, KIND_SNAPSHOT_QUERY,
};

use crate::bridge::{BridgeEvent, BridgeOutcome, BridgeReject};
use crate::room_bus::{BusError, RoomBus, SubscriptionId};

/// Uni stream ids for oversized outbound frame_delta (avoid 0 / control stream collision).
const FRAME_UNI_STREAM_BASE: u64 = 0xFFFF_0000;

pub struct NarrowJoinBridge<B: RoomBus> {
    bus: B,
    limits: PathLimits,
    control_stream: u64,
    host_generation: Option<u64>,
    frame_sub: Option<SubscriptionId>,
    /// Exact key last passed to [`RoomBus::subscribe`] (for lease [`replace_bus`]).
    frame_key: Option<String>,
    next_frame_uni: u64,
}

impl<B: RoomBus> NarrowJoinBridge<B> {
    pub fn new(bus: B, control_stream: u64, limits: PathLimits) -> Self {
        Self {
            bus,
            limits,
            control_stream,
            host_generation: None,
            frame_sub: None,
            frame_key: None,
            next_frame_uni: FRAME_UNI_STREAM_BASE,
        }
    }

    pub fn bus(&self) -> &B {
        &self.bus
    }

    pub fn host_generation(&self) -> Option<u64> {
        self.host_generation
    }

    /// Swap the owned [`RoomBus`] (lease mTLS rollover) and re-subscribe the prior frame key.
    ///
    /// Subscribes on the **new** bus before dropping the old one so a failed re-subscribe
    /// leaves the previous Session / inbox intact.
    pub fn replace_bus(&mut self, bus: B) -> Result<(), BusError> {
        if let Some(ref key) = self.frame_key {
            let id = bus.subscribe(key)?;
            self.bus = bus;
            self.frame_sub = Some(id);
        } else {
            self.bus = bus;
            self.frame_sub = None;
        }
        Ok(())
    }

    /// Subscribe room `…/frame` (narrow: one key, not full Moore).
    pub fn subscribe_room_frame(&mut self) -> Result<SubscriptionId, BusError> {
        let key = frame_bus_key(self.bus.allowed_prefix());
        let id = self.bus.subscribe(&key)?;
        if let Some(old) = self.frame_sub.take() {
            self.bus.unsubscribe(old);
        }
        self.frame_sub = Some(id);
        self.frame_key = Some(key);
        Ok(id)
    }

    /// Subscribe a single `…/frame/cell/{cx}_{cy}_{cz}` (narrow alternative to room frame).
    pub fn subscribe_frame_cell(
        &mut self,
        cx: i32,
        cy: i32,
        cz: i32,
    ) -> Result<SubscriptionId, BusError> {
        let key = frame_cell_bus_key(self.bus.allowed_prefix(), cx, cy, cz);
        let id = self.bus.subscribe(&key)?;
        if let Some(old) = self.frame_sub.take() {
            self.bus.unsubscribe(old);
        }
        self.frame_sub = Some(id);
        self.frame_key = Some(key);
        Ok(id)
    }

    pub fn handle(&mut self, event: BridgeEvent) -> BridgeOutcome {
        match event {
            BridgeEvent::HostGenerationChanged { generation } => {
                self.host_generation = Some(generation);
                BridgeOutcome::HostGenerationIgnored { generation }
            }
            BridgeEvent::BidiStream { .. } => BridgeOutcome::Pending,
            BridgeEvent::StreamData { stream_id, data } => self.on_stream(stream_id, data),
            BridgeEvent::Datagram { data } => self.on_datagram(data),
            BridgeEvent::UniStream { .. } | BridgeEvent::UniData { .. } => {
                // Narrow join does not accept uni Input; oversized frame_delta from host
                // is produced via [`drain_frame_outbound`], not client uni upload.
                BridgeOutcome::Rejected(BridgeReject::UnknownStream)
            }
        }
    }

    /// Drain subscribed frame samples into client-bound space frames.
    pub fn drain_frame_outbound(&mut self) -> Vec<BridgeOutcome> {
        let Some(want) = self.frame_sub else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (id, _key, payload) in self.bus.poll_inbound() {
            if id != want {
                continue;
            }
            match encode_frame_delta(&payload, self.limits, &mut self.next_frame_uni) {
                Ok(outcome) => out.push(outcome),
                Err(reject) => out.push(BridgeOutcome::Rejected(reject)),
            }
        }
        out
    }

    fn on_stream(&mut self, stream_id: u64, data: Vec<u8>) -> BridgeOutcome {
        if stream_id != self.control_stream {
            return BridgeOutcome::Rejected(BridgeReject::UnknownStream);
        }
        match decode_space_frame(&data) {
            Err(e) => BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string())),
            Ok((kind, payload)) => {
                if let Err(e) = assert_inbound_carriage(
                    kind,
                    payload.len(),
                    self.limits.max_datagram_size,
                    Carriage::ControlStream,
                ) {
                    return BridgeOutcome::Rejected(BridgeReject::Carriage(e));
                }
                if kind != KIND_SNAPSHOT_QUERY {
                    return BridgeOutcome::Rejected(BridgeReject::Frame(format!(
                        "expected snapshot_query kind, got {kind}"
                    )));
                }
                let key = snapshot_bus_key(self.bus.allowed_prefix());
                match self.bus.query(&key, payload) {
                    Err(e) => bus_reject(e),
                    Ok(samples) => {
                        let Some(body) = samples.into_iter().next() else {
                            return BridgeOutcome::Rejected(BridgeReject::Bus(
                                "snapshot_empty".into(),
                            ));
                        };
                        match encode_space_frame(KIND_SNAPSHOT_QUERY, &body) {
                            Ok(out) => BridgeOutcome::ControlEcho { data: out },
                            Err(e) => BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string())),
                        }
                    }
                }
            }
        }
    }

    fn on_datagram(&mut self, data: Vec<u8>) -> BridgeOutcome {
        match decode_space_frame(&data) {
            Err(e) => BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string())),
            Ok((kind, payload)) => {
                if let Err(e) = assert_inbound_carriage(
                    kind,
                    payload.len(),
                    self.limits.max_datagram_size,
                    Carriage::Datagram,
                ) {
                    return BridgeOutcome::Rejected(BridgeReject::Carriage(e));
                }
                if kind != KIND_INPUT {
                    return BridgeOutcome::Rejected(BridgeReject::Frame(format!(
                        "expected input kind, got {kind}"
                    )));
                }
                let key = input_bus_key(self.bus.allowed_prefix());
                if let Err(e) = self.bus.put(&key, payload) {
                    return bus_reject(e);
                }
                BridgeOutcome::Pending
            }
        }
    }
}

fn encode_frame_delta(
    payload: &[u8],
    limits: PathLimits,
    uni_stream_id: &mut u64,
) -> Result<BridgeOutcome, BridgeReject> {
    let carriage = required_carriage(KIND_FRAME_DELTA, payload.len(), limits.max_datagram_size)
        .map_err(BridgeReject::Carriage)?;
    let data = encode_space_frame(KIND_FRAME_DELTA, payload)
        .map_err(|e| BridgeReject::Frame(e.to_string()))?;
    match carriage {
        Carriage::Datagram => Ok(BridgeOutcome::DatagramEcho { data }),
        Carriage::UniStream => {
            let stream_id = *uni_stream_id;
            *uni_stream_id = uni_stream_id.saturating_add(1);
            Ok(BridgeOutcome::UniEcho { stream_id, data })
        }
        Carriage::ControlStream | Carriage::EditStream => {
            Err(BridgeReject::Carriage(CarriageError::CarriageMismatch))
        }
    }
}

fn bus_reject(e: BusError) -> BridgeOutcome {
    BridgeOutcome::Rejected(BridgeReject::Bus(e.to_string()))
}

/// Attempt a query on an explicit key (used by tests for foreign prefix probes).
pub fn try_query_key<B: RoomBus>(
    bus: &B,
    key: &str,
    payload: &[u8],
) -> Result<Vec<Vec<u8>>, BusError> {
    bus.query(key, payload)
}
