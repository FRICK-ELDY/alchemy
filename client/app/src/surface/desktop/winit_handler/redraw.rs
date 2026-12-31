//! Desktop `WindowEvent::RedrawRequested` per-frame update and render submission.
//!
//! Guarantees: polls UI/session/hotswitch/IME state, freezes a single `FrameViewPair` per frame,
//! updates Spatial Lens / Context / World UI hover / HUD overlays, and submits to `DesktopGpu`.
//! Non-guarantees: wgpu pipeline internals (see `gpu.rs`).

#[cfg(feature = "xr-emulator")]
use std::sync::Arc;

use winit::event_loop::ActiveEventLoop;

use crate::spatial_lens::FrameViewPair;
use crate::system_ui::UiAction;

use crate::surface::desktop::{session_flow, App};

impl App {
    /// Synchronize bounded lazy catalog thumbnails with the active session boundary and visible rows (s-992).
    fn sync_catalog_thumbnails(&mut self) {
        let assets_url = self.shared.get_assets_url();
        let world_url = self.shared.get_world_url();
        let logged_in = self.ui.state.connection.home_logged_in_as.as_deref();
        let scope_matches = match (logged_in, self.last_thumb_scope.as_ref()) {
            (None, None) => true,
            (Some(u), Some((lu, la, lw))) => u == lu && assets_url == *la && world_url == *lw,
            _ => false,
        };

        if !scope_matches {
            // Do not pre-clear `worlds_thumbnail_uvs` here; let `apply_to_dash_state` below
            // observe the non-empty -> empty diff and trigger `self.ui.rebuild()` reliably.
            self.catalog_thumbnails.clear_for_boundary_change();
            self.last_thumb_scope =
                logged_in.map(|u| (u.to_string(), assets_url.clone(), world_url));
        }

        let _ = self.catalog_thumbnails.poll_completed();

        let allow_fetch = self.ui.main_hub_catalog_visible()
            && self.ui.state.connection.home_logged_in_as.is_some()
            && self.ui.state.room.worlds_catalog_state
                == crate::system_ui::WorldsCatalogState::Ready
            && self.shared.check_assets_bearer_allowed(&assets_url).is_ok();

        if allow_fetch {
            let access_token = self
                .shared
                .auth
                .lock()
                .ok()
                .and_then(|g| g.access_token.clone());
            let visible = if self.ui.state.main_hub_tab == crate::system_ui::MainHubTab::Organizing
                && self.ui.state.server_operator
            {
                crate::system_ui::DashState::WORLDS_ORGANIZING_VISIBLE_ROWS
            } else {
                crate::system_ui::DashState::worlds_catalog_visible_rows(
                    self.ui.state.worlds_catalog_list_h(),
                )
            };
            let max_scroll = self
                .ui
                .state
                .room
                .worlds_rooms
                .len()
                .saturating_sub(visible);
            let start = self.ui.state.room.worlds_catalog_scroll.min(max_scroll);
            let end = (start + visible).min(self.ui.state.room.worlds_rooms.len());
            self.catalog_thumbnails.sync_visible_rows(
                &self.shared,
                &self.ui.state.room.worlds_rooms[start..end],
                &assets_url,
                access_token.as_deref(),
                true,
            );
        }

        if self
            .catalog_thumbnails
            .apply_to_dash_state(&mut self.ui.state.room)
        {
            self.ui.rebuild();
        }
    }

    pub(super) fn handle_redraw_requested(&mut self, event_loop: &ActiveEventLoop) {
        if !self.commit_pending_viewport_for_frame() {
            return;
        }
        let viewport = self.viewport.active();
        self.ui.pull_dash_logic(&self.shared);
        let reduced_motion = self.ui.state.reduced_motion
            || crate::surface::desktop::run::env_reduced_motion_enabled();
        self.garden
            .set_reduced_motion(reduced_motion, std::time::Instant::now());
        if self.ui.pull_voice(&self.shared) {
            self.ui.rebuild();
        }
        session_flow::tick_worlds_session_ui(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
            &mut self.waiting_session_job,
            &mut self.session_async,
        );
        self.on_input_ownership_edge();
        self.refresh_window_title();
        self.sync_hotswitch_ui();
        self.poll_presentation_requests();
        // After pull_dash_logic above — never from about_to_wait (stale operator/host).
        self.poll_presentation_auth_requests();
        self.poll_auth_job();
        self.sync_catalog_thumbnails();
        self.sync_garden_handoff();
        // LoginOk / RegisterOk clear editable focus without a key/pointer event.
        self.sync_ime_allowed();
        self.poll_ime_bridge();
        self.drain_inventory_peer_actions(event_loop);
        self.drain_worlds_peer_actions(event_loop);
        self.poll_session_worker();
        self.poll_mtls_reopen();
        // Freeze display α/PrevCurr and SceneStore once per frame (S7 single FrameViewPair).
        self.shared.begin_display_frame();
        let frame_pair = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        self.tools.sync_from_scene(&frame_pair.scene);
        self.dual_editor.sync_from_scene(&frame_pair.scene);
        // Lens hit before Grab so panel look blocks world pick this frame.
        self.tick_spatial_lens(&frame_pair);
        if self.owns_input() {
            self.maintain_look_capture();
            self.rebuild_intent();
        } else {
            #[cfg(feature = "xr-emulator")]
            if self.forward_emu_input() {
                if !self.look_captured {
                    self.set_look_capture(true);
                }
            } else if self.look_captured {
                self.set_look_capture(false);
            }
            #[cfg(not(feature = "xr-emulator"))]
            if self.look_captured {
                self.set_look_capture(false);
            }
        }
        if let Some(action) = self.tick_context_radial(true) {
            match action {
                UiAction::GrabRadialSave(eid) => self.handle_context_save(eid),
                UiAction::GrabRadialDuplicate(eid) => self.handle_context_duplicate(eid),
                other => self.dispatch_ui_action(other, event_loop),
            }
        }
        // Mirror while VR-active is intentional (non-guarantee GPU cost).
        // Emulator path blits SBS instead of world mirror.
        let (highlight, world_hit_t) = if self.owns_input() {
            self.aim_highlight_and_hit()
        } else {
            (None, None)
        };
        let context_board = self.context_board;
        #[cfg(feature = "xr-emulator")]
        let emu_sbs_holder: Option<Arc<crate::surface::xr_emu::EmuFrameSlot>> =
            if self.emu_presenting() {
                self.emu
                    .as_ref()
                    .and_then(|e| e.frames.lock().ok().and_then(|g| g.clone()))
            } else {
                None
            };
        let now = std::time::Instant::now();
        let owns_input = self.owns_input();
        let local_sub = self
            .shared
            .auth
            .lock()
            .ok()
            .and_then(|g| g.local_sub.clone());
        if self.dual_editor.drag_wire.is_some() {
            if let Some(ray) = self.context_aim_ray() {
                let pose_source = crate::dual_editor::PoseSource::Shared {
                    shared: &self.shared,
                    display: frame_pair.display.as_deref(),
                };
                self.dual_editor
                    .update_wire_drag(&frame_pair.scene, pose_source, ray);
            }
        }
        let world_ui_eligible =
            crate::world_ui::world_ui_allows_interaction(crate::world_ui::WorldUiGateInput {
                owns_input,
                dash_open: self.ui.state.open,
                context_radial_open: self.context_radial.open,
                pointer_available: self.look_captured,
                higher_priority_ui_active: self.lens.hit_t().is_some()
                    || self.lens.gizmo.captures_pointer()
                    || self.lens.is_holding_ref()
                    || self.dual_editor.is_active(),
                held_grab_active: self.held_grab.is_some(),
            });
        // Refresh cached canvas poses against current-frame Grab prediction before hit-testing (s-885).
        // Use the same render camera position as `gpu.rs` so LOD hysteresis stays consistent in TPS.
        let (eye_pose, look) = self.eye_and_look();
        let cam_pos =
            crate::scene::desktop_camera_position(eye_pose.position(), look, self.desktop_pov);
        self.world_ui.sync_poses(
            crate::world_ui::UixPoseSource::Shared {
                shared: &self.shared,
                display: frame_pair.display.as_deref(),
            },
            Some(cam_pos),
        );
        if world_ui_eligible {
            if let Some(ray) = self.context_aim_ray() {
                // Cancel drag fail-closed if the target Canvas despawned or became non-interactable.
                let mut active_drag_tip: Option<(alchemy_shared_sim::EntityId, f32, [f32; 2])> =
                    None;
                if self.primary_down && self.world_ui_volatile.is_dragging() {
                    if let Some(canvas_eid) = self.world_ui_volatile.active_drag_canvas() {
                        if !crate::world_ui::has_interactable_canvas_for_user(
                            self.world_ui.canvases(),
                            canvas_eid,
                            &frame_pair.scene,
                            local_sub.as_deref(),
                        ) {
                            self.world_ui_volatile.cancel_drags();
                        } else if let Some((t, uv)) = crate::world_ui::pick_world_ui_canvas_uv(
                            ray,
                            self.world_ui.canvases(),
                            canvas_eid,
                        ) {
                            let _ = self.world_ui_volatile.update_slider_drag(uv);
                            let _ = self.world_ui_volatile.update_scroll_drag(uv);
                            active_drag_tip = Some((canvas_eid, t, uv));
                        }
                    }
                }
                if let Some((canvas_eid, t, uv)) = active_drag_tip {
                    // Preserve Slider cursor & canvas tip distance while dragging even outside widget rect.
                    self.world_ui_hit = Some(crate::world_ui::WorldUiHit {
                        canvas_entity_id: canvas_eid,
                        entity_id: canvas_eid,
                        component_id: 0,
                        rect: Default::default(),
                        kind: crate::world_ui::WorldUiWidgetKind::InteractionBlock {
                            cursor_kind: crate::spatial_lens::LaserCursorKind::Slider,
                        },
                        scroll_parent: None,
                        t,
                        canvas_uv: uv,
                    });
                } else {
                    self.world_ui_hit = crate::world_ui::pick_world_ui_widget_for_user(
                        ray,
                        self.world_ui.canvases(),
                        &frame_pair.scene,
                        local_sub.as_deref(),
                    )
                    .filter(|h| {
                        !crate::world_ui::world_ui_occluded_by_world_hit(
                            &frame_pair.scene,
                            h.canvas_entity_id,
                            h.t,
                            highlight,
                            world_hit_t,
                        )
                    });
                }
            } else {
                self.world_ui_hit = None;
            }
            let hovered = self.world_ui_hit.map(|h| h.component_id);
            self.world_ui_hover = crate::world_ui::WorldUiHoverState {
                hovered_widget: hovered,
                pressed_widget: self.primary_down.then_some(hovered).flatten(),
            };
        } else {
            self.world_ui_hit = None;
            self.world_ui_hover = crate::world_ui::WorldUiHoverState::default();
            if self.world_ui_volatile.is_dragging() {
                self.world_ui_volatile.cancel_drags();
            }
        }
        self.tick_garden_locomotion(now);
        let (garden_input, garden_interactive) = self.build_garden_frame_input(now);
        let garden_prefs = self.garden_quality_prefs();
        let laser_draw = self.desktop_laser_draw(highlight, world_hit_t);
        let hud_toast_layout = owns_input
            .then(|| {
                self.hud_toast
                    .layout_at(now, viewport.canvas_w, viewport.canvas_h)
            })
            .flatten();
        let hud_help_eligible = !self.ui.state.open
            && !self.context_radial.open
            && owns_input
            && self.ui.state.show_desktop_hud_help
            && self.keys_down.is_empty()
            && !self.primary_down
            && !self.grab_down
            && !self.garden_laser_grab.is_grabbing();
        let hud_help_layout =
            self.hud_help
                .layout_at(hud_help_eligible, now, viewport.canvas_w, viewport.canvas_h);
        // Re-sync shared SceneInspector Slot pose after `rebuild_intent()` updated current-frame
        // Grab prediction so GPU packing renders with zero 1-frame lag (s-886).
        if let Some(cmd) =
            self.lens
                .sync_shared_slot_from_scene(&self.shared, &frame_pair, glam::Mat4::IDENTITY)
        {
            if let Ok(mut q) = self.shared.spatial_lens_commands.lock() {
                q.push(cmd);
            }
        }
        // Sync shared NodeBrowser Slot pose after Grab prediction updated this frame (s-1059).
        self.node_browser.sync_from_scene(
            &self.shared,
            &frame_pair.scene,
            frame_pair.display.as_deref(),
            glam::Mat4::IDENTITY,
        );
        if self.lens.is_visible() {
            self.dash_pack.begin_boards_tier2_frame();
            self.lens.repack_with_tier2(
                &self.shared,
                &frame_pair,
                &mut self.dash_pack.tier2_boards,
            );
        }
        let show_context_radial = self.context_radial.open && !self.ui.state.open;
        let shared_radial_live = show_context_radial
            && crate::context_radial::has_live_shared_context_radial(
                &frame_pair.scene,
                local_sub.as_deref(),
            );
        if shared_radial_live {
            let hovered = crate::context_radial::resolve_owned_hover_button_cid(
                &frame_pair.scene,
                local_sub.as_deref(),
                self.context_radial.hover,
            );
            self.world_ui_hover = crate::world_ui::WorldUiHoverState {
                hovered_widget: hovered,
                pressed_widget: self.primary_down.then_some(hovered).flatten(),
            };
        }
        let show_local_context_fallback = show_context_radial && !shared_radial_live;
        #[cfg(feature = "ai-experimental")]
        let ai_preview_gizmo_mesh = self.ai_consent.preview_box_row_gizmo_mesh();
        let active_gizmo_mesh = self
            .gizmo_mesh_visible
            .then(|| self.lens.gizmo.cached_mesh())
            .flatten();
        #[cfg(feature = "ai-experimental")]
        let active_gizmo_mesh = ai_preview_gizmo_mesh.or(active_gizmo_mesh);
        let t_render = std::time::Instant::now();
        let (rendered, drew_garden, scenery_commit) = {
            let garden_scenery_frame = self.garden_scenery.tick_and_plan_frame(
                &mut self.garden_handoff,
                garden_prefs,
                now,
            );
            let commit_token = garden_scenery_frame.commit_token;
            if let Some(gpu) = self.gpu.as_mut() {
                let (thumb_clear, thumb_dirty) = self.catalog_thumbnails.take_gpu_updates();
                gpu.apply_thumbnail_updates(thumb_clear, &thumb_dirty);
                #[cfg(feature = "xr-emulator")]
                let emu_sbs = emu_sbs_holder.as_ref().and_then(|f| f.latest_sbs_view());
                match gpu.render(
                    &mut self.ui,
                    &self.shared,
                    viewport,
                    garden_input,
                    &garden_scenery_frame,
                    highlight,
                    &frame_pair,
                    &self.lens.state,
                    &self.lens.headers,
                    &self.lens.prims,
                    &mut self.dash_pack,
                    &mut self.world_ui,
                    self.world_ui_hover,
                    &self.world_ui_volatile,
                    &self.dual_editor,
                    &mut self.node_browser,
                    show_local_context_fallback
                        .then_some((&mut self.context_uix, &self.context_radial)),
                    context_board,
                    hud_toast_layout,
                    hud_help_layout,
                    &mut self.ui_upload_headers,
                    &mut self.ui_upload_prims,
                    laser_draw,
                    active_gizmo_mesh,
                    self.desktop_pov,
                    #[cfg(feature = "xr-emulator")]
                    emu_sbs,
                ) {
                    Ok(drew_garden) => (true, drew_garden, commit_token),
                    Err(err) => {
                        log::error!("render failed: {err:#}");
                        (false, false, commit_token)
                    }
                }
            } else {
                (false, false, commit_token)
            }
        };
        if rendered && drew_garden {
            self.garden_scenery.commit_gpu_applied(scenery_commit);
        }
        if rendered {
            let ready_at = std::time::Instant::now();
            self.shared.boot_timing.record_span_at(
                crate::boot_timing::BootSpan::FirstRender,
                t_render,
                ready_at,
            );
            if drew_garden {
                if let Some(reaction_ms) = self.garden.complete_visual_change(ready_at) {
                    log::info!(
                        "gateway_scene_reaction: phase={:?} reaction_ms={reaction_ms:.3}",
                        self.garden.phase()
                    );
                }
                if garden_interactive {
                    self.shared.boot_timing.mark_touch_ready_at(ready_at);
                }
            }
            if self.ui.state.open
                && owns_input
                && self.shared.boot_timing.mark_menu_ready_at(ready_at)
            {
                self.shared.boot_timing.emit_summary_once();
                if crate::boot_timing::BootTiming::exit_after_menu_enabled() {
                    event_loop.exit();
                    return;
                }
            }
        }
        // Only after a successful paint — never skip the Binding frame on gpu miss/fail.
        if rendered && self.pending_room_bind.is_some() {
            self.room_bind_progress_painted = true;
        }
        self.ui.push_dash_logic(&self.shared);
        // After context / UI actions that may change focus this frame.
        self.sync_ime_allowed();
        if let Some(interval) = self.frame_interval {
            self.next_redraw_at = Some(std::time::Instant::now() + interval);
        } else if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}
