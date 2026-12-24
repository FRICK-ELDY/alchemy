//! Dash Facet catalog (x000f + x0018 Home).
//!
//! Guarantees: `DashRoot` is personal / not on Room `frame`; Exit Facet is pinned;
//! official default Facet set is code-defined.
//! Non-guarantees: user rearrange, Vault layout persist, `WorldRoot`, Grab edit.
//!
//! UI runtime (Canvas / Button hit + color) is shared in spirit with a future World UI,
//! but ownership stays on `DashRoot` here — never publish dash entities on the room.

use super::layout::WidgetId;

/// Personal dash container. Never published on Room `/frame`.
#[derive(Debug, Clone, Copy)]
pub struct DashRoot;

impl DashRoot {
    /// Official default Facet set shipped with the client (this Slice: code-defined).
    #[allow(dead_code)] // P2-2: テスト専用 — bottom strip is Home/Inventory/Room/Exit (Settings = top gear)
    pub fn official_facets() -> &'static [FacetId] {
        OFFICIAL_DEFAULT_FACETS
    }

    pub fn is_pinned(id: FacetId) -> bool {
        id.pinned()
    }
}

/// Facet = panel unit on the dash (Resonite-like).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FacetId {
    /// Top chrome (mic stubs, sync, close session affordances).
    Chrome,
    /// Home tab: login / register / logout (x0018).
    Home,
    /// Settings tab body + turn toggle.
    Settings,
    /// Inventory take-out (x006d).
    Inventory,
    /// In-room Room tab (x00b6).
    Room,
    /// Worlds catalog (x007c).
    Worlds,
    /// Exit tab body + exit actions. **Pinned** — cannot be removed.
    Exit,
}

impl FacetId {
    pub fn pinned(self) -> bool {
        matches!(self, Self::Exit)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Home => "Home",
            Self::Settings => "Settings",
            Self::Inventory => "Inventory",
            Self::Room => "Room",
            Self::Worlds => "Worlds",
            Self::Exit => "Exit",
        }
    }
}

/// Code-defined official defaults (reorder / user Facets are later Slices).
#[allow(dead_code)] // P2-2: テスト専用 — bottom strip is Home/Inventory/Room/Exit (Settings = top gear)
pub const OFFICIAL_DEFAULT_FACETS: &[FacetId] = &[
    FacetId::Chrome,
    FacetId::Home,
    // Worlds Facet widgets remain for enter overlay / catalog; no bottom tab.
    FacetId::Worlds,
    FacetId::Inventory,
    FacetId::Room,
    FacetId::Settings,
    FacetId::Exit,
];

/// Map a hit target to its owning Facet (layout vocabulary → Facet vocabulary).
pub fn facet_of(widget: WidgetId) -> FacetId {
    match widget {
        WidgetId::TabExit
        | WidgetId::CloseSession
        | WidgetId::ExitClientOnly
        | WidgetId::ExitClientAndHost => FacetId::Exit,
        WidgetId::TabSettings
        | WidgetId::TurnModeToggle
        | WidgetId::HotswitchAutoToggle
        | WidgetId::ServerOperatorToggle
        | WidgetId::SettingsConnSwitchFrick
        | WidgetId::SettingsConnRecent0
        | WidgetId::SettingsConnRecent1
        | WidgetId::SettingsConnRecent2
        | WidgetId::SettingsConnRecent3
        | WidgetId::SettingsConnApply
        | WidgetId::SettingsConnHost
        | WidgetId::SettingsConnAdvanced
        | WidgetId::SettingsConnAuth
        | WidgetId::SettingsConnWorld
        | WidgetId::SettingsConnAssets
        | WidgetId::SettingsConnRelay
        | WidgetId::LaserShowInDesktopToggle
        | WidgetId::LaserResetDefaults
        | WidgetId::LaserSmoothDec
        | WidgetId::LaserSmoothInc
        | WidgetId::LaserModStartDec
        | WidgetId::LaserModStartInc
        | WidgetId::LaserModEndDec
        | WidgetId::LaserModEndInc
        | WidgetId::LaserModExpDec
        | WidgetId::LaserModExpInc
        | WidgetId::LaserModMulDec
        | WidgetId::LaserModMulInc
        | WidgetId::LaserStickDec
        | WidgetId::LaserStickInc
        | WidgetId::LaserPrimaryMinDec
        | WidgetId::LaserPrimaryMinInc
        | WidgetId::SettingsCatLocomotion
        | WidgetId::SettingsCatInterface
        | WidgetId::SettingsCatLaser
        | WidgetId::SettingsCatVoice
        | WidgetId::SettingsCatConnection
        | WidgetId::SettingsCatServerOperator
        | WidgetId::SettingsCatSafety
        | WidgetId::SettingsCatDebug
        | WidgetId::SettingsDesktopHudHelpToggle
        | WidgetId::SettingsReducedMotionToggle
        | WidgetId::SettingsLightweightDisplayToggle
        | WidgetId::SettingsShowFpsHudToggle
        | WidgetId::GatewayPrefsOpen
        | WidgetId::GatewayPrefsReducedMotion
        | WidgetId::GatewayPrefsLightweightDisplay
        | WidgetId::GatewayPrefsClose
        | WidgetId::GatewayPrefsBackdrop
        | WidgetId::GatewayPrefsPanel
        | WidgetId::SettingsScrollTrack
        | WidgetId::SettingsScrollThumb
        | WidgetId::SettingsBack
        | WidgetId::SettingsTalkModeToggle
        | WidgetId::SettingsMicTestToggle
        | WidgetId::SettingsInputDefault
        | WidgetId::SettingsOutputDefault
        | WidgetId::SettingsInputDevice0
        | WidgetId::SettingsInputDevice1
        | WidgetId::SettingsInputDevice2
        | WidgetId::SettingsInputDevice3
        | WidgetId::SettingsInputDevice4
        | WidgetId::SettingsInputDevice5
        | WidgetId::SettingsInputDevice6
        | WidgetId::SettingsInputDevice7
        | WidgetId::SettingsOutputDevice0
        | WidgetId::SettingsOutputDevice1
        | WidgetId::SettingsOutputDevice2
        | WidgetId::SettingsOutputDevice3
        | WidgetId::SettingsOutputDevice4
        | WidgetId::SettingsOutputDevice5
        | WidgetId::SettingsOutputDevice6
        | WidgetId::SettingsOutputDevice7
        | WidgetId::SettingsReportOpen
        | WidgetId::SettingsRoomId
        | WidgetId::SettingsJoinRoom
        | WidgetId::SettingsStartSession
        | WidgetId::SettingsPlaceholder => FacetId::Settings,
        WidgetId::TabInventory
        | WidgetId::InventoryRefresh
        | WidgetId::InventoryTakeOut
        | WidgetId::InventoryPutBack
        | WidgetId::InventoryDespawn
        | WidgetId::InventoryVcsPromote
        | WidgetId::InventoryVcsBranchField
        | WidgetId::InventoryVcsMessageField
        | WidgetId::InventoryVcsCommit
        | WidgetId::InventoryVcsPush
        | WidgetId::InventoryRow0
        | WidgetId::InventoryRow1
        | WidgetId::InventoryRow2
        | WidgetId::InventoryRow3
        | WidgetId::InventoryRow4
        | WidgetId::InventoryRow5
        | WidgetId::InventoryRow6
        | WidgetId::InventoryRow7
        | WidgetId::SceneMeshRow0
        | WidgetId::SceneMeshRow1
        | WidgetId::SceneMeshRow2
        | WidgetId::SceneMeshRow3 => FacetId::Inventory,
        WidgetId::TabRoom
        | WidgetId::RoomSubSettings
        | WidgetId::RoomSubUsers
        | WidgetId::RoomSubPermissions
        | WidgetId::RoomSaveChanges
        | WidgetId::RoomKickSubField
        | WidgetId::RoomKickSubmit
        | WidgetId::RoomSubVoice => FacetId::Room,
        #[cfg(feature = "ai-experimental")]
        WidgetId::RoomSubAi
        | WidgetId::RoomAiToggleConsent
        | WidgetId::RoomAiPreview
        | WidgetId::RoomAiConfirmSend
        | WidgetId::RoomAiSetBoxRowAnchor
        | WidgetId::RoomAiPreviewBoxRow
        | WidgetId::RoomAiApproveBoxRow
        | WidgetId::RoomAiDiscardBoxRow => FacetId::Room,
        WidgetId::VoiceMicToggle
        | WidgetId::VoiceShieldToggle
        | WidgetId::VoiceSafeModeToggle
        | WidgetId::VoiceVolumeDec
        | WidgetId::VoiceVolumeInc
        | WidgetId::VoicePeerVolumeDec
        | WidgetId::VoicePeerVolumeInc
        | WidgetId::VoicePeerRow0
        | WidgetId::VoicePeerRow1
        | WidgetId::VoicePeerRow2
        | WidgetId::VoicePeerRow3
        | WidgetId::VoicePeerRow4
        | WidgetId::VoicePeerRow5
        | WidgetId::VoiceMuteSelected
        | WidgetId::VoiceBlockSelected
        | WidgetId::VoiceReportOpen
        | WidgetId::ReportReason0
        | WidgetId::ReportReason1
        | WidgetId::ReportReason2
        | WidgetId::ReportReason3
        | WidgetId::ReportToggleTarget
        | WidgetId::ReportToggleOwn
        | WidgetId::ReportReview
        | WidgetId::ReportBack
        | WidgetId::ReportSend
        | WidgetId::ReportClose
        | WidgetId::ReportKeepLeave
        | WidgetId::ReportDiscardDraft
        | WidgetId::ReportPick0
        | WidgetId::ReportPick1
        | WidgetId::ReportPick2
        | WidgetId::ReportPick3
        | WidgetId::ReportPick4
        | WidgetId::ReportPick5
        | WidgetId::ReportPagePrev
        | WidgetId::ReportPageNext
        | WidgetId::WorldsLeave
        | WidgetId::WorldsRejoin
        | WidgetId::WorldsHostRescue
        | WidgetId::WorldsTakeover => FacetId::Room,
        WidgetId::TabWorlds
        | WidgetId::WorldsRefresh
        | WidgetId::WorldsFilterAll
        | WidgetId::WorldsFilterMine
        | WidgetId::WorldsCreate
        | WidgetId::WorldsJoinGuest
        | WidgetId::WorldsHostRoom
        | WidgetId::SessionEnterBlocker
        | WidgetId::SessionEnterCancel
        | WidgetId::WorldsRow0
        | WidgetId::WorldsRow1
        | WidgetId::WorldsRow2
        | WidgetId::WorldsRow3
        | WidgetId::WorldsRow4
        | WidgetId::WorldsRow5
        | WidgetId::WorldsRow6
        | WidgetId::WorldsRow7 => FacetId::Worlds,
        WidgetId::TabHome
        | WidgetId::HomeFieldIdentifier
        | WidgetId::HomeFieldPassword
        | WidgetId::HomeFieldPasswordConfirm
        | WidgetId::HomeFieldUsername
        | WidgetId::HomeFieldEmail
        | WidgetId::HomeFieldBirthday
        | WidgetId::HomeRememberMe
        | WidgetId::HomeTosAgreed
        | WidgetId::HomeModeLogin
        | WidgetId::HomeModeRegister
        | WidgetId::HomeSubmit
        | WidgetId::HomeLogout
        | WidgetId::ChromeLoginRegister
        | WidgetId::ChromeLogout
        | WidgetId::HomeOpenWorlds
        | WidgetId::HomeNewWorld
        | WidgetId::HomeJoinRoom
        | WidgetId::HomeCreateBack
        | WidgetId::HomeCreateName
        | WidgetId::HomeTemplateGrid
        | WidgetId::HomeAccessPrivate
        | WidgetId::HomeAccessLan
        | WidgetId::HomeAccessFriends
        | WidgetId::HomeAccessFriendsPlus
        | WidgetId::HomeAccessFollowers
        | WidgetId::HomeAccessFollowersPlus
        | WidgetId::HomeAccessPublic
        | WidgetId::HomeRatingAllAges
        | WidgetId::HomeRatingAdultSocial
        | WidgetId::HomeRatingNsfw
        | WidgetId::HomeStartSession
        | WidgetId::WelcomeStart
        | WidgetId::WelcomeOtherServer
        | WidgetId::OperatorOfficial
        | WidgetId::OperatorFederation
        | WidgetId::Step1LocaleToggle
        | WidgetId::OperatorCustomToggle
        | WidgetId::OperatorCustom
        | WidgetId::OperatorCustomHost
        | WidgetId::OperatorCustomAdvanced
        | WidgetId::Step1ScrollTrack
        | WidgetId::Step1ScrollThumb
        | WidgetId::AuthScrollTrack
        | WidgetId::AuthScrollThumb
        | WidgetId::OperatorCustomAuth
        | WidgetId::OperatorCustomWorld
        | WidgetId::OperatorCustomAssets
        | WidgetId::OperatorCustomRelay
        | WidgetId::OperatorRecentConnect0
        | WidgetId::OperatorRecentConnect1
        | WidgetId::OperatorRecentConnect2
        | WidgetId::OperatorRecentConnect3
        | WidgetId::OperatorRecentConnect4
        | WidgetId::OperatorRecentConnect5
        | WidgetId::OperatorRecentConnect6
        | WidgetId::OperatorRecentConnect7
        | WidgetId::OperatorRecentDelete0
        | WidgetId::OperatorRecentDelete1
        | WidgetId::OperatorRecentDelete2
        | WidgetId::OperatorRecentDelete3
        | WidgetId::OperatorRecentDelete4
        | WidgetId::OperatorRecentDelete5
        | WidgetId::OperatorRecentDelete6
        | WidgetId::OperatorRecentDelete7
        | WidgetId::Step1Next
        | WidgetId::Step1Back
        | WidgetId::FederationStubBack
        | WidgetId::Step2Back
        | WidgetId::MainTabParticipation
        | WidgetId::MainTabOrganizing
        | WidgetId::MainHubRefresh
        | WidgetId::MainHubRetry
        | WidgetId::MainHubTryGarden
        | WidgetId::MainHubSignInAgain
        | WidgetId::MainHubResumeRoom
        | WidgetId::MainHubJoin
        | WidgetId::MainHubCreateWorld
        | WidgetId::MainHubHostWorld
        | WidgetId::OrganizingScrollTrack
        | WidgetId::OrganizingScrollThumb
        | WidgetId::MainPublicRow0
        | WidgetId::MainPublicRow1
        | WidgetId::MainPublicRow2
        | WidgetId::MainPublicRow3
        | WidgetId::MainPublicRow4
        | WidgetId::MainPublicRow5
        | WidgetId::MainPublicRow6
        | WidgetId::MainPublicRow7
        | WidgetId::MainMyWorldRow0
        | WidgetId::MainMyWorldRow1
        | WidgetId::MainMyWorldRow2
        | WidgetId::MainMyWorldRow3
        | WidgetId::MainMyWorldRow4
        | WidgetId::MainMyWorldRow5
        | WidgetId::MainMyWorldRow6
        | WidgetId::MainMyWorldRow7
        | WidgetId::TosReconsentAgree
        | WidgetId::TosReconsentClose
        | WidgetId::PageScrollTrack
        | WidgetId::PageScrollThumb
        | WidgetId::OperatorMismatchReset
        | WidgetId::MainHubFedRow0
        | WidgetId::MainHubFedRow1
        | WidgetId::MainHubFedRow2
        | WidgetId::MainHubFedRow3
        | WidgetId::FederationVisitConfirm
        | WidgetId::FederationVisitCancel
        | WidgetId::FederationVisitBlocker
        | WidgetId::ConnectionStatusRetry => FacetId::Home,
        WidgetId::Mic
        | WidgetId::MicOff
        | WidgetId::MicModeOpen
        | WidgetId::MicModeMute
        | WidgetId::MicModeNormal
        | WidgetId::MicModeStub
        | WidgetId::MicModeMenuDismiss
        | WidgetId::Volume
        | WidgetId::Hearing
        | WidgetId::SyncBadge => FacetId::Chrome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_facet_is_pinned() {
        assert!(FacetId::Exit.pinned());
        assert!(DashRoot::is_pinned(FacetId::Exit));
        assert!(!FacetId::Settings.pinned());
        assert!(!FacetId::Home.pinned());
        assert!(!FacetId::Chrome.pinned());
    }

    #[test]
    fn official_set_contains_home_and_pinned_exit() {
        let set = DashRoot::official_facets();
        assert!(set.contains(&FacetId::Home));
        assert!(set.contains(&FacetId::Room));
        assert!(set.contains(&FacetId::Exit));
        assert!(set.iter().any(|f| f.pinned()));
    }

    #[test]
    fn room_widgets_map_to_room_facet() {
        assert_eq!(facet_of(WidgetId::TabRoom), FacetId::Room);
        assert_eq!(facet_of(WidgetId::RoomSubSettings), FacetId::Room);
        assert_eq!(facet_of(WidgetId::WorldsLeave), FacetId::Room);
        assert_eq!(FacetId::Room.label(), "Room");
    }

    #[test]
    fn home_widgets_map_to_home_facet() {
        assert_eq!(facet_of(WidgetId::TabHome), FacetId::Home);
        assert_eq!(facet_of(WidgetId::HomeSubmit), FacetId::Home);
        assert_eq!(facet_of(WidgetId::HomeLogout), FacetId::Home);
        assert_eq!(facet_of(WidgetId::ChromeLoginRegister), FacetId::Home);
        assert_eq!(facet_of(WidgetId::ChromeLogout), FacetId::Home);
    }
}
