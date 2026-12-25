//! Desktop summoned-avatar trigger wear radial open, live target sync, and proposal dispatch
//! (s-1154).
//!
//! # Guarantees
//! - Opens the 2-sector Context Radial (`Wear / 着る`, `Cancel / キャンセル`) bound to a
//!   summoned `AvatarRoot` entity while inheriting shared `s-888` owner-only board sync.
//! - Closes the radial cleanly without mutating wear state if the target entity disappears
//!   while open.
//! - Dispatches owner-checked signed `EditBatch` proposals without touching Undo history.
//!
//! # Non-guarantees
//! - Input priority arbitration (owned by `winit_handler::pointer`).

use std::time::{Duration, Instant};

use crate::avatar_wear::{
    evaluate_avatar_wear_access, publish_avatar_wear_proposal, AvatarWearAccess,
};
use crate::context_radial;
use crate::surface::desktop::App;

const AVATAR_WEAR_TOAST_WARN_DURATION: Duration = Duration::from_secs(4);
const AVATAR_WEAR_TOAST_HINT_DURATION: Duration = Duration::from_secs(3);

impl App {
    /// Open the dedicated summoned-avatar wear radial targeting `target_entity_id` (s-1154).
    pub(in crate::surface::desktop) fn open_avatar_wear_radial(&mut self, target_entity_id: u32) {
        if self.ui.state.open {
            return;
        }
        self.sync_context_canvas_size();
        self.context_radial
            .open_avatar_wear_desktop(target_entity_id);
        self.freeze_desktop_context_board();
        self.context_pointer = (
            self.context_radial.canvas_w * 0.5,
            self.context_radial.canvas_h * 0.5,
        );
        self.context_leave_miss = 0;
        self.context_radial
            .set_pointer(self.context_pointer.0, self.context_pointer.1);
        self.sync_avatar_wear_radial_items(target_entity_id);
        if !self.context_radial.open {
            return;
        }
        if let Some(window) = self.window.as_ref() {
            self.apply_hidden_cursor(window);
        }
        self.sync_shared_context_radial();
        log::info!("avatar wear radial open target={target_entity_id}");
    }

    /// Re-evaluate target liveness and owner-only wear access for the open avatar wear radial.
    ///
    /// Closes the radial safely with zero side effects if `target_entity_id` disappeared.
    pub(in crate::surface::desktop) fn sync_avatar_wear_radial_items(
        &mut self,
        target_entity_id: u32,
    ) {
        let scene = self.shared.scene_store.load();
        let local_sub = self
            .shared
            .auth
            .lock()
            .ok()
            .and_then(|g| g.local_sub.clone());
        let is_live_room = self.ui.state.room_save_live() && self.zenoh.is_some();
        let can_edit_scene = crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        let local_user_root = self.shared.local_user_root();

        let (can_wear, denial_reason) = match evaluate_avatar_wear_access(
            &scene,
            target_entity_id,
            local_sub.as_deref(),
            is_live_room,
            can_edit_scene,
            local_user_root,
        ) {
            AvatarWearAccess::TargetMissing => {
                self.close_context_radial();
                log::info!(
                    "avatar wear radial closed (target disappeared entity={target_entity_id})"
                );
                return;
            }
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
    }

    /// Publish a signed owner-only `AvatarWearer` `EditBatch` for `target_entity_id` (s-1154).
    pub(in crate::surface::desktop) fn handle_context_avatar_wear(
        &mut self,
        target_entity_id: u32,
    ) {
        let now = Instant::now();
        let Some(ref zenoh) = self.zenoh else {
            self.hud_toast.show_warning(
                "Wear needs Live room session",
                AVATAR_WEAR_TOAST_WARN_DURATION,
                now,
            );
            return;
        };
        match publish_avatar_wear_proposal(&self.shared, zenoh, target_entity_id) {
            Ok(op_id) => {
                log::info!("avatar wear proposal sent target={target_entity_id} op_id={op_id}");
            }
            Err(err) => {
                log::warn!("avatar wear proposal failed target={target_entity_id}: {err:#}");
                self.hud_toast.show_warning(
                    format!("Wear failed: {err}"),
                    AVATAR_WEAR_TOAST_WARN_DURATION,
                    now,
                );
            }
        }
    }

    /// Surface any host `EditCommit` wear status message onto the Desktop HUD toast.
    pub(in crate::surface::desktop) fn drain_avatar_wear_status(&mut self) {
        if let Some(msg) = self.shared.avatar_wear.take_status() {
            let now = Instant::now();
            if msg.starts_with("Wear ") {
                self.hud_toast
                    .show_warning(msg, AVATAR_WEAR_TOAST_WARN_DURATION, now);
            } else {
                self.hud_toast
                    .show_hint(msg, AVATAR_WEAR_TOAST_HINT_DURATION, now);
            }
        }
    }
}
