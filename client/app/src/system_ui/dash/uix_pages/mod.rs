//! Local `world_ui` UIX page host for Dash Phase B migrated tabs (`settings` / `exit` / `room` · s-1119).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Drives migrated Dash tabs through an independent local non-network `SceneStore` +
//!   `crate::world_ui::UixEngine`, resolving pointer/ray hits and baked `GpuUiPrim` slices
//!   from `UixEngine` while preserving 100% parity with existing `WidgetId` / `UiAction` flows.
//!
//! Non-guarantees:
//! - Network replication of Dash state (local non-network `SceneStore` only).
//! - Retiring `AdaptedLayout` for non-migrated tabs (scheduled for `s-1120`, review target `2027-06-30`).

mod host;

pub(crate) use host::{is_uix_migrated_page, DashUixPages};
