//! Error types. Device faults are kept distinct so a UI can tell "no device" from "permission
//! denied" from "device went away" (x0150 requirement).

use std::fmt;

/// Direction of an audio stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Input,
    Output,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Input => "input",
            Self::Output => "output",
        })
    }
}

/// Why a device could not be used (or stopped being usable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceFault {
    /// No such device (never existed, or no device of this direction at all).
    NotFound,
    /// The device disappeared while in use (unplugged, disabled).
    Lost,
    /// The OS refused access (microphone privacy setting, missing group membership).
    PermissionDenied,
    /// Another application holds the device exclusively.
    Busy,
    /// The audio host / daemon is not running or not installed.
    HostUnavailable,
    /// The device offers no configuration this crate can convert from / to 48 kHz.
    UnsupportedConfig,
    /// Anything else; the message is for logs, not for branching.
    Other(String),
}

impl fmt::Display for DeviceFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("device not found"),
            Self::Lost => f.write_str("device lost"),
            Self::PermissionDenied => f.write_str("permission denied"),
            Self::Busy => f.write_str("device busy"),
            Self::HostUnavailable => f.write_str("audio host unavailable"),
            Self::UnsupportedConfig => f.write_str("unsupported device configuration"),
            Self::Other(m) => write!(f, "audio error: {m}"),
        }
    }
}

/// Failure to open or operate an audio stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioError {
    pub direction: Option<Direction>,
    pub fault: DeviceFault,
}

impl AudioError {
    pub fn new(direction: Direction, fault: DeviceFault) -> Self {
        Self {
            direction: Some(direction),
            fault,
        }
    }

    /// An error not tied to one direction (e.g. device enumeration).
    pub fn host(fault: DeviceFault) -> Self {
        Self {
            direction: None,
            fault,
        }
    }
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.direction {
            Some(d) => write!(f, "{d}: {}", self.fault),
            None => self.fault.fmt(f),
        }
    }
}

impl std::error::Error for AudioError {}

/// Opus boundary failure. Never carries payload bytes (they come from untrusted peers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// PCM slice is not exactly [`crate::FRAME_SAMPLES`] samples.
    WrongFrameLen { got: usize },
    /// PCM contains `NaN` / `Inf`.
    NonFinitePcm,
    /// Empty payload (an empty slice means "lost" to libopus; callers must use PLC instead).
    EmptyPayload,
    /// Payload longer than [`alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES`].
    PayloadTooLarge { len: usize },
    /// Payload is not a single 20 ms Opus frame (bad TOC, other duration, multi-frame packet).
    NotSingle20msFrame,
    /// [`crate::codec::OpusDecoder::decode_fec`]: the packet carries no in-band redundancy
    /// (libopus would silently conceal instead of recovering).
    NoInbandFec,
    /// libopus reported an error.
    Opus(&'static str),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongFrameLen { got } => write!(f, "frame must be 960 samples, got {got}"),
            Self::NonFinitePcm => f.write_str("pcm contains non-finite samples"),
            Self::EmptyPayload => f.write_str("empty opus payload"),
            Self::PayloadTooLarge { len } => write!(f, "opus payload too large: {len} bytes"),
            Self::NotSingle20msFrame => f.write_str("payload is not a single 20 ms opus frame"),
            Self::NoInbandFec => f.write_str("packet carries no in-band FEC"),
            Self::Opus(m) => write!(f, "opus error: {m}"),
        }
    }
}

impl std::error::Error for CodecError {}

impl From<opus::Error> for CodecError {
    fn from(e: opus::Error) -> Self {
        Self::Opus(e.description())
    }
}
