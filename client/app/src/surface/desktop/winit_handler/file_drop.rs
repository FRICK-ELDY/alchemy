//! Desktop drag-and-drop (`HoveredFile` / `HoveredFileCancelled` / `DroppedFile`) wiring
//! and worker polling for avatar summon & upload (s-1153).
//!
//! # Guarantees
//! - Never performs blocking file I/O or HTTP on the winit UI/render thread.
//! - Computes the in-front grounded summon pose from the current Desktop eye/look and user
//!   floor height before dispatching to [`crate::avatar_import::AvatarImportController`].
//! - Routes progress, completion, non-avatar guidance, and fail-closed rejection reasons to
//!   [`crate::surface::desktop::hud_toast::HudToastState`].
//!
//! # Non-guarantees
//! - Automatic wearing on drop (`s-1154`) or automatic Drive saving (`s-1155`).

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::Instant;

use crate::avatar_import::{
    compute_avatar_summon_pose, AvatarImportEvent, DropStartArgs, DropStartOutcome,
};
use crate::surface::desktop::hud_toast::{
    AVATAR_HOVER_TOAST_DURATION, AVATAR_IMPORT_TOAST_DURATION,
};
use crate::surface::desktop::App;
use crate::world_hit::desktop_look_forward;

impl App {
    pub(super) fn handle_hovered_file(&mut self, path: PathBuf) {
        let msg = self.avatar_import.on_hovered_file(&path);
        self.hud_toast
            .show_hint(msg, AVATAR_HOVER_TOAST_DURATION, Instant::now());
    }

    pub(super) fn handle_hovered_file_cancelled(&mut self) {
        if let Some(hover_msg) = self.avatar_import.on_hovered_cancelled() {
            self.hud_toast.clear_matching_hint(hover_msg);
        }
    }

    pub(super) fn handle_dropped_file(&mut self, path: PathBuf) {
        let now = Instant::now();
        let (eye, look) = self.eye_and_look();
        let camera_pos = eye.position();
        let look_forward = desktop_look_forward(look);
        let floor_y = self.shared.user_root_pose().position().y;
        let summon_pose = compute_avatar_summon_pose(camera_pos, look_forward, floor_y);
        let can_edit_scene = crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);

        match self.avatar_import.try_start_drop(DropStartArgs {
            path,
            inventory_live_allowed: self.ui.state.inventory_live_allowed(),
            can_edit_scene,
            zenoh: self.zenoh.as_ref(),
            shared: &self.shared,
            summon_pose,
        }) {
            DropStartOutcome::Started(msg) => {
                self.hud_toast
                    .show_hint(msg, AVATAR_IMPORT_TOAST_DURATION, now);
            }
            DropStartOutcome::Rejected(msg) => {
                self.hud_toast
                    .show_warning(msg, AVATAR_IMPORT_TOAST_DURATION, now);
            }
        }
    }

    pub(super) fn poll_avatar_import(&mut self) {
        let events = self.avatar_import.poll(&self.shared);
        if events.is_empty() {
            return;
        }
        let now = Instant::now();
        for ev in events {
            match ev {
                AvatarImportEvent::Progress(msg) => {
                    self.hud_toast
                        .show_hint(msg, AVATAR_IMPORT_TOAST_DURATION, now);
                }
                AvatarImportEvent::Summoned { blake3, op_id } => {
                    let short = &blake3[..8.min(blake3.len())];
                    log::info!("avatar_import summoned op_id={op_id} blake3={short}..");
                    self.hud_toast.show_hint(
                        "Avatar summoned in front of you",
                        AVATAR_IMPORT_TOAST_DURATION,
                        now,
                    );
                }
                AvatarImportEvent::RejectedNonAvatar { message } => {
                    self.hud_toast
                        .show_warning(message, AVATAR_IMPORT_TOAST_DURATION, now);
                }
                AvatarImportEvent::Failed { message } => {
                    self.hud_toast
                        .show_warning(message, AVATAR_IMPORT_TOAST_DURATION, now);
                }
            }
        }
    }
}
