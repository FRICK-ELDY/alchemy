use crate::decode_limits;

/// Why [`validate_room_id`] rejected a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomIdError {
    Empty,
    ContainsSlash,
    TooLong,
    InvalidCharset,
}

impl std::fmt::Display for RoomIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "room_id must not be empty"),
            Self::ContainsSlash => write!(f, "room_id must not contain '/'"),
            Self::TooLong => write!(f, "room_id must be at most 64 bytes"),
            Self::InvalidCharset => {
                write!(f, "room_id must match [A-Za-z0-9_-]+")
            }
        }
    }
}

impl std::error::Error for RoomIdError {}

/// Max byte length for [`validate_room_id`] (x002e; shared with world).
pub const ROOM_ID_MAX_BYTES: usize = 64;

/// Validate `ROOM_ID` for Zenoh key segments / world Room Token (x0017 / x002e).
///
/// Guarantees: non-empty, no `/`, ≤ [`ROOM_ID_MAX_BYTES`], charset `[A-Za-z0-9_-]`.
/// Non-guarantees: URL encoding, Unicode, uniqueness.
pub fn validate_room_id(room_id: &str) -> Result<&str, RoomIdError> {
    if room_id.is_empty() {
        return Err(RoomIdError::Empty);
    }
    // Slash is also outside the charset below; keep a dedicated error so callers
    // (and tests) can distinguish Zenoh key-segment breaks from other bad chars.
    if room_id.contains('/') {
        return Err(RoomIdError::ContainsSlash);
    }
    if room_id.len() > ROOM_ID_MAX_BYTES {
        return Err(RoomIdError::TooLong);
    }
    if !room_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(RoomIdError::InvalidCharset);
    }
    Ok(room_id)
}

/// Why [`validate_wire_cap`] rejected a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireCapError {
    Empty,
    ContainsSlash,
    TooLong,
    InvalidCharset,
}

impl std::fmt::Display for WireCapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "wire_cap must not be empty"),
            Self::ContainsSlash => write!(f, "wire_cap must not contain '/'"),
            Self::TooLong => write!(f, "wire_cap must be at most 64 bytes"),
            Self::InvalidCharset => {
                write!(f, "wire_cap must match [A-Za-z0-9_-]+")
            }
        }
    }
}

impl std::error::Error for WireCapError {}

/// Max byte length for [`validate_wire_cap`] (x004e; Zenoh key segment).
pub const WIRE_CAP_MAX_BYTES: usize = 64;

/// Validate `wire_cap` for Zenoh key segments (same charset as [`validate_room_id`]).
pub fn validate_wire_cap(wire_cap: &str) -> Result<&str, WireCapError> {
    if wire_cap.is_empty() {
        return Err(WireCapError::Empty);
    }
    if wire_cap.contains('/') {
        return Err(WireCapError::ContainsSlash);
    }
    if wire_cap.len() > WIRE_CAP_MAX_BYTES {
        return Err(WireCapError::TooLong);
    }
    if !wire_cap
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(WireCapError::InvalidCharset);
    }
    Ok(wire_cap)
}

pub(super) fn room_prefix(room_id: &str, wire_cap: &str) -> String {
    format!("alchemy/dev/room/{room_id}/{wire_cap}")
}

/// Why [`parse_cell_id_segment`] rejected a value (x00be).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellIdSegmentError {
    Empty,
    ContainsSlash,
    WrongPartCount,
    InvalidInteger,
}

impl std::fmt::Display for CellIdSegmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "cell id segment must not be empty"),
            Self::ContainsSlash => write!(f, "cell id segment must not contain '/'"),
            Self::WrongPartCount => write!(f, "cell id segment must be cx_cy_cz"),
            Self::InvalidInteger => write!(f, "cell id axis must be a signed decimal integer"),
        }
    }
}

impl std::error::Error for CellIdSegmentError {}

/// Format a cell id as one Zenoh key segment (`cx_cy_cz`, e.g. `0_0_0`, `-1_-2_0`).
///
/// Same integer axes as shared-sim `CellId` (`CELL_SIZE_M=64` center origin); this crate
/// only formats indices and does not convert world coordinates.
pub fn format_cell_id_segment(cx: i32, cy: i32, cz: i32) -> String {
    format!("{cx}_{cy}_{cz}")
}

fn parse_i32_prefix(s: &str) -> Result<(i32, &str), CellIdSegmentError> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Err(CellIdSegmentError::InvalidInteger);
    }
    let mut i = 0;
    if bytes[0] == b'-' {
        i = 1;
        if i >= bytes.len() {
            return Err(CellIdSegmentError::InvalidInteger);
        }
    }
    let digit_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start {
        return Err(CellIdSegmentError::InvalidInteger);
    }
    let n = s[..i]
        .parse::<i32>()
        .map_err(|_| CellIdSegmentError::InvalidInteger)?;
    Ok((n, &s[i..]))
}

/// Parse a cell id segment produced by [`format_cell_id_segment`].
///
/// Guarantees: exactly three signed decimal axes separated by `_` (supports negatives
/// such as `-1_-2_0`). Rejects `/`, empty parts, and trailing junk.
pub fn parse_cell_id_segment(s: &str) -> Result<[i32; 3], CellIdSegmentError> {
    if s.is_empty() {
        return Err(CellIdSegmentError::Empty);
    }
    if s.contains('/') {
        return Err(CellIdSegmentError::ContainsSlash);
    }
    let mut vals = [0i32; 3];
    let mut rest = s;
    for (i, slot) in vals.iter_mut().enumerate() {
        let (n, next) = parse_i32_prefix(rest)?;
        *slot = n;
        if i < 2 {
            rest = next
                .strip_prefix('_')
                .ok_or(CellIdSegmentError::WrongPartCount)?;
        } else if !next.is_empty() {
            return Err(CellIdSegmentError::WrongPartCount);
        }
    }
    Ok(vals)
}

/// Max byte length of an audio `sender_sub` key segment (aligned with Presence `sub`).
pub const AUDIO_SENDER_SUB_MAX_BYTES: usize = decode_limits::MAX_PRESENCE_SUB_BYTES;

/// Why a `sender_sub` is not a valid `…/audio/{sender_sub}` segment (x0149).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSenderSubError {
    Empty,
    TooLong,
    /// Anything outside `[A-Za-z0-9_-]` (rejects `/`, Zenoh wildcards `*` `$` `?` `#`, etc.).
    InvalidCharset,
}

impl std::fmt::Display for AudioSenderSubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "sender_sub must not be empty"),
            Self::TooLong => write!(
                f,
                "sender_sub must be at most {AUDIO_SENDER_SUB_MAX_BYTES} bytes"
            ),
            Self::InvalidCharset => write!(f, "sender_sub must match [A-Za-z0-9_-]+"),
        }
    }
}

impl std::error::Error for AudioSenderSubError {}

/// Validate `sender_sub` for an audio key segment (x0149).
///
/// Guarantees: non-empty, ≤ [`AUDIO_SENDER_SUB_MAX_BYTES`], `[A-Za-z0-9_-]` only.
/// Non-guarantees: the sub belongs to a real user — authenticity is the sender signature,
/// not the key expression (any guest may put to any `…/audio/{sub}` under CN-level ACL).
pub fn validate_audio_sender_sub(sender_sub: &str) -> Result<&str, AudioSenderSubError> {
    if sender_sub.is_empty() {
        return Err(AudioSenderSubError::Empty);
    }
    if sender_sub.len() > AUDIO_SENDER_SUB_MAX_BYTES {
        return Err(AudioSenderSubError::TooLong);
    }
    if !sender_sub
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(AudioSenderSubError::InvalidCharset);
    }
    Ok(sender_sub)
}
