//! Fail-closed 3-party permission, self-only test room, and subject provenance gates (s-998).
//!
//! # Guarantees
//! - Every required gate (operator permission, world owner permission, user consent,
//!   self-only private test room, and self-created test box provenance) must explicitly
//!   match the trusted session context; unset, denied, unverifiable, or mismatched values
//!   always fail closed.
//! - Structurally excludes participant count, entity names, and model outputs from all
//!   authorization inputs.
//!
//! # Non-guarantees
//! - Multi-user consent aggregation or server-side ACL enforcement.

/// Trusted operator-level permission for local experimental AI assistance.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum OperatorAiPermission {
    /// Explicitly enabled by trusted configuration bound to `operator_id`.
    Allowed { operator_id: String },
    /// Explicitly denied by operator configuration.
    Denied,
    /// Not configured (fail-closed).
    #[default]
    Unset,
    /// Could not be verified from trusted configuration (fail-closed).
    Unverifiable,
}

/// Trusted world-owner permission for local experimental AI assistance in a specific room.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum OwnerAiPermission {
    /// Explicitly enabled by trusted configuration bound to `(operator_id, world_url, room_id, owner_sub)`.
    Allowed {
        operator_id: String,
        world_url: String,
        room_id: String,
        owner_sub: String,
    },
    /// Explicitly denied by world owner.
    Denied,
    /// Not configured (fail-closed).
    #[default]
    Unset,
    /// Could not be verified from trusted configuration (fail-closed).
    Unverifiable,
}

/// Explicit per-session consent from the local user (default off).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UserAiConsent {
    /// Default off before explicit opt-in.
    #[default]
    NotGranted,
    /// User explicitly enabled AI assistance at `consent_epoch`.
    Granted { consent_epoch: u64 },
    /// User explicitly turned off / revoked AI assistance.
    Revoked,
}

impl UserAiConsent {
    /// Returns true only when the user has explicitly granted consent.
    #[inline]
    pub const fn is_granted(self) -> bool {
        matches!(self, Self::Granted { .. })
    }
}

/// Room exclusivity policy derived from trusted room settings (never from participant count).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum RoomExclusivity {
    /// Dedicated private test room that only `owner_sub` can enter.
    SelfOnlyPrivate {
        world_url: String,
        room_id: String,
        owner_sub: String,
        /// Trusted setting confirming this room is an isolated single-user test room
        /// with no invitees or other access grants.
        trusted_test_room: bool,
    },
    /// Any room where other users may enter (public / friends / invite / shared).
    Shared,
    /// Exclusivity cannot be confirmed from trusted settings (fail-closed).
    #[default]
    Unverifiable,
}

/// Trusted provenance of the selected subject entity (never derived from entity name or model hints).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum SubjectProvenance {
    /// Test box created by `creator_sub` within this dedicated test environment.
    SelfCreatedTestBox { creator_sub: String },
    /// Created by another user.
    OtherCreator,
    /// Imported external asset or non-self prefab.
    ImportedAsset,
    /// Provenance could not be verified (fail-closed).
    #[default]
    Unknown,
}

/// Trusted session identity and room state used to bind permissions.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TrustedSessionContext {
    /// Confirmed operator identifier (`None` when unconfirmed).
    pub operator_id: Option<String>,
    /// Normalized world server URL bound to the active room.
    pub world_url: Option<String>,
    /// Active room identifier.
    pub room_id: Option<String>,
    /// Authenticated member `sub`.
    pub member_sub: Option<String>,
    /// True only while actively inside a joined room (false in MainHub / boot / leave).
    pub in_room: bool,
    /// True while the local Gateway Garden is active.
    pub in_garden: bool,
}

/// Fail-closed denial reasons for AI eligibility evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiEligibilityDenyReason {
    InGarden,
    NotInRoom,
    SessionContextIncomplete,
    OperatorPermissionDenied,
    OperatorPermissionUnset,
    OperatorPermissionUnverifiable,
    OperatorContextMismatch,
    OwnerPermissionDenied,
    OwnerPermissionUnset,
    OwnerPermissionUnverifiable,
    OwnerContextMismatch,
    RoomNotSelfOnly,
    RoomExclusivityUnverifiable,
    RoomOwnerMismatch,
    UserConsentMissing,
    SubjectNotSelected,
    SubjectProvenanceUnknown,
    SubjectProvenanceNotSelf,
}

impl AiEligibilityDenyReason {
    /// Short human-readable diagnostic label (contains no IDs or secrets).
    pub const fn summary_label(self) -> &'static str {
        match self {
            Self::InGarden => "Disabled in Gateway Garden",
            Self::NotInRoom => "Disabled outside a room",
            Self::SessionContextIncomplete => "Trusted session identity not confirmed",
            Self::OperatorPermissionDenied => "Operator disabled AI assistance",
            Self::OperatorPermissionUnset => "Operator AI permission is unset",
            Self::OperatorPermissionUnverifiable => "Operator AI permission cannot be verified",
            Self::OperatorContextMismatch => "Operator permission does not match active operator",
            Self::OwnerPermissionDenied => "World owner disabled AI assistance",
            Self::OwnerPermissionUnset => "World owner AI permission is unset",
            Self::OwnerPermissionUnverifiable => "World owner AI permission cannot be verified",
            Self::OwnerContextMismatch => "World owner permission does not match active room",
            Self::RoomNotSelfOnly => "Room is not a dedicated self-only test room",
            Self::RoomExclusivityUnverifiable => "Room exclusivity cannot be verified",
            Self::RoomOwnerMismatch => "Active member is not the sole owner of this room",
            Self::UserConsentMissing => "User AI consent is off",
            Self::SubjectNotSelected => "No box is selected",
            Self::SubjectProvenanceUnknown => "Selected object provenance is unknown",
            Self::SubjectProvenanceNotSelf => "Selected object is not a self-created test box",
        }
    }
}

fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

/// Evaluates whether AI integration can be active in the current session (without requiring a subject).
///
/// Checks: not in garden, in room, complete trusted session context, operator permission,
/// world owner permission, self-only private test room exclusivity, and (when `require_user_consent`
/// is true) explicit user consent.
pub fn evaluate_session_eligibility(
    ctx: &TrustedSessionContext,
    operator_perm: &OperatorAiPermission,
    owner_perm: &OwnerAiPermission,
    room_exclusivity: &RoomExclusivity,
    user_consent: UserAiConsent,
    require_user_consent: bool,
) -> Result<(), AiEligibilityDenyReason> {
    if ctx.in_garden {
        return Err(AiEligibilityDenyReason::InGarden);
    }
    if !ctx.in_room {
        return Err(AiEligibilityDenyReason::NotInRoom);
    }

    let (Some(op_id), Some(world_url), Some(room_id), Some(member_sub)) = (
        non_empty_trimmed(ctx.operator_id.as_deref()),
        non_empty_trimmed(ctx.world_url.as_deref()),
        non_empty_trimmed(ctx.room_id.as_deref()),
        non_empty_trimmed(ctx.member_sub.as_deref()),
    ) else {
        return Err(AiEligibilityDenyReason::SessionContextIncomplete);
    };

    match operator_perm {
        OperatorAiPermission::Allowed { operator_id } => {
            if operator_id.trim() != op_id {
                return Err(AiEligibilityDenyReason::OperatorContextMismatch);
            }
        }
        OperatorAiPermission::Denied => {
            return Err(AiEligibilityDenyReason::OperatorPermissionDenied);
        }
        OperatorAiPermission::Unset => {
            return Err(AiEligibilityDenyReason::OperatorPermissionUnset);
        }
        OperatorAiPermission::Unverifiable => {
            return Err(AiEligibilityDenyReason::OperatorPermissionUnverifiable);
        }
    }

    match owner_perm {
        OwnerAiPermission::Allowed {
            operator_id,
            world_url: perm_world_url,
            room_id: perm_room_id,
            owner_sub,
        } => {
            if operator_id.trim() != op_id
                || perm_world_url.trim() != world_url
                || perm_room_id.trim() != room_id
                || owner_sub.trim() != member_sub
            {
                return Err(AiEligibilityDenyReason::OwnerContextMismatch);
            }
        }
        OwnerAiPermission::Denied => {
            return Err(AiEligibilityDenyReason::OwnerPermissionDenied);
        }
        OwnerAiPermission::Unset => {
            return Err(AiEligibilityDenyReason::OwnerPermissionUnset);
        }
        OwnerAiPermission::Unverifiable => {
            return Err(AiEligibilityDenyReason::OwnerPermissionUnverifiable);
        }
    }

    match room_exclusivity {
        RoomExclusivity::SelfOnlyPrivate {
            world_url: excl_world_url,
            room_id: excl_room_id,
            owner_sub,
            trusted_test_room,
        } => {
            if !*trusted_test_room {
                return Err(AiEligibilityDenyReason::RoomNotSelfOnly);
            }
            if excl_world_url.trim() != world_url || excl_room_id.trim() != room_id {
                return Err(AiEligibilityDenyReason::RoomNotSelfOnly);
            }
            if owner_sub.trim() != member_sub {
                return Err(AiEligibilityDenyReason::RoomOwnerMismatch);
            }
        }
        RoomExclusivity::Shared => {
            return Err(AiEligibilityDenyReason::RoomNotSelfOnly);
        }
        RoomExclusivity::Unverifiable => {
            return Err(AiEligibilityDenyReason::RoomExclusivityUnverifiable);
        }
    }

    if require_user_consent && !user_consent.is_granted() {
        return Err(AiEligibilityDenyReason::UserConsentMissing);
    }

    Ok(())
}

/// Evaluates whether the selected subject's provenance permits observation and transmission.
pub fn evaluate_subject_eligibility(
    ctx: &TrustedSessionContext,
    provenance: &SubjectProvenance,
) -> Result<(), AiEligibilityDenyReason> {
    let Some(member_sub) = non_empty_trimmed(ctx.member_sub.as_deref()) else {
        return Err(AiEligibilityDenyReason::SessionContextIncomplete);
    };
    match provenance {
        SubjectProvenance::SelfCreatedTestBox { creator_sub } => {
            if creator_sub.trim() == member_sub {
                Ok(())
            } else {
                Err(AiEligibilityDenyReason::SubjectProvenanceNotSelf)
            }
        }
        SubjectProvenance::OtherCreator | SubjectProvenance::ImportedAsset => {
            Err(AiEligibilityDenyReason::SubjectProvenanceNotSelf)
        }
        SubjectProvenance::Unknown => Err(AiEligibilityDenyReason::SubjectProvenanceUnknown),
    }
}
