//! Desktop Grab release commit, Shift+wheel held Scale scrub, and Ctrl+wheel self Scale.
//!
//! Guarantees: commits host-confirmed POS and SCALE edits on normal Grab release, clears sticky
//! released-scale preview on commit or failure, and paces held-Grab volatile Scale scrubs.
//! Non-guarantees: Grab pick/hold state machine (see `grab_laser/hold.rs`).

use crate::surface::desktop::grab_laser::{
    adjust_desktop_grab_uniform_scale, adjust_desktop_user_scale_uniform,
    grab_release_scale_commit_entries, DesktopHeldGrab,
};
use crate::surface::desktop::App;

impl App {
    pub(in crate::surface::desktop) fn clear_grab_attach(&mut self, commit_release: bool) {
        let prev = self.held_grab.take();
        if let Some(held) = prev {
            if commit_release {
                let scale_entries =
                    grab_release_scale_commit_entries(held.start_scale, held.current_scale);
                // Stash Scale preview only when we will Commit Scale (not cancel / !confirmed).
                if !scale_entries.is_empty() {
                    if let Ok(mut owned) = self.shared.owned_prediction.lock() {
                        if owned.is_host_confirmed_for(held.entity_id) {
                            owned.stash_released_scale(held.entity_id, held.current_scale);
                        }
                    }
                }
                let confirmed = self.shared.take_held_grab_host_confirmed(held.entity_id);
                if confirmed {
                    // Use host-authoritative live Epoch position (never uncollided client prediction)
                    // so releasing against a wall/floor cannot teleport-commit through geometry (#565).
                    if let Some(end_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                        &self.shared.epoch,
                        held.entity_id,
                    ) {
                        self.shared.queue_grab_release_commit(
                            held.entity_id,
                            held.start_xyz,
                            end_xyz,
                        );
                    }
                    // s-696: Commit uniform Scale when Shift+wheel changed it during the hold.
                    self.commit_grab_release_scale(&held);
                } else if let Ok(mut owned) = self.shared.owned_prediction.lock() {
                    owned.clear_released_scale();
                }
                return;
            }
        }
        // Drop prediction override immediately (do not wait for next predict_held_grab(None)).
        self.shared.clear_held_grab_prediction();
    }

    /// Ctrl+wheel while look-captured and Context Scale ON: UserRoot uniform Scale (s-699).
    ///
    /// Defense in depth: callers already select [`DesktopWheelMode::SelfScale`] only when
    /// `scale_mode` is ON; keep the guard so a future direct call cannot bypass the gate.
    pub(in crate::surface::desktop) fn apply_user_scale_scroll(&mut self, scroll_steps: f32) {
        if !self.shared.scale_mode() {
            return;
        }
        let cur = self.shared.user_scale_uniform();
        let next = adjust_desktop_user_scale_uniform(cur, scroll_steps);
        if (next - cur).abs() > f32::EPSILON {
            self.shared.set_user_scale_uniform(next);
        }
    }

    /// Shift+wheel while Grabbing: update local Scale, prediction preview, and volatile scrub (s-696).
    pub(in crate::surface::desktop) fn apply_held_grab_scale_scroll(&mut self, scroll_steps: f32) {
        let Some(held) = self.held_grab.as_mut() else {
            return;
        };
        let next = adjust_desktop_grab_uniform_scale(held.current_scale, scroll_steps);
        if next == held.current_scale {
            return;
        }
        let entity_id = held.entity_id;
        let world_rot = held.world_rot;
        let preview_ok = self
            .shared
            .owned_prediction
            .lock()
            .ok()
            .is_some_and(|mut owned| owned.set_held_scale(entity_id, next));
        if !preview_ok {
            // Reject / entity mismatch: do not advance Commit baseline without draw preview.
            return;
        }
        held.current_scale = next;
        let scale = next;
        let Some(zenoh) = self.zenoh.as_ref() else {
            return;
        };
        // Match Gizmo scrub floor (`GIZMO_SCRUB_PUT_MIN_MS`) so PixelDelta cannot flood `…/scrub`.
        let min =
            std::time::Duration::from_millis(alchemy_client_core::gizmo::GIZMO_SCRUB_PUT_MIN_MS);
        let due = self
            .last_grab_scale_scrub
            .is_none_or(|t| t.elapsed() >= min);
        if !due {
            return;
        }
        // SCALE-only dirty: pos/rot are payload fillers. Prefer Grab prediction when present.
        let pos = self
            .shared
            .owned_prediction
            .lock()
            .ok()
            .and_then(|owned| {
                if owned.held_entity == Some(entity_id) {
                    owned
                        .held_pose
                        .map(|p| [f64::from(p.x), f64::from(p.y), f64::from(p.z)])
                } else {
                    None
                }
            })
            .or_else(|| {
                crate::spatial_lens::extract::world_pos_xyz_for_entity(
                    &self.shared.epoch,
                    entity_id,
                )
            })
            .unwrap_or([0.0, 0.0, 0.0]);
        let rot = [
            f64::from(world_rot[0]),
            f64::from(world_rot[1]),
            f64::from(world_rot[2]),
            f64::from(world_rot[3]),
        ];
        let scale_f64 = [
            f64::from(scale[0]),
            f64::from(scale[1]),
            f64::from(scale[2]),
        ];
        let dirty = alchemy_protocol::scrub_dirty::SCALE_X
            | alchemy_protocol::scrub_dirty::SCALE_Y
            | alchemy_protocol::scrub_dirty::SCALE_Z;
        match crate::spatial_lens::inspector_edit::publish_inspector_transform_volatile(
            &self.shared,
            zenoh,
            entity_id,
            pos,
            rot,
            scale_f64,
            dirty,
        ) {
            Ok(()) => {
                self.last_grab_scale_scrub = Some(std::time::Instant::now());
            }
            Err(err) => {
                log::debug!("grab Scale scrub volatile skipped: {err:#}");
            }
        }
    }

    /// Publish `SCALE_{X,Y,Z}` EditProposal when Grab-held Scale differs from begin (s-696).
    ///
    /// Intentional dual path vs POS: Grab release POS stays on `queue_grab_release_commit`
    /// (Epoch CAS); Scale uses immediate `publish_set_node_scale` (same SoftLease field CAS
    /// as Inspector). Not one atomic EditBatch with POS — SoftLease is per-field.
    pub(in crate::surface::desktop) fn commit_grab_release_scale(
        &mut self,
        held: &DesktopHeldGrab,
    ) {
        let entries = grab_release_scale_commit_entries(held.start_scale, held.current_scale);
        if entries.is_empty() {
            return;
        }
        let clear_sticky = |shared: &crate::scene::SharedState| {
            if let Ok(mut owned) = shared.owned_prediction.lock() {
                owned.clear_released_scale();
            }
        };
        let Some(zenoh) = self.zenoh.as_ref() else {
            log::warn!("grab-release Scale commit skipped: no zenoh");
            // No pending_edits — do not keep uncommitted sticky Scale.
            clear_sticky(&self.shared);
            return;
        };
        match crate::spatial_lens::inspector_edit::publish_set_node_scale(
            &self.shared,
            zenoh,
            held.entity_id,
            &entries,
        ) {
            Ok(_) => {
                // pending_edits now owns draw preview — drop sticky released_scale.
                clear_sticky(&self.shared);
            }
            Err(err) => {
                log::warn!(
                    "grab-release Scale commit failed entity={}: {err:#}",
                    held.entity_id
                );
                // Put failed / pending rolled back — drop sticky so draw matches peers.
                clear_sticky(&self.shared);
            }
        }
    }
}
