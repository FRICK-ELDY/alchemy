//! Transmit gate: the microphone never (re)starts sending on its own.
//!
//! A change of where microphone audio comes from — device selection, stream reopen, device loss,
//! permission denial, OS route change — closes the gate. Only an explicit
//! [`TransmitGate::approve`] (a user action in the UI) opens it again. The initial state is
//! closed.
//!
//! # Guarantees
//! - The gate opens only through [`TransmitGate::approve`]; there is no timer, retry or implicit path.
//! - [`TransmitGate::block`] always closes it, and the *first* reason after an open period is kept
//!   (later reasons do not overwrite it, so the UI shows the original cause).
//!
//! # Non-guarantees
//! - That `approve` is called by a human: the caller (UI) owns that contract.
//! - That the *new* source is the one the user intended; the gate only forces a confirmation.

/// Why the gate is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    /// Nothing has been approved yet in this session.
    NotYetApproved,
    /// The user selected another input device.
    InputDeviceChanged,
    /// The input stream was rebuilt (reopen after an error / config change).
    InputReopened,
    /// The input device disappeared.
    InputDeviceLost,
    /// The OS denied microphone access.
    PermissionDenied,
    /// The OS re-routed the default input (e.g. headset plugged in).
    InputRouteChanged,
    /// No capture device is available (headless / `NullAudioBackend`).
    NoInputDevice,
    /// The Relay / Zenoh transport was lost while transmitting (x0154 Phase 2b).
    /// Reconnect must not reopen the mic; only an explicit approve may.
    RelayLost,
}

impl BlockReason {
    /// Names what the user / app did rather than what went wrong.
    fn is_operation(self) -> bool {
        matches!(
            self,
            Self::NotYetApproved | Self::InputDeviceChanged | Self::InputReopened
        )
    }
}

/// Gate state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    Open,
    Closed(BlockReason),
}

/// The transmit gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmitGate {
    state: GateState,
}

impl Default for TransmitGate {
    fn default() -> Self {
        Self::new()
    }
}

impl TransmitGate {
    /// A new gate, closed until the first approval.
    pub fn new() -> Self {
        Self {
            state: GateState::Closed(BlockReason::NotYetApproved),
        }
    }

    pub fn state(&self) -> GateState {
        self.state
    }

    pub fn is_open(&self) -> bool {
        self.state == GateState::Open
    }

    /// Close the gate. An already-closed gate keeps its original reason, with two refinements:
    /// the initial `NotYetApproved` is replaced by any more specific cause, and a reason that
    /// only names the *operation* (`InputDeviceChanged`, `InputReopened`) is replaced by the
    /// *fault* that operation ran into (permission denied, device lost, no device).
    pub fn block(&mut self, reason: BlockReason) {
        self.state = match self.state {
            GateState::Open | GateState::Closed(BlockReason::NotYetApproved) => {
                GateState::Closed(reason)
            }
            GateState::Closed(current) if current.is_operation() && !reason.is_operation() => {
                GateState::Closed(reason)
            }
            closed => closed,
        };
    }

    /// Explicit user approval to transmit from the current input.
    pub fn approve(&mut self) {
        self.state = GateState::Open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_closed_and_opens_only_on_approve() {
        let mut g = TransmitGate::new();
        assert_eq!(g.state(), GateState::Closed(BlockReason::NotYetApproved));
        g.approve();
        assert!(g.is_open());
    }

    #[test]
    fn block_closes_and_keeps_first_reason() {
        let mut g = TransmitGate::new();
        g.approve();
        g.block(BlockReason::InputDeviceLost);
        assert_eq!(g.state(), GateState::Closed(BlockReason::InputDeviceLost));
        g.block(BlockReason::PermissionDenied);
        assert_eq!(g.state(), GateState::Closed(BlockReason::InputDeviceLost));
    }

    #[test]
    fn operation_reason_is_refined_by_the_fault_it_ran_into() {
        let mut g = TransmitGate::new();
        g.approve();
        g.block(BlockReason::InputDeviceChanged);
        g.block(BlockReason::InputReopened);
        assert_eq!(
            g.state(),
            GateState::Closed(BlockReason::InputDeviceChanged)
        );
        g.block(BlockReason::PermissionDenied);
        assert_eq!(g.state(), GateState::Closed(BlockReason::PermissionDenied));
    }

    #[test]
    fn initial_reason_is_replaced_by_a_specific_one() {
        let mut g = TransmitGate::new();
        g.block(BlockReason::PermissionDenied);
        assert_eq!(g.state(), GateState::Closed(BlockReason::PermissionDenied));
    }
}
