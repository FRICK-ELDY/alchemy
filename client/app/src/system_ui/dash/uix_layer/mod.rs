//! Dash UIX logical layer data model, builder, and `alchemy_ui_core::UiFrame` bridge (s-1120).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Provides Dash's own `DashLayer` / `DashLayerBuilder` representation feeding local
//!   `SceneStore` + `world_ui::UixEngine` (`dash/uix_pages`) and `dash_panel` GPU packing.
//!
//! Non-guarantees:
//! - Network replication or non-Dash tool overlay painting (`system_ui/paint/` owns shared
//!   low-level primitives for non-Dash tools).

mod builder;
mod model;
mod ui_core_bridge;

pub(crate) use self::builder::DashLayerBuilder;
#[cfg(test)]
pub(crate) use self::model::DashHit;
pub(crate) use self::model::{append_dash_layer, snap_dash_layer_pixels, DashLayer};
pub(crate) use self::ui_core_bridge::{
    apply_host_interaction, dash_layer_from_ui_frame, offset_dash_layer, NodeWidgetMap,
};
