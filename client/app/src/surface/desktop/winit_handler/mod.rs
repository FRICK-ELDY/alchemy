//! `winit::application::ApplicationHandler` implementation and `handle_ui_action` dispatch.
//!
//! Guarantees: translates winit window/device/IME events into `App` state transitions and
//! dispatches `UiAction`s to flow modules (`session_flow`, `inventory_flow`, `hotswitch_flow`).
//! Non-guarantees: wgpu rendering details (see `gpu` / `app_frame`).

mod file_drop;
mod garden_input;
mod hotkeys;
mod keyboard;
mod lifecycle;
mod pointer;
mod redraw;
mod ui_action;
