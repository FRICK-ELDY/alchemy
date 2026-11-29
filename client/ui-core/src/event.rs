//! Host-facing UI events (foundation §4). Core does not map these to Dash `UiAction`.
//!
//! # F1 coverage
//! Implemented: HoverEnter / HoverLeave / Press / Click / Focus / FocusLeave.
//! **Unimplemented (foundation §4 lists it):** `Scroll` — deferred until a scroll
//! container exists (F4 Settings path). Hosts must not expect scroll events yet.

use crate::node::NodeKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiEventKind {
    HoverEnter,
    HoverLeave,
    Press,
    Click,
    Focus,
    /// Previous focus key when focus moves or clears (focus ring teardown).
    FocusLeave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiEvent {
    pub key: NodeKey,
    pub kind: UiEventKind,
}
