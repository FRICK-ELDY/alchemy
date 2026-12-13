//! x015e: public-edge join diagnostics (CSP host is separate; this is UX copy).
//!
//! # Guarantees
//! - User-facing reasons for Gateway [`WtCloseCode`] come **only** from
//!   [`alchemy_protocol::wt_control::WtCloseCode`] (numeric + `as_str` names).
//! - This module does **not** invent new application close codes.
//! - [`PublicEdgeReason::ProtocolMismatch`] exposes a reload CTA (`reload_suggested`).
//! - [`PublicEdgeReason::UdpUnreachable`] is a **client-local** reason (not a close code):
//!   UDP/443 failure before a Gateway close arrives.
//! - Close-code name lookup uses [`WtCloseCode::ALL`] / [`WtCloseCode::from_str_name`].
//!
//! # Non-guarantees
//! - Live WebTransport error → DOM wiring (shell demo: `public/shell.js?diag=`).
//! - i18n; copy is English until a shell layer exists.
//! - Distinguishing every TLS/QUIC stack error beyond UDP-unreachable vs close-code paths.

use alchemy_protocol::wt_control::WtCloseCode;

/// Why the guest cannot join / stay on the public Web edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublicEdgeReason {
    /// [`WtCloseCode::AuthFailed`] — ticket reject / malformed auth frame.
    AuthFailed,
    /// [`WtCloseCode::OriginDenied`].
    OriginDenied,
    /// [`WtCloseCode::AuthTimeout`].
    AuthTimeout,
    /// [`WtCloseCode::FrameTooLarge`].
    FrameTooLarge,
    /// [`WtCloseCode::ProtocolMismatch`] — pin / `protocols` negotiation failed.
    ProtocolMismatch,
    /// [`WtCloseCode::SessionConflict`].
    SessionConflict,
    /// [`WtCloseCode::PreAuthTraffic`].
    PreAuthTraffic,
    /// [`WtCloseCode::SessionRevoked`].
    SessionRevoked,
    /// [`WtCloseCode::LeaseDenied`].
    LeaseDenied,
    /// Client-local: WebTransport / QUIC (UDP/443) did not become usable.
    /// Not a Gateway close code — do not encode as `WtCloseCode`.
    UdpUnreachable,
}

impl PublicEdgeReason {
    /// Map a Gateway application close code (protocol SSoT).
    pub const fn from_close_code(code: WtCloseCode) -> Self {
        match code {
            WtCloseCode::AuthFailed => Self::AuthFailed,
            WtCloseCode::OriginDenied => Self::OriginDenied,
            WtCloseCode::AuthTimeout => Self::AuthTimeout,
            WtCloseCode::FrameTooLarge => Self::FrameTooLarge,
            WtCloseCode::ProtocolMismatch => Self::ProtocolMismatch,
            WtCloseCode::SessionConflict => Self::SessionConflict,
            WtCloseCode::PreAuthTraffic => Self::PreAuthTraffic,
            WtCloseCode::SessionRevoked => Self::SessionRevoked,
            WtCloseCode::LeaseDenied => Self::LeaseDenied,
        }
    }

    /// Map a numeric close code when it is a known [`WtCloseCode`].
    pub fn from_close_code_u32(code: u32) -> Option<Self> {
        WtCloseCode::from_u32(code).map(Self::from_close_code)
    }

    /// Map a protocol close-code **name** (`WtCloseCode::as_str`).
    pub fn from_close_code_name(name: &str) -> Option<Self> {
        WtCloseCode::from_str_name(name).map(Self::from_close_code)
    }

    /// Machine-readable key. Close-derived reasons reuse protocol `as_str` names.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthFailed => "auth_failed",
            Self::OriginDenied => "origin_denied",
            Self::AuthTimeout => "auth_timeout",
            Self::FrameTooLarge => "frame_too_large",
            Self::ProtocolMismatch => "protocol_mismatch",
            Self::SessionConflict => "session_conflict",
            Self::PreAuthTraffic => "pre_auth_traffic",
            Self::SessionRevoked => "session_revoked",
            Self::LeaseDenied => "lease_denied",
            Self::UdpUnreachable => "udp_unreachable",
        }
    }

    /// User-facing copy (English; shell has no i18n layer yet).
    pub const fn user_message(self) -> &'static str {
        match self {
            Self::AuthFailed => {
                "This room rejected the join ticket. Sign in again and request a new ticket."
            }
            Self::OriginDenied => {
                "This page origin is not allowed for Web Guest. Open the official guest site."
            }
            Self::AuthTimeout => {
                "Join timed out before the ticket was accepted. Check your connection and try again."
            }
            Self::FrameTooLarge => {
                "The join request was too large for the gateway. Reload and try again."
            }
            Self::ProtocolMismatch => {
                "This page is out of date for the room protocol. Reload the page to get a matching build."
            }
            Self::SessionConflict => {
                "Too many active sessions for this account in this room. Close another device or tab and try again."
            }
            Self::PreAuthTraffic => {
                "The gateway closed the connection during setup. Reload and try again."
            }
            Self::SessionRevoked => {
                "You were removed from this room. Ask the host if you need to rejoin."
            }
            Self::LeaseDenied => {
                "Your Web session lease could not be renewed. Rejoin the room for a new ticket."
            }
            Self::UdpUnreachable => {
                "This network cannot reach Web Guest (UDP/443 required). Web join is unavailable here; try another network or the native client."
            }
        }
    }

    /// True when the UI should offer an explicit reload control (version / pin mismatch).
    pub const fn reload_suggested(self) -> bool {
        matches!(self, Self::ProtocolMismatch)
    }

    /// True when this reason corresponds to a protocol [`WtCloseCode`] (not client-local).
    pub const fn is_protocol_close_code(self) -> bool {
        !matches!(self, Self::UdpUnreachable)
    }

    /// Protocol close code when this reason was derived from Gateway close.
    pub const fn close_code(self) -> Option<WtCloseCode> {
        match self {
            Self::AuthFailed => Some(WtCloseCode::AuthFailed),
            Self::OriginDenied => Some(WtCloseCode::OriginDenied),
            Self::AuthTimeout => Some(WtCloseCode::AuthTimeout),
            Self::FrameTooLarge => Some(WtCloseCode::FrameTooLarge),
            Self::ProtocolMismatch => Some(WtCloseCode::ProtocolMismatch),
            Self::SessionConflict => Some(WtCloseCode::SessionConflict),
            Self::PreAuthTraffic => Some(WtCloseCode::PreAuthTraffic),
            Self::SessionRevoked => Some(WtCloseCode::SessionRevoked),
            Self::LeaseDenied => Some(WtCloseCode::LeaseDenied),
            Self::UdpUnreachable => None,
        }
    }
}

/// Diagnose from a Gateway close (numeric). Unknown codes → `None` (do not invent).
pub fn diagnose_close_u32(code: u32) -> Option<PublicEdgeReason> {
    PublicEdgeReason::from_close_code_u32(code)
}

/// Diagnose from a Gateway close name. Unknown names → `None`.
pub fn diagnose_close_name(name: &str) -> Option<PublicEdgeReason> {
    PublicEdgeReason::from_close_code_name(name)
}

/// Client-local UDP/443 failure (manual or adapter-reported).
pub const fn diagnose_udp_unreachable() -> PublicEdgeReason {
    PublicEdgeReason::UdpUnreachable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_protocol_close_code_maps_and_reuses_name() {
        for code in WtCloseCode::ALL {
            let reason = PublicEdgeReason::from_close_code(code);
            assert_eq!(reason.as_str(), code.as_str());
            assert_eq!(reason.close_code(), Some(code));
            assert!(reason.is_protocol_close_code());
            assert!(!reason.user_message().is_empty());
            assert_eq!(
                PublicEdgeReason::from_close_code_u32(code.as_u32()),
                Some(reason)
            );
            assert_eq!(
                PublicEdgeReason::from_close_code_name(code.as_str()),
                Some(reason)
            );
        }
    }

    #[test]
    fn unknown_close_code_is_not_invented() {
        assert!(diagnose_close_u32(0).is_none());
        assert!(diagnose_close_u32(0x4157_00FF).is_none());
        assert!(diagnose_close_name("udp_unreachable").is_none());
        assert!(diagnose_close_name("custom_dialect").is_none());
    }

    #[test]
    fn protocol_mismatch_suggests_reload() {
        let reason = PublicEdgeReason::from_close_code(WtCloseCode::ProtocolMismatch);
        assert!(reason.reload_suggested());
        assert!(reason.user_message().contains("Reload"));
        for code in WtCloseCode::ALL {
            if code != WtCloseCode::ProtocolMismatch {
                assert!(!PublicEdgeReason::from_close_code(code).reload_suggested());
            }
        }
    }

    #[test]
    fn udp_unreachable_is_client_local_not_close_code() {
        let reason = diagnose_udp_unreachable();
        assert_eq!(reason.as_str(), "udp_unreachable");
        assert!(!reason.is_protocol_close_code());
        assert!(reason.close_code().is_none());
        assert!(reason.user_message().contains("UDP/443"));
        assert!(reason.user_message().contains("Web join is unavailable"));
        assert!(!reason.reload_suggested());
    }

    #[test]
    fn ticket_reject_uses_auth_failed_not_new_code() {
        let reason = PublicEdgeReason::from_close_code(WtCloseCode::AuthFailed);
        assert_eq!(reason.as_str(), "auth_failed");
        assert!(reason.user_message().contains("ticket"));
    }
}
