//! Dash enums / DashState / ConnectionEdit / RoomSession / SharedDash* (W5 · P2-1 boundary; x011a · x010c next unit).
//!
//! [`ConnectionEdit`] holds credential / connection-editing fields; [`RoomSession`] holds
//! room-entry / session-progression fields. Both are nested inside [`DashState`].
//!
//! Guarantees: public state shape and chrome/form CAS helpers match pre-split.
//! Non-guarantees: UI art; further field renaming.

mod auth_focus;
mod connection;
mod connection_status;
mod form_input;
mod inventory_vcs;
mod model;
mod navigation;
mod page_scroll;
mod scroll;
mod session;
mod shared_logic;
mod shared_sync;

#[cfg(test)]
pub use self::connection::interact_color;
pub use self::connection_status::{
    is_replaceable_home_status, ConnectionPhase, ConnectionStatusState, OperatorVerificationStatus,
};
pub use self::model::{ConnectionEdit, DashState, GatewayPrefsReturnFocus, RoomSession};
pub use self::navigation::{
    access_level_from_widget, access_widget, fresh_create_room_id, laser_float_nudge,
    rating_from_widget, rating_widget, CustomEndpointField, DashTab, HomeField, HomeMode,
    MainHubTab, OnboardingShell, RoomSubTab, SettingsCategory, DEFAULT_SESSION_NAME,
    SESSION_NAME_MAX,
};
#[cfg(test)]
pub(crate) use self::shared_logic::fold_chrome_ascii_punct;
pub use self::shared_logic::{SharedDashLogic, SharedDashStore};

impl DashState {
    /// Surface-local theme with this state's [`alchemy_ui_core::Density`] applied (s-994).
    #[inline]
    pub fn theme(&self) -> alchemy_ui_core::Theme {
        alchemy_ui_core::Theme {
            density: self.density,
            ..alchemy_ui_core::Theme::DEFAULT
        }
    }

    /// Surface-local Gateway theme with this state's [`alchemy_ui_core::Density`] applied (s-994).
    #[inline]
    pub fn gateway_theme(&self) -> alchemy_ui_core::Theme {
        alchemy_ui_core::Theme {
            density: self.density,
            ..alchemy_ui_core::Theme::GATEWAY
        }
    }
}
