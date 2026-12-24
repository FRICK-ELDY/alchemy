//! Dash navigation shells, tabs, categories, field enums, and widget mapping helpers.

use super::super::super::layout::WidgetId;
use crate::prefs::access_level::AccessLevel;
use crate::prefs::content_rating::ContentRating;
use crate::spatial_lens::LaserFloatParam;

/// Full-screen onboarding / hub phases (before or instead of classic Dash tabs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingShell {
    Step1Operator,
    Step1FederationStub,
    Step2Auth,
    MainHub,
    /// Classic Home / Settings / Exit after Host a room / Settings.
    Dash,
}

impl OnboardingShell {
    /// Bottom tab strip visible (x0139: also during Step1 / Sign in).
    #[inline]
    pub const fn shows_bottom_tabs(self) -> bool {
        matches!(
            self,
            Self::Step1Operator
                | Self::Step1FederationStub
                | Self::Step2Auth
                | Self::MainHub
                | Self::Dash
        )
    }

    /// Mock nav strip is visual-only (muted, no hit) during Server / Sign in (x0139/x0141).
    #[inline]
    pub const fn locks_nav_tabs(self) -> bool {
        matches!(
            self,
            Self::Step1Operator | Self::Step1FederationStub | Self::Step2Auth
        )
    }

    /// Floating inset + rounded top/bottom chrome + center board (x0142).
    /// Same set as [`Self::shows_bottom_tabs`] (Server → Sign in → MainHub / Dash).
    #[inline]
    pub const fn float_chrome_bars(self) -> bool {
        self.shows_bottom_tabs()
    }
}

/// MainHub intent tabs: join sessions vs create/host worlds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MainHubTab {
    #[default]
    Participation,
    Organizing,
}

/// Session display-name cap (input + status; keep in sync with desktop join status).
pub const SESSION_NAME_MAX: usize = 48;
/// Fallback world name when `home_session_name` is left blank (#362).
pub const DEFAULT_SESSION_NAME: &str = "FRICK World";

/// New `room_id` for Create -> Start (16 lowercase hex, same shape as world-server
/// `Rooms.random_room_id/0`). Charset `[A-Za-z0-9_-]+`, max 64 bytes.
///
/// Not CSPRNG: time+seq mix is enough to avoid accidental reuse across Create opens;
/// collision/prediction risk is negligible for local room ids (no secrecy).
pub fn fresh_create_room_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // Mix time + a process-local counter so rapid Create opens do not collide.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mixed = nanos
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(u128::from(seq) << 48);
    format!("{:016x}", mixed as u64)
}
/// Login / register field cap (identifier, password, email, ...).
pub(super) const HOME_ACCOUNT_FIELD_MAX: usize = 64;
/// Step1 Advanced endpoint URL / zenoh connect cap (x0127).
pub(super) const CUSTOM_ENDPOINT_FIELD_MAX: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashTab {
    /// Account shell (login / register / logout).
    Home,
    /// Pinned Exit Facet body.
    Exit,
    /// Official Settings Facet body.
    Settings,
    /// Inventory take-out (x006d).
    Inventory,
    /// In-room Room tab (x00b6).
    Room,
    /// Legacy / Join waiting shell carrier (no bottom tab; catalog is MainHub).
    Worlds,
}

/// Room tab sub-menus (Resonite Session-like; x00b6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RoomSubTab {
    #[default]
    Settings,
    Users,
    Permissions,
    /// Microphone, output volume, personal space, per-peer mute / block (x0152).
    Voice,
    /// Optional Profile local Mock AI consent & preview (s-998; omitted from standard builds).
    #[cfg(feature = "ai-experimental")]
    Ai,
}

/// Settings left-pane category (local per surface; not mirrored Desktop↔XR).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Locomotion,
    Interface,
    Laser,
    Voice,
    Connection,
    ServerOperator,
    Safety,
    Debug,
}

impl SettingsCategory {
    pub const ALL: [Self; 8] = [
        Self::Locomotion,
        Self::Interface,
        Self::Laser,
        Self::Voice,
        Self::Connection,
        Self::ServerOperator,
        Self::Safety,
        Self::Debug,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Locomotion => "Locomotion",
            Self::Interface => "Interface",
            Self::Laser => "Laser",
            Self::Voice => "Voice",
            Self::Connection => "Connection",
            Self::ServerOperator => "Server Operator",
            Self::Safety => "Safety",
            Self::Debug => "Debug",
        }
    }

    pub const fn widget_id(self) -> WidgetId {
        match self {
            Self::Locomotion => WidgetId::SettingsCatLocomotion,
            Self::Interface => WidgetId::SettingsCatInterface,
            Self::Laser => WidgetId::SettingsCatLaser,
            Self::Voice => WidgetId::SettingsCatVoice,
            Self::Connection => WidgetId::SettingsCatConnection,
            Self::ServerOperator => WidgetId::SettingsCatServerOperator,
            Self::Safety => WidgetId::SettingsCatSafety,
            Self::Debug => WidgetId::SettingsCatDebug,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeMode {
    Login,
    Register,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeField {
    Identifier,
    Password,
    /// Register-only re-entry of Password (#503). Secret like Password.
    PasswordConfirm,
    Username,
    Email,
    Birthday,
    /// Create-world session display name (x0037).
    SessionName,
    /// Settings advanced: fixed `ROOM_ID` for debug Join/Start (x007c Phase 4).
    RoomId,
    /// Room → Users: kick target sub (x0105).
    KickSub,
    /// Inventory → Spatial VCS branch name (s-1105).
    VcsBranch,
    /// Inventory → Spatial VCS commit message (s-1105).
    VcsMessage,
}

impl HomeField {
    /// Secret fields never route through OS IME / SendInput (P0-1).
    pub const fn is_secret(self) -> bool {
        matches!(self, Self::Password | Self::PasswordConfirm)
    }
}

/// Step1 Advanced endpoint field focus (x0127).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomEndpointField {
    Auth,
    World,
    Assets,
    Relay,
}

impl CustomEndpointField {
    pub const fn widget_id(self) -> WidgetId {
        match self {
            Self::Auth => WidgetId::OperatorCustomAuth,
            Self::World => WidgetId::OperatorCustomWorld,
            Self::Assets => WidgetId::OperatorCustomAssets,
            Self::Relay => WidgetId::OperatorCustomRelay,
        }
    }

    /// Settings Connection profile Advanced fields (x0129; same model as Step1).
    pub const fn settings_widget_id(self) -> WidgetId {
        match self {
            Self::Auth => WidgetId::SettingsConnAuth,
            Self::World => WidgetId::SettingsConnWorld,
            Self::Assets => WidgetId::SettingsConnAssets,
            Self::Relay => WidgetId::SettingsConnRelay,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auth => "Auth",
            Self::World => "World",
            Self::Assets => "Assets",
            Self::Relay => "Relay",
        }
    }
}

/// Map Settings Laser ± WidgetIds to `(param, direction)`.
pub fn laser_float_nudge(id: WidgetId) -> Option<(LaserFloatParam, i8)> {
    match id {
        WidgetId::LaserSmoothDec => Some((LaserFloatParam::SmoothSpeed, -1)),
        WidgetId::LaserSmoothInc => Some((LaserFloatParam::SmoothSpeed, 1)),
        WidgetId::LaserModStartDec => Some((LaserFloatParam::ModulateStartAngle, -1)),
        WidgetId::LaserModStartInc => Some((LaserFloatParam::ModulateStartAngle, 1)),
        WidgetId::LaserModEndDec => Some((LaserFloatParam::ModulateEndAngle, -1)),
        WidgetId::LaserModEndInc => Some((LaserFloatParam::ModulateEndAngle, 1)),
        WidgetId::LaserModExpDec => Some((LaserFloatParam::ModulateExponent, -1)),
        WidgetId::LaserModExpInc => Some((LaserFloatParam::ModulateExponent, 1)),
        WidgetId::LaserModMulDec => Some((LaserFloatParam::ModulateSpeedMultiplier, -1)),
        WidgetId::LaserModMulInc => Some((LaserFloatParam::ModulateSpeedMultiplier, 1)),
        WidgetId::LaserStickDec => Some((LaserFloatParam::Stickiness, -1)),
        WidgetId::LaserStickInc => Some((LaserFloatParam::Stickiness, 1)),
        WidgetId::LaserPrimaryMinDec => Some((LaserFloatParam::ShowPrimaryMin, -1)),
        WidgetId::LaserPrimaryMinInc => Some((LaserFloatParam::ShowPrimaryMin, 1)),
        _ => None,
    }
}
pub fn access_widget(level: AccessLevel) -> WidgetId {
    match level {
        AccessLevel::Private => WidgetId::HomeAccessPrivate,
        AccessLevel::Lan => WidgetId::HomeAccessLan,
        AccessLevel::Friends => WidgetId::HomeAccessFriends,
        AccessLevel::FriendsPlus => WidgetId::HomeAccessFriendsPlus,
        AccessLevel::Followers => WidgetId::HomeAccessFollowers,
        AccessLevel::FollowersPlus => WidgetId::HomeAccessFollowersPlus,
        AccessLevel::Public => WidgetId::HomeAccessPublic,
    }
}

pub fn access_level_from_widget(id: WidgetId) -> Option<AccessLevel> {
    AccessLevel::ALL
        .into_iter()
        .find(|level| access_widget(*level) == id)
}

/// x0148: Home create-panel widget for each room `content_rating` band.
pub fn rating_widget(rating: ContentRating) -> WidgetId {
    match rating {
        ContentRating::AllAges => WidgetId::HomeRatingAllAges,
        ContentRating::AdultSocial => WidgetId::HomeRatingAdultSocial,
        ContentRating::Nsfw => WidgetId::HomeRatingNsfw,
    }
}

pub fn rating_from_widget(id: WidgetId) -> Option<ContentRating> {
    ContentRating::ALL
        .into_iter()
        .find(|rating| rating_widget(*rating) == id)
}
