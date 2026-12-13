//! Wire auth allocate identity → co-located zenohd Echo bridge (x0158).
//!
//! # Guarantees
//! - One [`GuestIdentity`] → one [`ZenohRoomBus`] → one [`EchoBridge`] (no pooling).
//! - Requires allocate identity paths; does not open Zenoh before ticket auth (caller order).
//!
//! # Non-guarantees
//! - Live `wtransport` accept loop; CDN edge.

use crate::allocate::GuestIdentity;
use alchemy_protocol::space_transport::PathLimits;

use crate::bridge::EchoBridge;
use crate::room_bus::{BusError, ZenohRoomBus};

/// Open mTLS to co-located zenohd and wrap an [`EchoBridge`] (1 WT = 1 Session).
pub fn bind_zenoh_echo(
    identity: &GuestIdentity,
    allowed_prefix: impl Into<String>,
    zenoh_endpoint: &str,
    control_stream: u64,
    limits: PathLimits,
) -> Result<EchoBridge<ZenohRoomBus>, BusError> {
    let cert = identity
        .cert_path
        .to_str()
        .ok_or_else(|| BusError::Open("cert_path is not valid UTF-8".into()))?;
    let key = identity
        .key_path
        .to_str()
        .ok_or_else(|| BusError::Open("key_path is not valid UTF-8".into()))?;
    let bus = ZenohRoomBus::open_mtls(zenoh_endpoint, allowed_prefix, cert, key)?;
    Ok(EchoBridge::new(bus, control_stream, limits))
}
