//! Desktop input ownership edges, hotswitch/window title sync, IME echo guard, and XR peer queues.
//!
//! Guarantees: clears sticky Intent/Grab/PTT on Desktop↔XR ownership transitions, drains XR
//! peer Inventory/Worlds/Undo/Duplicate/Lens queues on Desktop's HTTP/Zenoh owner thread, and
//! polls presentation/auth/mTLS requests.
//! Non-guarantees: cursor capture or 3D scene rendering.

use winit::event_loop::ActiveEventLoop;

use crate::surface::hotswitch::DesktopRole;

use crate::surface::desktop::session_flow::RoomBindDefer;
use crate::surface::desktop::{hotswitch_flow, inventory_flow, session_flow, App};

impl App {
    pub(in crate::surface::desktop) fn owns_input(&self) -> bool {
        self.role.owns_input(&self.shared.presentation)
    }

    pub(in crate::surface::desktop) fn window_title(&self) -> &'static str {
        #[cfg(feature = "xr-emulator")]
        let emu = self.emu.is_some();
        #[cfg(not(feature = "xr-emulator"))]
        let emu = false;
        match self.role {
            DesktopRole::Solo => "Alchemy Client — Desktop",
            DesktopRole::Companion if !self.shared.presentation.xr_session_live() => {
                // XR init fail / exit → Solo-like.
                "Alchemy Client — Desktop"
            }
            DesktopRole::Companion if !self.shared.presentation.xr_session_started() => {
                if emu {
                    "Alchemy Client — Desktop (XR Emulator starting…)"
                } else {
                    "Alchemy Client — Desktop (XR starting…)"
                }
            }
            DesktopRole::Companion if self.shared.presentation.vr_active() => {
                if emu {
                    "Alchemy Client — XR Emulator (F8 → Desktop)"
                } else {
                    "Alchemy Client — VR active (F8 → Desktop)"
                }
            }
            DesktopRole::Companion => {
                if emu {
                    "Alchemy Client — Desktop (F8 → XR Emulator)"
                } else {
                    "Alchemy Client — Desktop (F8 → VR)"
                }
            }
        }
    }

    #[cfg(feature = "xr-emulator")]
    pub(in crate::surface::desktop) fn emu_presenting(&self) -> bool {
        self.emu.is_some()
            && self.shared.presentation.xr_session_started()
            && self.shared.presentation.vr_active()
    }

    #[cfg(feature = "xr-emulator")]
    pub(in crate::surface::desktop) fn forward_emu_input(&self) -> bool {
        let Some(emu) = self.emu.as_ref() else {
            return false;
        };
        // Script playback owns input (x0122); F8 / F9 still handled above this path.
        !self.owns_input() && !emu.script_active.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(in crate::surface::desktop) fn refresh_window_title(&self) {
        if let Some(window) = self.window.as_ref() {
            window.set_title(self.window_title());
        }
    }

    pub(in crate::surface::desktop) fn sync_hotswitch_ui(&mut self) {
        let view_changed =
            hotswitch_flow::sync_hotswitch_ui_state(&mut self.ui, &self.shared, self.role);
        // Title depends on live|started|vr, not only owns_input — refresh with UI sync.
        self.refresh_window_title();
        if view_changed && self.ui.state.open {
            self.ui.rebuild();
        }
    }

    /// Map physical screen cursor → logical Dash canvas dp using the active viewport snapshot (s-975).
    ///
    /// Returns `None` while suspended (0-size) or while a resize/DPI update is pending commit so
    /// stale layout geometry cannot receive hits.
    pub(in crate::surface::desktop) fn dash_pointer_from_cursor(&self) -> Option<(f32, f32)> {
        if self.gpu.is_none() || self.viewport.is_suspended() || self.viewport.has_pending_update()
        {
            return None;
        }
        self.viewport
            .active()
            .physical_to_logical(self.cursor.0 as f32, self.cursor.1 as f32)
    }

    pub(in crate::surface::desktop) fn ime_commit_echo_window() -> std::time::Duration {
        std::time::Duration::from_millis(100)
    }

    /// True when KeyEvent::text echoes a recent `Ime::Commit` (Commit→KeyEvent only).
    ///
    /// Note is **Commit-only** — never record on KeyEvent accept (would drop `"book"`'s
    /// second `o` / repeated chars as false self-duplicates).
    pub(in crate::surface::desktop) fn take_ime_commit_echo(&mut self, text: &str) -> bool {
        let Some((sup, at)) = self.ime_suppress_key_text.as_ref() else {
            return false;
        };
        if at.elapsed() > Self::ime_commit_echo_window() {
            self.ime_suppress_key_text = None;
            return false;
        }
        if sup == text {
            self.ime_suppress_key_text = None;
            true
        } else {
            false
        }
    }

    pub(in crate::surface::desktop) fn note_ime_commit_echo(&mut self, text: &str) {
        let now = std::time::Instant::now();
        self.ime_suppress_key_text = Some((text.to_string(), now));
        if !text.is_empty() {
            self.ime_suppress_enter_at = Some(now);
        }
    }

    /// One-shot guard for an Enter KeyEvent echoing immediately after `Ime::Commit` (s-978).
    pub(in crate::surface::desktop) fn take_ime_commit_enter_suppress(&mut self) -> bool {
        take_ime_commit_enter_suppress_slot(
            &mut self.ime_suppress_enter_at,
            std::time::Instant::now(),
            Self::ime_commit_echo_window(),
        )
    }

    /// Fires when Desktop gains/loses Intent ownership (READY edge or vr_active).
    pub(in crate::surface::desktop) fn on_input_ownership_edge(&mut self) {
        let owns = self.owns_input();
        if owns == self.last_owns_input {
            return;
        }
        self.last_owns_input = owns;
        self.refresh_window_title();
        // Ownership edge: drop look / Grab and zero shared Intent (no ghost WASD/stick).
        self.clear_grab_attach(false);
        self.hud_toast.clear();
        self.grab_down = false;
        self.keys_down.clear();
        self.cancel_garden_laser_grab();
        self.garden_locomotion.pause_clock();
        // Held PTT must not survive Desktop↔XR ownership flips (x0152 Phase 2).
        self.shared.voice.control.release_ptt();
        self.ui.clear_pointer();
        self.shared.clear_move_intent();
        #[cfg(feature = "xr-emulator")]
        if let Some(emu) = self.emu.as_ref() {
            // Script owns the sample series (x0122) — do not wipe mid-playback on
            // presence / F8 ownership edges (would break determinism).
            let script = emu.script_active.load(std::sync::atomic::Ordering::SeqCst);
            if !script {
                if let Ok(mut input) = emu.input.lock() {
                    // Drop sticky W/LMB/etc. across F8 so release on the other side cannot miss.
                    input.clear_held_controls();
                }
            }
        }
        if owns {
            self.set_look_capture(false);
            log::info!("hotswitch: Desktop took input ownership");
        } else {
            #[cfg(feature = "xr-emulator")]
            if self.emu.is_some() {
                // Emulator owns look immediately after READY / F8 back to XR.
                self.set_look_capture(true);
                log::info!("hotswitch: Desktop yielded to XR Emulator (look capture on)");
            } else {
                self.set_look_capture(false);
                log::info!("hotswitch: Desktop cleared Intent / yielded to VR");
            }
            #[cfg(not(feature = "xr-emulator"))]
            {
                self.set_look_capture(false);
                log::info!("hotswitch: Desktop cleared Intent / yielded to VR");
            }
        }
    }

    /// XR-requested leave / rejoin / host shutdown (Desktop is the Zenoh owner · x00d5).
    /// Safe from `about_to_wait` (no Dash form pull required).
    pub(in crate::surface::desktop) fn poll_presentation_requests(&mut self) {
        hotswitch_flow::poll_presentation_requests(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
            session_flow::RoomBindDefer {
                pending: &mut self.pending_room_bind,
                painted: &mut self.room_bind_progress_painted,
            },
            &mut self.session_async,
        );
        self.sync_garden_handoff();
    }

    /// XR Step1 / Login / Register — call only after [`SystemUi::pull_dash_logic`] (Redraw).
    pub(in crate::surface::desktop) fn poll_presentation_auth_requests(&mut self) {
        hotswitch_flow::poll_presentation_auth_requests(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
            &mut self.session_async,
        );
        self.sync_garden_handoff();
    }

    pub(in crate::surface::desktop) fn toggle_hotswitch_manual(&mut self) {
        if hotswitch_flow::toggle_hotswitch_manual(self.role, &self.shared) {
            self.on_input_ownership_edge();
        }
    }

    /// x0068: Token refresh installed new mTLS PEMs → reopen Zenoh while joined.
    pub(in crate::surface::desktop) fn poll_mtls_reopen(&mut self) {
        session_flow::poll_mtls_reopen(
            &self.shared,
            &mut self.zenoh,
            &mut self.session_async,
            self.pending_room_bind.is_some(),
        );
    }

    /// XR Inventory ops queued on SharedState (x007f). Desktop owns HTTP/Zenoh.
    pub(in crate::surface::desktop) fn drain_inventory_peer_actions(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) {
        let pending_undo = self
            .shared
            .undo_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for kind in pending_undo {
            let is_undo = matches!(kind, alchemy_client_core::undo_stack::UndoFlightKind::Undo);
            if let Some(ref zenoh) = self.zenoh {
                let res = if is_undo {
                    crate::spatial_lens::inspector_edit::publish_undo(&self.shared, zenoh)
                } else {
                    crate::spatial_lens::inspector_edit::publish_redo(&self.shared, zenoh)
                };
                if let Ok(mut st) = self.shared.undo_status.lock() {
                    *st = Some(match res {
                        Ok(msg) => msg.to_string(),
                        Err(err) => {
                            log::warn!("XR context radial undo/redo failed: {err}");
                            "Undo/Redo send failed".to_string()
                        }
                    });
                }
            } else if let Ok(mut st) = self.shared.undo_status.lock() {
                *st = Some("Undo/Redo needs Live session".to_string());
            }
        }
        let pending_dup = self
            .shared
            .duplicate_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for eid in pending_dup {
            if let Some(ref zenoh) = self.zenoh {
                let res = crate::spatial_lens::inspector_edit::publish_duplicate_entity(
                    &self.shared,
                    zenoh,
                    eid,
                    [0.6, 0.0, 0.0],
                );
                if let Ok(mut st) = self.shared.undo_status.lock() {
                    *st = Some(match res {
                        Ok(_) => "Duplicate sent".to_string(),
                        Err(err) => {
                            log::warn!("XR context radial duplicate failed entity_id={eid}: {err}");
                            "Duplicate send failed".to_string()
                        }
                    });
                }
            } else if let Ok(mut st) = self.shared.undo_status.lock() {
                *st = Some("Duplicate needs Live session".to_string());
            }
        }
        let pending_lens_cmds = self
            .shared
            .spatial_lens_commands
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for cmd in pending_lens_cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        for target_eid in self.shared.avatar_wear.drain_requests() {
            self.handle_context_avatar_wear(target_eid);
        }
        self.drain_avatar_wear_status();
        if let Some(ref zenoh) = self.zenoh {
            crate::avatar_wear::maybe_start_equipped_avatar_restore(&self.shared, zenoh);
        }
        let pending_radial_cmds = self
            .shared
            .context_radial_commands
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if let Some(ref zenoh) = self.zenoh {
            for cmd in pending_radial_cmds {
                crate::context_radial::apply_shared_context_radial_command(
                    &self.shared,
                    zenoh,
                    cmd,
                );
            }
        }
        // s-717: after parent-create Reparent accepts, select the new Empty parent.
        if let Ok(mut slot) = self.shared.pending_hierarchy_select.lock() {
            if let Some(eid) = slot.take() {
                if eid != 0 {
                    self.lens.state.select_entity(eid, &self.shared.epoch);
                    self.lens.state.hierarchy_root_open = true;
                }
            }
        }
        let pending = match self.shared.inventory_peer_actions.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => {
                log::warn!("inventory_peer_actions lock poisoned — XR queue dropped");
                Vec::new()
            }
        };
        for req in pending {
            let action = match inventory_flow::apply_inventory_peer_request(
                &mut self.ui,
                &self.shared,
                &req,
            ) {
                Some(a) => a,
                None => continue,
            };
            self.dispatch_ui_action(action, event_loop);
        }
    }

    /// XR Worlds / Join / Kick ops queued on SharedState (x0124). Desktop owns HTTP/Zenoh.
    pub(in crate::surface::desktop) fn drain_worlds_peer_actions(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) {
        let pending = match self.shared.worlds_peer_actions.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => {
                log::warn!("worlds_peer_actions lock poisoned — XR queue dropped");
                Vec::new()
            }
        };
        for req in pending {
            let action =
                match session_flow::apply_worlds_peer_request(&mut self.ui, &self.shared, &req) {
                    Some(a) => a,
                    None => continue,
                };
            self.dispatch_ui_action(action, event_loop);
        }
    }

    /// Non-blocking poll of Auth worker (x002e). Safe to call every frame.
    /// Drains `EnterProgress` without clearing the job; finals clear it.
    pub(in crate::surface::desktop) fn poll_auth_job(&mut self) {
        let garden = &mut self.garden;
        let garden_handoff = &mut self.garden_handoff;
        let mut boot_restore_effect = None;
        session_flow::poll_auth_job(
            &mut self.ui,
            &self.shared,
            &mut self.auth_job,
            &mut self.affiliation_job,
            RoomBindDefer {
                pending: &mut self.pending_room_bind,
                painted: &mut self.room_bind_progress_painted,
            },
            || {
                boot_restore_effect = Some(garden_handoff.apply_event(
                    crate::gateway_scene::GardenHandoffEvent::BootRestoreSucceeded,
                    garden,
                ));
            },
        );
        if let Some(effect) = boot_restore_effect {
            self.apply_garden_handoff_effect(effect);
        }
        self.sync_garden_handoff();
        if !self.garden_input_gate().allows_any_interaction() {
            self.cancel_garden_laser_grab();
            self.garden.clear_transient();
        }
    }
}

/// Pure one-shot Enter echo suppression window helper for Desktop `Ime::Commit` (s-978).
fn take_ime_commit_enter_suppress_slot(
    slot: &mut Option<std::time::Instant>,
    now: std::time::Instant,
    window: std::time::Duration,
) -> bool {
    let Some(at) = slot.take() else {
        return false;
    };
    now.saturating_duration_since(at) <= window
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn ime_commit_enter_suppress_is_one_shot_within_window() {
        let window = Duration::from_millis(100);
        let t0 = Instant::now();
        let mut slot = Some(t0);

        // Immediate Enter echo after Ime::Commit is suppressed once.
        assert!(take_ime_commit_enter_suppress_slot(
            &mut slot,
            t0 + Duration::from_millis(20),
            window
        ));
        assert!(slot.is_none());
        // Subsequent intentional Enter is NOT suppressed.
        assert!(!take_ime_commit_enter_suppress_slot(
            &mut slot,
            t0 + Duration::from_millis(30),
            window
        ));

        // Expired Commit note does not suppress a later Enter.
        let mut expired = Some(t0);
        assert!(!take_ime_commit_enter_suppress_slot(
            &mut expired,
            t0 + Duration::from_millis(150),
            window
        ));
        assert!(expired.is_none());
    }
}
