//! XR Context Radial shared `SceneStore` sync, local fallback packing, and hover resolution (s-888).
//!
//! Guarantees:
//! - Suppresses duplicate local `ContextRadialUix` rendering whenever the local user's shared
//!   `ContextRadialRoot` is live in `SceneStore`.
//! - Converts Stage-space `context_board` pose into World space using the precomputed `inv_floor`
//!   before queuing `SharedContextRadialCommand`s onto `SharedState`.
//! - Resolves the owner's hovered/pressed shared `Button` component ID for O(1) local visual feedback.
//!
//! Non-guarantees: Zenoh publication (drained on the Desktop thread).

use alchemy_shared_sim::SceneStore;
use glam::Mat4;

use super::super::XrFrameCore;
use crate::context_radial::{has_live_shared_context_radial, resolve_owned_hover_button_cid};
use crate::scene::SharedState;
use crate::system_ui::dash_panel::context_board_world_matrix;
use crate::world_ui::{WorldUiHit, WorldUiHoverState};

impl XrFrameCore {
    /// Append the local `ContextRadialUix` fallback panel unless the local user's shared
    /// `ContextRadialRoot` is already live in `scene_snap`.
    pub(super) fn pack_local_context_radial_fallback(
        &mut self,
        scene_snap: &SceneStore,
        local_sub: Option<&str>,
        boards_tier2: bool,
    ) -> bool {
        if has_live_shared_context_radial(scene_snap, local_sub) {
            return false;
        }
        let Some((center, orient)) = self.context_board else {
            return false;
        };
        self.context_uix.sync_and_append(
            &self.context_radial,
            context_board_world_matrix(center, orient),
            boards_tier2,
            Some((
                &mut self.dash_pack.tier2_boards,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            )),
            &mut self.ui_upload_headers,
            &mut self.ui_upload_prims,
        );
        true
    }

    /// Queue shared `ContextRadialRoot` lifecycle commands (`OpenOrRebuild` / `UpdateStatus` / `Close`)
    /// onto `shared.context_radial_commands` in World coordinates.
    pub(super) fn sync_shared_context_radial_xr(&mut self, inv_floor: Mat4, shared: &SharedState) {
        let (_, inv_rot, _) = inv_floor.to_scale_rotation_translation();
        let world_context_board = self
            .context_board
            .map(|(c, o)| (inv_floor.transform_point3(c), (inv_rot * o).normalize()));
        if let Some(cmd) = self.context_sync.poll_command(
            self.context_radial.open && !self.ui.state.open,
            self.ui.state.room_save_live(),
            world_context_board,
            &self.context_radial,
        ) {
            if let Ok(mut q) = shared.context_radial_commands.lock() {
                q.push(cmd);
            }
        }
    }

    /// Compute the `WorldUiHoverState` for this XR frame, routing hover/press to the owner's
    /// live shared `ContextRadialRoot` buttons when the Context Radial is open.
    pub(super) fn compute_xr_world_ui_hover(
        &self,
        scene_snap: &SceneStore,
        local_sub: Option<&str>,
        xr_world_ui_hit: Option<WorldUiHit>,
        select_down_for_ui: bool,
    ) -> WorldUiHoverState {
        if self.context_radial.open
            && !self.ui.state.open
            && has_live_shared_context_radial(scene_snap, local_sub)
        {
            let hovered =
                resolve_owned_hover_button_cid(scene_snap, local_sub, self.context_radial.hover);
            return WorldUiHoverState {
                hovered_widget: hovered,
                pressed_widget: self
                    .context_radial
                    .primary_down
                    .then_some(hovered)
                    .flatten(),
            };
        }
        WorldUiHoverState {
            hovered_widget: xr_world_ui_hit.map(|h| h.component_id),
            pressed_widget: select_down_for_ui
                .then_some(xr_world_ui_hit.map(|h| h.component_id))
                .flatten(),
        }
    }
}
