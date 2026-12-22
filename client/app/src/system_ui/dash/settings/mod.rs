//! Settings page view (left-pane category rail + right-pane content board).

mod connection;
mod gateway_prefs;
mod general;
mod interface;
mod shell;
mod voice;

pub(crate) use self::gateway_prefs::build_gateway_prefs_view;
pub(crate) use self::interface::SETTINGS_INTERFACE_H;
pub(crate) use self::shell::build_settings_view;
pub(crate) use self::voice::{settings_input_device_index, settings_output_device_index};
