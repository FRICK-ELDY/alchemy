//! Post-auth WT ↔ room-bus Echo (x0158). Control Stream and Datagram stay separated.
//!
//! # Guarantees
//! - Echo uses [`alchemy_protocol::space_transport`] kinds / keys (no local dialect).
//! - Control Echo never accepted on Datagram; Datagram Echo never on control Stream.
//! - Prefix-foreign keys are rejected by the bus gate.
//! - [`BridgeEvent::HostGenerationChanged`] does **not** close the WT session (D14).
//! - One [`EchoBridge`] owns one [`RoomBus`] (no pooling across WT connections).
//!
//! # Non-guarantees
//! - Live `wtransport` bind; production Intent/Frame; lease renewal.

use alchemy_protocol::space_transport::{
    assert_inbound_carriage, decode_space_frame, echo_control_key, echo_datagram_key,
    encode_space_frame, Carriage, CarriageError, KIND_ECHO_CONTROL, KIND_ECHO_DATAGRAM,
};

use crate::room_bus::{BusError, RoomBus};

/// Negotiated max Datagram size for the path (must not be a hard-coded Gateway MTU contract).
#[derive(Debug, Clone, Copy)]
pub struct PathLimits {
    pub max_datagram_size: usize,
}

impl Default for PathLimits {
    fn default() -> Self {
        // Test / harness default only — production must pass the negotiated value.
        Self {
            max_datagram_size: 1200,
        }
    }
}

#[derive(Debug, Clone)]
pub enum BridgeEvent {
    /// Additional bidi after auth (edit lane); Echo harness uses the auth control stream id.
    BidiStream {
        stream_id: u64,
    },
    StreamData {
        stream_id: u64,
        data: Vec<u8>,
    },
    Datagram {
        data: Vec<u8>,
    },
    UniStream {
        stream_id: u64,
    },
    UniData {
        stream_id: u64,
        data: Vec<u8>,
    },
    /// Host handoff signal — must not tear down WT (D14).
    HostGenerationChanged {
        generation: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeReject {
    Carriage(CarriageError),
    Frame(String),
    Bus(String),
    UnknownStream,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeOutcome {
    Pending,
    /// Echo bytes to write back on the control Stream.
    ControlEcho {
        data: Vec<u8>,
    },
    /// Echo bytes to send back as a Datagram.
    DatagramEcho {
        data: Vec<u8>,
    },
    /// Uni-stream Echo (oversized datagram-lane frames).
    UniEcho {
        stream_id: u64,
        data: Vec<u8>,
    },
    Rejected(BridgeReject),
    /// Host generation noted; connection stays open.
    HostGenerationIgnored {
        generation: u64,
    },
}

pub struct EchoBridge<B: RoomBus> {
    bus: B,
    limits: PathLimits,
    /// Control stream id established during auth (1-RTT ticket stream).
    control_stream: u64,
    host_generation: Option<u64>,
    uni_bufs: std::collections::BTreeMap<u64, Vec<u8>>,
}

impl<B: RoomBus> EchoBridge<B> {
    pub fn new(bus: B, control_stream: u64, limits: PathLimits) -> Self {
        Self {
            bus,
            limits,
            control_stream,
            host_generation: None,
            uni_bufs: std::collections::BTreeMap::new(),
        }
    }

    pub fn bus(&self) -> &B {
        &self.bus
    }

    pub fn host_generation(&self) -> Option<u64> {
        self.host_generation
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
            BridgeEvent::UniStream { stream_id } => {
                self.uni_bufs.entry(stream_id).or_default();
                BridgeOutcome::Pending
            }
            BridgeEvent::UniData { stream_id, data } => self.on_uni(stream_id, data),
        }
    }

    fn on_stream(&mut self, stream_id: u64, data: Vec<u8>) -> BridgeOutcome {
        if stream_id != self.control_stream {
            // Edit / other bidi: not Echo control lane in this slice.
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
                if kind != KIND_ECHO_CONTROL {
                    return BridgeOutcome::Rejected(BridgeReject::Frame(format!(
                        "expected echo_control kind, got {kind}"
                    )));
                }
                let key = echo_control_key(self.bus.allowed_prefix());
                if let Err(e) = self.bus.put(&key, payload) {
                    return bus_reject(e);
                }
                match encode_space_frame(KIND_ECHO_CONTROL, payload) {
                    Ok(out) => BridgeOutcome::ControlEcho { data: out },
                    Err(e) => BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string())),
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
                if kind != KIND_ECHO_DATAGRAM {
                    return BridgeOutcome::Rejected(BridgeReject::Frame(format!(
                        "expected echo_datagram kind, got {kind}"
                    )));
                }
                let key = echo_datagram_key(self.bus.allowed_prefix());
                if let Err(e) = self.bus.put(&key, payload) {
                    return bus_reject(e);
                }
                match encode_space_frame(KIND_ECHO_DATAGRAM, payload) {
                    Ok(out) => BridgeOutcome::DatagramEcho { data: out },
                    Err(e) => BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string())),
                }
            }
        }
    }

    fn on_uni(&mut self, stream_id: u64, data: Vec<u8>) -> BridgeOutcome {
        {
            let buf = self.uni_bufs.entry(stream_id).or_default();
            buf.extend_from_slice(&data);
            match decode_space_frame(buf) {
                Err(alchemy_protocol::wt_control::FrameError::Truncated) => {
                    return BridgeOutcome::Pending;
                }
                Err(e) => {
                    self.uni_bufs.remove(&stream_id);
                    return BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string()));
                }
                Ok(_) => {}
            }
        }
        let Some(buf) = self.uni_bufs.remove(&stream_id) else {
            return BridgeOutcome::Pending;
        };
        let (kind, payload) = match decode_space_frame(&buf) {
            Ok(pair) => pair,
            Err(e) => {
                return BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string()));
            }
        };
        if let Err(e) = assert_inbound_carriage(
            kind,
            payload.len(),
            self.limits.max_datagram_size,
            Carriage::UniStream,
        ) {
            return BridgeOutcome::Rejected(BridgeReject::Carriage(e));
        }
        // Harness: only oversized frame_delta would use uni; Echo datagram must fit Datagram.
        let key = echo_datagram_key(self.bus.allowed_prefix());
        if let Err(e) = self.bus.put(&key, payload) {
            return bus_reject(e);
        }
        match encode_space_frame(kind, payload) {
            Ok(out) => BridgeOutcome::UniEcho {
                stream_id,
                data: out,
            },
            Err(e) => BridgeOutcome::Rejected(BridgeReject::Frame(e.to_string())),
        }
    }
}

fn bus_reject(e: BusError) -> BridgeOutcome {
    BridgeOutcome::Rejected(BridgeReject::Bus(e.to_string()))
}

/// Attempt a put on an explicit key (used by tests for foreign prefix probes).
pub fn try_put_key<B: RoomBus>(bus: &B, key: &str, payload: &[u8]) -> Result<(), BusError> {
    bus.put(key, payload)
}
