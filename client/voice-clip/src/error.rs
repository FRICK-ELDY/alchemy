//! Error types (x014f). Every ingest check fails closed: a rejected frame is never stored.
//! Context, size, signature-length, codec and checkpoint-structure checks run before the ring's
//! clock advances. Ordering (`NotIncreasing`) and weak-key checks need stream state and run after
//! time-based housekeeping, which only frees entries that are already expired; a rejection never
//! stores anything.

use std::fmt;

/// Why a frame / checkpoint / room change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingError {
    /// No room is set ([`crate::VoiceClipRingBuffer::set_room`] not called, or left).
    NoRoom,
    /// `room_id` is empty or longer than the wire limit.
    BadRoomId,
    /// The stream context belongs to a different room than the ring.
    RoomMismatch,
    /// `sender_sub` fails `validate_audio_sender_sub` (empty, too long, or outside `[A-Za-z0-9_-]`).
    BadSenderSub,
    /// `session_pub` is not a valid, non-weak 32-byte Ed25519 key.
    BadSessionPub,
    /// Frame / checkpoint `sig` is not exactly 64 bytes.
    BadSigLen(usize),
    /// Payload longer than the wire limit.
    PayloadTooLarge(usize),
    /// Codec is unspecified or unknown.
    UnknownCodec(i32),
    /// Frame `seq` (or checkpoint `start_seq`) did not strictly increase within the stream.
    NotIncreasing { last: u64, next: u64 },
    /// Checkpoint span / digest is structurally invalid.
    BadCheckpoint,
}

impl fmt::Display for RingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRoom => write!(f, "no room set"),
            Self::BadRoomId => write!(f, "room_id empty or too long"),
            Self::RoomMismatch => write!(f, "stream context is for a different room"),
            Self::BadSenderSub => write!(f, "sender_sub empty, too long, or outside [A-Za-z0-9_-]"),
            Self::BadSessionPub => write!(f, "session_pub is not a valid 32-byte key"),
            Self::BadSigLen(n) => write!(f, "sig length {n}, expected 64"),
            Self::PayloadTooLarge(n) => write!(f, "payload {n} bytes exceeds the wire limit"),
            Self::UnknownCodec(c) => write!(f, "unknown audio codec {c}"),
            Self::NotIncreasing { last, next } => {
                write!(f, "sequence not increasing: {next} after {last}")
            }
            Self::BadCheckpoint => write!(f, "structurally invalid checkpoint"),
        }
    }
}

impl std::error::Error for RingError {}

/// Why an explicit report draft could not be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftError {
    /// A draft is already held (at most one); release it first.
    AlreadyActive,
    /// Nothing selectable in the live window (a report may still be sent without audio).
    Empty,
    /// The cut exceeds the byte cap.
    TooLarge,
}

impl fmt::Display for DraftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyActive => write!(f, "a report draft is already held"),
            Self::Empty => write!(f, "no audio available for the selection"),
            Self::TooLarge => write!(f, "selection exceeds the draft byte cap"),
        }
    }
}

impl std::error::Error for DraftError {}
