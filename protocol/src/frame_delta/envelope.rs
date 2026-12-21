use alchemy_protocol_fb::{EntityPose, VisualOverride};
use flatbuffers::VerifierOptions;

use crate::decode_limits::{DecodeLimitError, MAX_FRAME_BYTES};
use crate::wire_crypto::{WireCryptoError, SIGNATURE_LENGTH};

/// Fixed 8-byte ASCII domain separation tag for 60Hz FlatBuffers `FrameDelta`.
///
/// Bound inside the Ed25519 signature input (`domain_hdr || fb_payload`) so host-signed
/// plaintexts of other wire kinds cannot be replayed as `FrameDelta`.
pub const FRAME_DELTA_DOMAIN: [u8; 8] = *b"ALCHFD01";

/// Outer Ed25519 signature length in bytes.
pub const FRAME_DELTA_SIG_LEN: usize = SIGNATURE_LENGTH;

/// Domain header length in bytes.
pub const FRAME_DELTA_DOMAIN_LEN: usize = FRAME_DELTA_DOMAIN.len();

/// Total fixed outer envelope header length (`64 + 8 = 72` bytes, 8-byte aligned).
pub const FRAME_DELTA_HEADER_LEN: usize = FRAME_DELTA_SIG_LEN + FRAME_DELTA_DOMAIN_LEN;

// Compile-time layout invariants for fixed-size FlatBuffers structs (no padding).
const _: () = assert!(core::mem::size_of::<EntityPose>() == 104);
const _: () = assert!(core::mem::size_of::<VisualOverride>() == 24);
const _: () = assert!(FRAME_DELTA_HEADER_LEN == 72);
const _: () = assert!(FRAME_DELTA_HEADER_LEN.is_multiple_of(8));

/// Explicit FlatBuffers [`VerifierOptions`] for untrusted `FrameDelta` payloads.
///
/// `FrameDelta` has a single root table with flat scalar/struct vectors, so strict table/depth
/// ceilings reject crafted cyclic or amplification graphs immediately.
pub fn frame_delta_verifier_options() -> VerifierOptions {
    VerifierOptions {
        max_depth: 16,
        max_tables: 64,
        max_apparent_size: MAX_FRAME_BYTES,
        ignore_missing_null_terminator: false,
    }
}

/// Errors produced while encoding, signing, verifying, or decoding a `FrameDelta` envelope.
#[derive(Debug)]
pub enum FrameDeltaError {
    /// Envelope is shorter than [`FRAME_DELTA_HEADER_LEN`] (72 bytes).
    EnvelopeTooShort { len: usize, min: usize },
    /// Envelope or FlatBuffers payload exceeds [`MAX_FRAME_BYTES`].
    PayloadTooLarge { len: usize, max: usize },
    /// Outer 8-byte domain header does not match [`FRAME_DELTA_DOMAIN`].
    InvalidDomainHeader([u8; 8]),
    /// Ed25519 public key, signature format, or signature verification failed.
    Crypto(WireCryptoError),
    /// FlatBuffers `file_identifier` does not match `"ALFD"`.
    MissingFileIdentifier,
    /// FlatBuffers Verifier rejected the buffer (bounds, alignment, cycle, depth, or size).
    InvalidFlatBuffer(flatbuffers::InvalidFlatbuffer),
    /// Post-decode count or range limit exceeded.
    Limit(DecodeLimitError),
    /// An `EntityPose` contains NaN or Inf.
    NonFiniteEntity { index: usize },
    /// An `EntityPose` has a degenerate / zero quaternion (`|q|^2 <= 1e-24`).
    ZeroQuaternion { index: usize },
    /// A `VisualOverride` contains NaN or Inf.
    NonFiniteVisualOverride { index: usize },
}

impl std::fmt::Display for FrameDeltaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EnvelopeTooShort { len, min } => {
                write!(f, "frame_delta envelope too short: {len} < {min} bytes")
            }
            Self::PayloadTooLarge { len, max } => {
                write!(f, "frame_delta payload too large: {len} > {max} bytes")
            }
            Self::InvalidDomainHeader(got) => {
                write!(f, "frame_delta invalid domain header: {got:02x?}")
            }
            Self::Crypto(e) => write!(f, "frame_delta crypto: {e}"),
            Self::MissingFileIdentifier => {
                write!(f, "frame_delta missing file identifier ALFD")
            }
            Self::InvalidFlatBuffer(e) => write!(f, "frame_delta invalid flatbuffer: {e}"),
            Self::Limit(e) => write!(f, "frame_delta limit: {e}"),
            Self::NonFiniteEntity { index } => {
                write!(f, "frame_delta upsert[{index}] has non-finite float")
            }
            Self::ZeroQuaternion { index } => {
                write!(
                    f,
                    "frame_delta upsert[{index}] has zero/degenerate quaternion"
                )
            }
            Self::NonFiniteVisualOverride { index } => {
                write!(
                    f,
                    "frame_delta visual_override[{index}] has non-finite float"
                )
            }
        }
    }
}

impl std::error::Error for FrameDeltaError {}

impl From<WireCryptoError> for FrameDeltaError {
    fn from(e: WireCryptoError) -> Self {
        Self::Crypto(e)
    }
}

impl From<DecodeLimitError> for FrameDeltaError {
    fn from(e: DecodeLimitError) -> Self {
        Self::Limit(e)
    }
}

impl From<flatbuffers::InvalidFlatbuffer> for FrameDeltaError {
    fn from(e: flatbuffers::InvalidFlatbuffer) -> Self {
        Self::InvalidFlatBuffer(e)
    }
}
