//! Local `world_ui` UIX page & chrome host for all Dash screens (`s-1119` / `s-1120`).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Drives every Dash page (`Settings` / `Exit` / `Room` / `Home` / `MainHub` / `Inventory` /
//!   `Step1Operator` / `Step1FederationStub` / `TosReconsent` / `VoiceReport` / `GatewayPrefs`),
//!   chrome, and popup layer through independent local non-network `SceneStore` +
//!   `crate::world_ui::UixEngine` instances, resolving pointer/ray hits and IME focus rects
//!   from `UixEngine` while preserving 100% parity with `WidgetId` / `UiAction` flows.
//!
//! Non-guarantees:
//! - Network replication of Dash state (local non-network `SceneStore` only).

mod host;
mod layer_bindings;
mod layer_host;

pub(crate) use host::DashUixPages;
