//! OpenXR summoned-avatar trigger wear radial open and live target sync (s-1154).
//!
//! # Guarantees
//! - Opens the 2-sector Context Radial (`Wear / 着る`, `Cancel / キャンセル`) anchored to the
//!   triggering XR hand without altering existing Common Tool / Grab / World UI priorities.
//! - Re-evaluates target `AvatarRoot` liveness and owner-only access every frame; closes cleanly
//!   without mutating wear state if the target disappears mid-interaction.
//!
//! # Non-guarantees
//! - Direct Zenoh publication (XR enqueues requests onto `SharedState::avatar_wear` for Desktop).

use alchemy_shared_sim::SceneStore;
use glam::{Quat, Vec3};

use super::super::laser::snap_and_freeze_context;
use super::super::XrFrameCore;
use crate::avatar_wear::{evaluate_avatar_wear_access, AvatarWearAccess};
use crate::context_radial::{self, HandSide};
use crate::scene::SharedState;

impl XrFrameCore {
    /// Open the dedicated summoned-avatar wear radial from an XR primary trigger hit (s-1154).
    pub(super) fn open_xr_avatar_wear_radial(
        &mut self,
        hand: HandSide,
        target_entity_id: u32,
        head_orient: Quat,
        aim_pose: Option<(Vec3, Quat)>,
        scene: &SceneStore,
        shared: &SharedState,
    ) {
        if self.ui.state.open {
            return;
        }
        self.context_pending_anchor = None;
        self.context_radial
            .open_avatar_wear_xr(hand, target_entity_id);
        if !self.sync_xr_avatar_wear_radial_items(scene, shared, target_entity_id) {
            self.context_radial.close();
            self.context_board = None;
            return;
        }
        if let Some(raw) = aim_pose {
            let (board, _snapped) =
                snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
            self.context_board = Some(board);
        } else {
            self.context_board = None;
        }
        self.context_leave_miss = 0;
        log::info!("XR avatar wear radial open hand={hand:?} target={target_entity_id}");
    }

    /// Sync items and owner-only status for an open XR avatar-wear radial.
    ///
    /// Returns `false` if the target entity disappeared (caller must close board & stickiness).
    pub(super) fn sync_xr_avatar_wear_radial_items(
        &mut self,
        scene: &SceneStore,
        shared: &SharedState,
        target_entity_id: u32,
    ) -> bool {
        let local_sub = shared.auth.lock().ok().and_then(|g| g.local_sub.clone());
        let is_live_room = self.ui.state.room_save_live();
        let can_edit_scene = crate::spatial_lens::shared_slot::can_edit_scene_in_room(shared);
        let local_user_root = shared.local_user_root();

        let (can_wear, denial_reason) = match evaluate_avatar_wear_access(
            scene,
            target_entity_id,
            local_sub.as_deref(),
            is_live_room,
            can_edit_scene,
            local_user_root,
        ) {
            AvatarWearAccess::TargetMissing => return false,
            AvatarWearAccess::Allowed => (true, None),
            AvatarWearAccess::Denied(reason) => (false, Some(reason)),
        };

        let items_current = self.context_radial.items.len() == 2
            && self.context_radial.items[0].id == context_radial::ContextItemId::AvatarWear
            && self.context_radial.items[0].enabled == can_wear
            && self.context_radial.items[1].id == context_radial::ContextItemId::AvatarCancel;
        if !items_current {
            self.context_radial
                .set_items(context_radial::build_avatar_wear_items(can_wear));
        }

        match denial_reason {
            None => {
                if self.context_radial.status.starts_with("Wear ") {
                    self.context_radial.set_status("");
                }
            }
            Some(reason) => {
                if self.context_radial.status != reason {
                    self.context_radial.set_status(reason);
                }
            }
        }
        true
    }
}
