//! Stable widget identifiers for hit targets and dirty tracking.

/// Stable id for hit targets and dirty tracking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WidgetId {
    /// Top chrome: open / close the mic-mode dropdown (Mute / Normal; stubs gray).
    MicModeOpen,
    /// Mic-mode menu: select Mute.
    MicModeMute,
    /// Mic-mode menu: select Normal.
    MicModeNormal,
    /// Mic-mode menu: gray stub row (Whisper / Shout / Broadcast); keeps menu open.
    MicModeStub,
    /// Mic-mode menu: dismiss (full-canvas catcher behind the list).
    MicModeMenuDismiss,
    /// Legacy aliases kept so older hit maps compile during the chrome voice UI cutover.
    Mic,
    MicOff,
    Volume,
    /// Top chrome: Safe Mode panic toggle (shield icon · FPS left); works without Room → Voice.
    Hearing,
    /// Navigate to login/register (was top chrome; Step1 Connect is the primary path).
    /// Not painted on Home/Step2 while the auth form is already visible.
    ChromeLoginRegister,
    /// Legacy logout id (was top chrome). Prefer [`HomeLogout`]; no longer painted.
    ChromeLogout,
    SyncBadge,
    CloseSession,
    TabHome,
    TabExit,
    /// Top chrome: Settings gear (far right; icon-only).
    TabSettings,
    /// Inventory take-out / put-back (x006d / x006e).
    TabInventory,
    /// In-room Room tab (x00b6).
    TabRoom,
    /// Room sub: Settings (session shell + Save stub).
    RoomSubSettings,
    /// Room sub: Users placeholder.
    RoomSubUsers,
    /// Room sub: Permissions placeholder.
    RoomSubPermissions,
    /// Room → Session: overlay→canonical Save (x00b7).
    RoomSaveChanges,
    /// Room → Users: kick target sub field (x0105).
    RoomKickSubField,
    /// Room → Users: submit kick (x0105).
    RoomKickSubmit,
    /// Room sub: Voice / personal space (x0152).
    RoomSubVoice,
    /// Room sub: Optional Profile local Mock AI consent & preview (s-998).
    #[cfg(feature = "ai-experimental")]
    RoomSubAi,
    /// Room → AI: toggle explicit user consent ON/OFF (s-998).
    #[cfg(feature = "ai-experimental")]
    RoomAiToggleConsent,
    /// Room → AI: build pre-send confirmation snapshot for selected box (s-998).
    #[cfg(feature = "ai-experimental")]
    RoomAiPreview,
    /// Room → AI: confirm snapshot and send to local Mock (s-998).
    #[cfg(feature = "ai-experimental")]
    RoomAiConfirmSend,
    /// Room → AI: set client-local anchor point for box-row placement (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiSetBoxRowAnchor,
    /// Room → AI: prepare pre-send confirmation for red 3-box row proposal (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiPreviewBoxRow,
    /// Room → AI: explicitly approve local box-row preview and publish one `EditSpawnPrefab` (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiApproveBoxRow,
    /// Room → AI: discard local box-row preview with zero world side effects (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiDiscardBoxRow,
    /// Room → Voice: microphone mute toggle.
    VoiceMicToggle,
    /// Room → Voice: personal-space shield toggle (adult opt-out; locked for minors).
    VoiceShieldToggle,
    /// Room → Voice: Safe Mode panic toggle (x0152 Phase 3).
    VoiceSafeModeToggle,
    /// Room → Voice: output volume `-` / `+`.
    VoiceVolumeDec,
    VoiceVolumeInc,
    /// Room → Voice: selected peer volume `-` / `+`.
    VoicePeerVolumeDec,
    VoicePeerVolumeInc,
    /// Room → Voice: select a nearby peer (index into the bounded peer list).
    VoicePeerRow0,
    VoicePeerRow1,
    VoicePeerRow2,
    VoicePeerRow3,
    VoicePeerRow4,
    VoicePeerRow5,
    /// Room → Voice: mute / block the selected peer.
    VoiceMuteSelected,
    VoiceBlockSelected,
    /// Room → Voice: open the report dialog for the selected peer (picker without a selection).
    VoiceReportOpen,
    /// Settings → Voice: Toggle ↔ Hold talk mode.
    SettingsTalkModeToggle,
    /// Settings → Voice: local mic-test loopback.
    SettingsMicTestToggle,
    /// Settings → Voice: pick OS-default input / output.
    SettingsInputDefault,
    SettingsOutputDefault,
    /// Settings → Voice: input device rows (index into the snapshot).
    SettingsInputDevice0,
    SettingsInputDevice1,
    SettingsInputDevice2,
    SettingsInputDevice3,
    SettingsInputDevice4,
    SettingsInputDevice5,
    SettingsInputDevice6,
    SettingsInputDevice7,
    /// Settings → Voice: output device rows.
    SettingsOutputDevice0,
    SettingsOutputDevice1,
    SettingsOutputDevice2,
    SettingsOutputDevice3,
    SettingsOutputDevice4,
    SettingsOutputDevice5,
    SettingsOutputDevice6,
    SettingsOutputDevice7,
    /// Settings → Safety: open the report picker (recent participants).
    SettingsReportOpen,
    /// Report dialog (x0154): reason choice, attachment toggles, step buttons, picker rows.
    ReportReason0,
    ReportReason1,
    ReportReason2,
    ReportReason3,
    ReportToggleTarget,
    ReportToggleOwn,
    ReportReview,
    ReportBack,
    ReportSend,
    ReportClose,
    ReportKeepLeave,
    ReportDiscardDraft,
    ReportPick0,
    ReportPick1,
    ReportPick2,
    ReportPick3,
    ReportPick4,
    ReportPick5,
    /// Picker paging (more than one page of recent participants).
    ReportPagePrev,
    ReportPageNext,
    /// Worlds catalog (x007c).
    TabWorlds,
    InventoryRefresh,
    InventoryTakeOut,
    InventoryPutBack,
    /// Scene mesh despawn (x007b).
    InventoryDespawn,
    /// Spatial VCS promote / branch / commit message / commit / push (s-1105).
    InventoryVcsPromote,
    InventoryVcsBranchField,
    InventoryVcsMessageField,
    InventoryVcsCommit,
    InventoryVcsPush,
    InventoryRow0,
    InventoryRow1,
    InventoryRow2,
    InventoryRow3,
    InventoryRow4,
    InventoryRow5,
    InventoryRow6,
    InventoryRow7,
    SceneMeshRow0,
    SceneMeshRow1,
    SceneMeshRow2,
    SceneMeshRow3,
    ExitClientOnly,
    ExitClientAndHost,
    SettingsPlaceholder,
    /// Toggle Snap ↔ Smooth comfort turn.
    TurnModeToggle,
    /// Toggle XR↔Desktop auto hotswitch (x0053).
    HotswitchAutoToggle,
    /// Settings: enable local host / Organizing (Server Operator mode).
    ServerOperatorToggle,
    /// Settings Connection profile (x0129): switch to FRICK public.
    SettingsConnSwitchFrick,
    /// Settings Connection profile: switch Recent slots (index into `connection_profiles`).
    SettingsConnRecent0,
    SettingsConnRecent1,
    SettingsConnRecent2,
    SettingsConnRecent3,
    /// Settings Connection profile: apply easy/Advanced edit (same model as x0127).
    SettingsConnApply,
    /// Settings Connection profile: easy host / Auth URL field.
    SettingsConnHost,
    /// Settings Connection profile: Advanced toggle.
    SettingsConnAdvanced,
    /// Settings Connection profile: Advanced Auth/World/Assets/Relay fields.
    SettingsConnAuth,
    SettingsConnWorld,
    SettingsConnAssets,
    SettingsConnRelay,
    /// Settings Laser (x00ee): ShowInDesktop toggle.
    LaserShowInDesktopToggle,
    /// Settings Laser: restore `InteractionLaserConfig::default`.
    LaserResetDefaults,
    LaserSmoothDec,
    LaserSmoothInc,
    LaserModStartDec,
    LaserModStartInc,
    LaserModEndDec,
    LaserModEndInc,
    LaserModExpDec,
    LaserModExpInc,
    LaserModMulDec,
    LaserModMulInc,
    LaserStickDec,
    LaserStickInc,
    LaserPrimaryMinDec,
    LaserPrimaryMinInc,
    /// Settings left-pane category buttons.
    SettingsCatLocomotion,
    SettingsCatInterface,
    SettingsCatLaser,
    SettingsCatVoice,
    SettingsCatConnection,
    SettingsCatServerOperator,
    SettingsCatSafety,
    SettingsCatDebug,
    /// Settings Interface: toggle Desktop 3D idle controls hint HUD (#361).
    SettingsDesktopHudHelpToggle,
    /// Settings Interface: toggle reduced motion (s-987).
    SettingsReducedMotionToggle,
    /// Settings Interface: toggle lightweight display mode (s-987).
    SettingsLightweightDisplayToggle,
    /// Settings Interface: toggle diagnostic FPS HUD readout (s-987).
    SettingsShowFpsHudToggle,
    /// Pre-auth Welcome / Sign-in: open display & lightweight preferences panel (s-987).
    GatewayPrefsOpen,
    /// Pre-auth preferences panel: toggle reduced motion (s-987).
    GatewayPrefsReducedMotion,
    /// Pre-auth preferences panel: toggle lightweight display mode (s-987).
    GatewayPrefsLightweightDisplay,
    /// Pre-auth preferences panel: close and return to prior screen & focus (s-987).
    GatewayPrefsClose,
    /// Pre-auth preferences panel: full-canvas backdrop behind card (s-987).
    GatewayPrefsBackdrop,
    /// Pre-auth preferences panel: modal card body hit sink so non-button clicks never dismiss (s-987).
    GatewayPrefsPanel,
    /// Settings panel scrollbar track (overflow above bottom tabs).
    SettingsScrollTrack,
    /// Settings panel scrollbar thumb (drag to scroll).
    SettingsScrollThumb,
    /// Narrow Settings detail view: return to category list (s-979).
    SettingsBack,
    /// Shared page-body scrollbar track for Room / Inventory / Home / Report / ToS (s-979).
    PageScrollTrack,
    /// Shared page-body scrollbar thumb for Room / Inventory / Home / Report / ToS (s-979).
    PageScrollThumb,
    /// MainHub Organizing panel scrollbar track (overflow above bottom tabs).
    OrganizingScrollTrack,
    /// MainHub Organizing panel scrollbar thumb (drag to scroll).
    OrganizingScrollThumb,
    /// Home / account shell (x0018).
    HomeFieldIdentifier,
    HomeFieldPassword,
    /// Register-only confirm password (#503).
    HomeFieldPasswordConfirm,
    HomeFieldUsername,
    HomeFieldEmail,
    HomeFieldBirthday,
    HomeRememberMe,
    HomeTosAgreed,
    HomeModeLogin,
    HomeModeRegister,
    HomeSubmit,
    HomeLogout,
    /// Logged-in hub (x0037 / x007c Phase 4): open Worlds catalog.
    HomeOpenWorlds,
    /// Logged-in hub / Worlds: open create-world panel.
    HomeNewWorld,
    HomeJoinRoom,
    /// Create-world panel (placeholder UI).
    HomeCreateBack,
    HomeCreateName,
    HomeTemplateGrid,
    HomeAccessPrivate,
    HomeAccessLan,
    HomeAccessFriends,
    HomeAccessFriendsPlus,
    HomeAccessFollowers,
    HomeAccessFollowersPlus,
    HomeAccessPublic,
    /// x0148: room `content_rating` picker (adult only; absent for minor).
    HomeRatingAllAges,
    HomeRatingAdultSocial,
    HomeRatingNsfw,
    HomeStartSession,
    /// Settings advanced room controls (x007c Phase 4).
    SettingsRoomId,
    SettingsJoinRoom,
    SettingsStartSession,
    /// Onboarding Step1 (Welcome): primary "はじめる" CTA (s-976).
    WelcomeStart,
    /// Onboarding Step1 (Welcome): secondary "別のサーバーに接続" button (s-976).
    WelcomeOtherServer,
    /// Onboarding Step1 (connection list): FRICK public Connect.
    OperatorOfficial,
    /// Browse federation footer (Coming soon).
    OperatorFederation,
    /// Gateway JA/EN locale toggle (s-988).
    Step1LocaleToggle,
    /// Direct connect progressive-disclosure toggle (s-977).
    OperatorCustomToggle,
    /// Direct connect Connect button.
    OperatorCustom,
    /// Direct connect host / Auth URL field.
    OperatorCustomHost,
    /// Direct connect Advanced toggle (x0127).
    OperatorCustomAdvanced,
    /// Step1 connection picker scrollbar track (s-977).
    Step1ScrollTrack,
    /// Step1 connection picker scrollbar thumb (s-977).
    Step1ScrollThumb,
    /// Signed-out Auth form scrollbar track (s-978).
    AuthScrollTrack,
    /// Signed-out Auth form scrollbar thumb (s-978).
    AuthScrollThumb,
    /// Advanced Auth URL field.
    OperatorCustomAuth,
    /// Advanced World URL field.
    OperatorCustomWorld,
    /// Advanced Assets URL field.
    OperatorCustomAssets,
    /// Advanced Relay (zenoh connect) field.
    OperatorCustomRelay,
    /// Step1 Recent Connect slots (x0128; index into `connection_profiles`).
    OperatorRecentConnect0,
    OperatorRecentConnect1,
    OperatorRecentConnect2,
    OperatorRecentConnect3,
    OperatorRecentConnect4,
    OperatorRecentConnect5,
    OperatorRecentConnect6,
    OperatorRecentConnect7,
    /// Step1 Recent Delete slots (x0128).
    OperatorRecentDelete0,
    OperatorRecentDelete1,
    OperatorRecentDelete2,
    OperatorRecentDelete3,
    OperatorRecentDelete4,
    OperatorRecentDelete5,
    OperatorRecentDelete6,
    OperatorRecentDelete7,
    Step1Next,
    Step1Back,
    FederationStubBack,
    Step2Back,
    /// MainHub tab: join sessions (default).
    MainTabParticipation,
    /// MainHub tab: create / host worlds.
    MainTabOrganizing,
    /// Participation: refresh public session catalog.
    MainHubRefresh,
    /// Participation / Organizing empty or error card: retry catalog load (s-989).
    MainHubRetry,
    /// Home / MainHub: close Dash while pre-room to try the client-local garden (s-989).
    MainHubTryGarden,
    /// Home / MainHub auth-expired card: clear stale session and return to sign-in (s-989).
    MainHubSignInAgain,
    /// Home / MainHub: explicitly join the verified last-entered room (s-990).
    MainHubResumeRoom,
    /// Participation: Join selected public session as guest.
    MainHubJoin,
    /// Organizing: open create-world flow.
    MainHubCreateWorld,
    /// Organizing: host selected owned world (stub rows until API).
    MainHubHostWorld,
    /// Participation public session rows (maps into `worlds_selected`).
    MainPublicRow0,
    MainPublicRow1,
    MainPublicRow2,
    MainPublicRow3,
    MainPublicRow4,
    MainPublicRow5,
    MainPublicRow6,
    MainPublicRow7,
    /// Organizing my-world rows (stub; reserved for owner catalog).
    MainMyWorldRow0,
    MainMyWorldRow1,
    MainMyWorldRow2,
    MainMyWorldRow3,
    MainMyWorldRow4,
    MainMyWorldRow5,
    MainMyWorldRow6,
    MainMyWorldRow7,
    /// Worlds catalog (x007c).
    WorldsRefresh,
    WorldsFilterAll,
    WorldsFilterMine,
    WorldsCreate,
    WorldsJoinGuest,
    WorldsHostRoom,
    WorldsLeave,
    /// KeyStale: Leave → Join with current room (x007e).
    WorldsRejoin,
    WorldsHostRescue,
    /// Waiting: Manual Takeover while dormant (x0080).
    WorldsTakeover,
    /// Full-canvas hit sink under the enter overlay (blocks hub clicks).
    SessionEnterBlocker,
    /// Cancel / abort in-flight Create·Join·Host enter overlay.
    SessionEnterCancel,
    WorldsRow0,
    WorldsRow1,
    WorldsRow2,
    WorldsRow3,
    WorldsRow4,
    WorldsRow5,
    WorldsRow6,
    WorldsRow7,
    /// Terms re-consent prompt: explicit "I agree" for the shown version (x014a).
    TosReconsentAgree,
    /// Terms re-consent prompt: dismiss without consenting (x014a).
    TosReconsentClose,
    /// Operator ID mismatch banner: explicit user confirmation to reset saved binding & sign out (s-965).
    OperatorMismatchReset,
    /// MainHub Participation: federated exhibit rows ("交流先（外部案内）", s-1115).
    MainHubFedRow0,
    MainHubFedRow1,
    MainHubFedRow2,
    MainHubFedRow3,
    /// Federated exhibit visit confirmation modal: proceed to switch operator (s-1115).
    FederationVisitConfirm,
    /// Federated exhibit visit confirmation modal: cancel and stay on site A (s-1115).
    FederationVisitCancel,
    /// Federated exhibit visit confirmation modal: backdrop click sink (s-1115).
    FederationVisitBlocker,
    /// Connection status banner / Step2 header: explicit retry of pre-connect probe for current target (s-993).
    ConnectionStatusRetry,
}
