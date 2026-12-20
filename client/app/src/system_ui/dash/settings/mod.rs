//! Settings page view (left-pane category rail + right-pane content board).

mod connection;
mod general;
mod shell;
mod voice;

pub(crate) use self::shell::build_settings_view;
pub(crate) use self::voice::{settings_input_device_index, settings_output_device_index};
