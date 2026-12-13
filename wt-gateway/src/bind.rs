//! Wire auth allocate identity → co-located zenohd bus / Echo (x0158 / x0161).
//!
//! # Guarantees
//! - One [`GuestIdentity`] → one [`ZenohRoomBus`] (no pooling).
//! - Requires allocate identity paths; does not open Zenoh before ticket auth (caller order).
//!
//! # Non-guarantees
//! - CDN edge.

use crate::allocate::GuestIdentity;
use alchemy_protocol::space_transport::PathLimits;

use crate::bridge::EchoBridge;
use crate::room_bus::{BusError, ZenohRoomBus};

/// Open mTLS [`ZenohRoomBus`] from allocate identity (1 WT = 1 Session).
pub fn open_zenoh_room_bus(
    identity: &GuestIdentity,
    allowed_prefix: impl Into<String>,
    zenoh_endpoint: &str,
) -> Result<ZenohRoomBus, BusError> {
    let cert = identity
        .cert_path
        .to_str()
        .ok_or_else(|| BusError::Open("cert_path is not valid UTF-8".into()))?;
    let key = identity
        .key_path
        .to_str()
        .ok_or_else(|| BusError::Open("key_path is not valid UTF-8".into()))?;
    ZenohRoomBus::open_mtls(zenoh_endpoint, allowed_prefix, cert, key)
}

/// Open mTLS to co-located zenohd and wrap an [`EchoBridge`] (1 WT = 1 Session).
pub fn bind_zenoh_echo(
    identity: &GuestIdentity,
    allowed_prefix: impl Into<String>,
    zenoh_endpoint: &str,
    control_stream: u64,
    limits: PathLimits,
) -> Result<EchoBridge<ZenohRoomBus>, BusError> {
    let bus = open_zenoh_room_bus(identity, allowed_prefix, zenoh_endpoint)?;
    Ok(EchoBridge::new(bus, control_stream, limits))
}
