//! Desktop keyboard input handling (shortcuts, text input, Gizmo/Lens keys, PTT/SafeMode).
//!
//! Guarantees: routes physical key transitions and text commits respecting Dash/Lens text focus,
//! IME echo suppression, Companion XR emulator forwarding, and shortcut chords.
//! Non-guarantees: mouse/wheel handling or wgpu rendering.

use winit::event::{ElementState, KeyEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{KeyCode, PhysicalKey};

use crate::scene::DesktopPov;
use crate::surface::hotswitch::DesktopRole;
use crate::system_ui::UiAction;

use super::hotkeys::{
    apply_desktop_gizmo_shortcut, dispatch_desktop_code_editor_key, resolve_desktop_gizmo_shortcut,
    resolve_desktop_tool_hotkey, DesktopGizmoShortcutContext, DesktopToolHotkeyAction,
    DesktopToolHotkeyContext,
};
use crate::surface::desktop::grab_laser::{
    escape_toggles_dash, has_any_modifier, is_shortcut_chord,
};
use crate::surface::desktop::App;

impl App {
    pub(super) fn handle_keyboard_input(
        &mut self,
        event: KeyEvent,
        is_synthetic: bool,
        event_loop: &ActiveEventLoop,
    ) {
        if self.viewport.is_suspended() {
            return;
        }
        let pressed = event.state == ElementState::Pressed;
        #[cfg(feature = "xr-emulator")]
        let desktop_input_active = self.owns_input() || self.forward_emu_input();
        #[cfg(not(feature = "xr-emulator"))]
        let desktop_input_active = self.owns_input();
        if pressed && !is_synthetic && !event.repeat && desktop_input_active {
            self.shared
                .boot_timing
                .mark_first_input(crate::boot_timing::BootInputKind::Keyboard);
        }
        if !is_synthetic && !self.ui.state.open {
            self.hud_help.note_activity(std::time::Instant::now());
        }
        let physical_code = match event.physical_key {
            PhysicalKey::Code(code) => {
                if pressed {
                    self.keys_down.insert(code);
                } else {
                    self.keys_down.remove(&code);
                }
                Some(code)
            }
            _ => None,
        };
        let shortcut_chord = is_shortcut_chord(self.modifiers, &self.keys_down);
        let mut space_consumed = false;
        if let Some(code) = physical_code {
            // Safe Mode (x0152 Phase 3): F6 works with Dash closed (panic without Voice panel).
            // Ignore synthetic focus-restore presses (same as Escape). Text focus must not
            // block a panic key (F6 is not a character).
            if pressed
                && !event.repeat
                && !is_synthetic
                && code == KeyCode::F6
                && self.owns_input()
                && !shortcut_chord
            {
                use crate::system_ui::voice_ui::{self, VoiceUiOp};
                voice_ui::apply_op(&self.shared.voice.control, VoiceUiOp::ToggleSafeMode, None);
            }
            // World-space UIX TextField editing takes priority over world shortcuts & Escape (s-1119).
            if self.owns_input()
                && !is_synthetic
                && !self.lens.is_editing_text()
                && self.try_handle_world_ui_text_field_key(
                    code,
                    pressed,
                    shortcut_chord,
                    event.text.as_deref(),
                )
            {
                return;
            }
            // Half-speed toggle (s-694 / s-1027): Z edge; ignore while typing / synthetic / chords.
            let garden_exploring = self.garden_exploration_active();
            if pressed
                && !event.repeat
                && !is_synthetic
                && code == KeyCode::KeyZ
                && self.owns_input()
                && !shortcut_chord
                && !self.ui.accepts_text_input()
                && !self.lens.is_editing_text()
            {
                if garden_exploring {
                    let on = self.garden_locomotion.toggle_half_speed();
                    log::info!("garden half-speed {}", if on { "ON" } else { "OFF" });
                } else if !self.ui.state.open {
                    self.half_speed = !self.half_speed;
                    log::info!(
                        "desktop half-speed {}",
                        if self.half_speed { "ON" } else { "OFF" }
                    );
                }
            }
            // POV toggle (s-700): F5 edge; Grab/WASD stay first-person eye (disabled in local garden).
            if pressed
                && !event.repeat
                && !is_synthetic
                && code == KeyCode::F5
                && self.owns_input()
                && !shortcut_chord
                && !garden_exploring
            {
                self.desktop_pov = match self.desktop_pov {
                    DesktopPov::FirstPerson => DesktopPov::ThirdPerson,
                    DesktopPov::ThirdPerson => DesktopPov::FirstPerson,
                };
                log::info!(
                    "desktop POV {}",
                    match self.desktop_pov {
                        DesktopPov::FirstPerson => "first-person",
                        DesktopPov::ThirdPerson => "third-person",
                    }
                );
            }
            // Talk binding (x0152): V while Dash is not accepting text (paste keeps V).
            // Hold: press unmute+approve, release clears. Toggle: edge ToggleMic.
            // Release always clears Hold so Ctrl/text-focus mid-press cannot stick transmit.
            if code == KeyCode::KeyV {
                if pressed
                    && self.owns_input()
                    && !shortcut_chord
                    && !self.ui.accepts_text_input()
                    && !self.lens.is_editing_text()
                    && !garden_exploring
                {
                    use crate::system_ui::voice_ui::{self, VoiceUiOp};
                    use crate::voice::control::TalkMode;
                    match self.shared.voice.control.talk_mode() {
                        // Ignore OS key-repeat: release_ptt from focus/device loss must
                        // not be undone by a repeat while V is still physically down.
                        TalkMode::Hold if !event.repeat => {
                            self.shared.voice.control.set_ptt_held(true);
                        }
                        TalkMode::Toggle if !event.repeat => {
                            voice_ui::apply_op(
                                &self.shared.voice.control,
                                VoiceUiOp::ToggleMic,
                                None,
                            );
                        }
                        TalkMode::Hold | TalkMode::Toggle => {}
                    }
                } else if !pressed {
                    self.shared.voice.control.release_ptt();
                }
            }
            if pressed && shortcut_chord && !event.repeat && self.ui.accepts_text_input() {
                // Ignore key-repeat: avoids redundant rebuilds on Ctrl+A and
                // duplicate clipboard appends on Ctrl+V (#362 / #432).
                match code {
                    KeyCode::KeyA => {
                        crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                        self.ui.on_select_all();
                    }
                    KeyCode::KeyV => {
                        if let Some(text) = crate::clipboard::read_text() {
                            crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                                &mut self.ui,
                                &self.shared,
                            );
                            self.ui.on_text_input(&text);
                        }
                    }
                    _ => {}
                }
            }
            // Name / Hierarchy-filter / Formula code editor capture (I-1 / P2-2 / s-1061):
            // consume key *presses* only. Releases fall through so held-key state still clears.
            if pressed
                && !is_synthetic
                && self.owns_input()
                && !self.ui.state.open
                && self.lens.is_editing_text()
            {
                let shift = self.modifiers.shift_key()
                    || self.keys_down.contains(&KeyCode::ShiftLeft)
                    || self.keys_down.contains(&KeyCode::ShiftRight);
                if self.lens.is_editing_formula_text() {
                    let text = event
                        .text
                        .as_deref()
                        .filter(|t| !self.take_ime_commit_echo(t));
                    dispatch_desktop_code_editor_key(
                        &mut self.lens,
                        code,
                        shortcut_chord,
                        shift,
                        event.repeat,
                        text,
                    );
                    self.sync_ime_allowed();
                    return;
                }
                if !shortcut_chord && self.lens.is_editing_hierarchy_filter() {
                    match code {
                        KeyCode::Enter | KeyCode::NumpadEnter => {
                            self.lens.finish_hierarchy_filter_edit();
                        }
                        KeyCode::Escape => {
                            self.lens.cancel_hierarchy_filter_edit();
                        }
                        KeyCode::Backspace => {
                            self.lens.on_backspace();
                        }
                        _ => {
                            if let Some(text) = event.text.as_deref() {
                                if !self.take_ime_commit_echo(text) {
                                    self.lens.on_text_input(text);
                                }
                            }
                        }
                    }
                    self.sync_ime_allowed();
                    return;
                } else if !shortcut_chord && self.lens.is_editing_name() {
                    match code {
                        KeyCode::Enter | KeyCode::NumpadEnter => {
                            if let Some(act) = self.lens.finish_name_edit() {
                                self.dispatch_inspector_action(act);
                            }
                        }
                        KeyCode::Escape => {
                            self.lens.cancel_name_edit();
                        }
                        KeyCode::Backspace => {
                            self.lens.on_backspace();
                        }
                        _ => {
                            if let Some(text) = event.text.as_deref() {
                                if !self.take_ime_commit_echo(text) {
                                    self.lens.on_text_input(text);
                                }
                            }
                        }
                    }
                    self.sync_ime_allowed();
                    return;
                }
            }
            if pressed && !event.repeat && code == KeyCode::F8 {
                self.toggle_hotswitch_manual();
                return;
            }
            #[cfg(feature = "xr-emulator")]
            if pressed && !event.repeat && code == KeyCode::F9 {
                if let Some(emu) = self.emu.as_ref() {
                    if self.shared.presentation.xr_session_started() {
                        emu.request_capture("f9");
                        log::info!("xr-emu: F9 capture requested");
                    }
                    return;
                }
            }
            #[cfg(feature = "xr-emulator")]
            if self.forward_emu_input() {
                // Skip OS key-repeat for edge toggles (Tab / 1 / 2); holds still update.
                let edge_only = matches!(code, KeyCode::Tab | KeyCode::Digit1 | KeyCode::Digit2);
                if !(edge_only && event.repeat) {
                    if let Some(emu) = self.emu.as_ref() {
                        if let Ok(mut input) = emu.input.lock() {
                            input.on_key(code, pressed);
                        }
                    }
                }
                return;
            }
            if pressed
                && !event.repeat
                && code == KeyCode::KeyI
                && !self.ui.state.open
                && !garden_exploring
            {
                if self
                    .tools
                    .is_equipped_kind(crate::tools::CommonToolKind::DevTool)
                {
                    self.open_inspector_for_dev_tool();
                } else {
                    self.toggle_spatial_lens();
                }
            }
            // Common Tools hotkeys (s-934 / s-1058): 1 = unequip, 2 = equip Dev Tool,
            // 3 = equip Flux Tool (always prioritized over Spatial Lens; legacy U toggle and
            // 1/2/3 Gizmo shortcuts removed).
            let any_modifier = has_any_modifier(self.modifiers, &self.keys_down);
            if !garden_exploring {
                if let Some(action) = resolve_desktop_tool_hotkey(
                    code,
                    DesktopToolHotkeyContext {
                        pressed,
                        repeat: event.repeat,
                        is_synthetic,
                        owns_input: self.owns_input(),
                        dash_open: self.ui.state.open,
                        dash_accepts_text: self.ui.accepts_text_input(),
                        lens_editing_text: self.lens.is_editing_text(),
                        any_modifier,
                    },
                ) {
                    match action {
                        DesktopToolHotkeyAction::Unequip => self.unequip_common_tool(),
                        DesktopToolHotkeyAction::Equip(kind) => self.equip_common_tool(kind),
                    }
                }
            }
            // Quick Open Inspector (R while Dev Tool equipped · s-701).
            if pressed
                && !event.repeat
                && !is_synthetic
                && code == KeyCode::KeyR
                && self.owns_input()
                && !shortcut_chord
                && !self.ui.state.open
                && !garden_exploring
                && !self.lens.is_editing_text()
                && self
                    .tools
                    .is_equipped_kind(crate::tools::CommonToolKind::DevTool)
            {
                self.open_inspector_for_dev_tool();
            }
            if pressed
                && !event.repeat
                && code == KeyCode::KeyF
                && self.lens.is_visible()
                && !self.ui.state.open
                && !garden_exploring
            {
                self.activate_spatial_lens_binding();
            }
            // S14 / s-934: Desktop 3D Gizmo shortcuts (X=World/Local, G=Snap; 1/2/3 removed).
            if !garden_exploring {
                if let Some(action) = resolve_desktop_gizmo_shortcut(
                    code,
                    DesktopGizmoShortcutContext {
                        pressed,
                        repeat: event.repeat,
                        is_synthetic,
                        owns_input: self.owns_input(),
                        lens_visible: self.lens.is_visible(),
                        dash_open: self.ui.state.open,
                        context_radial_open: self.context_radial.open,
                        lens_editing_text: self.lens.is_editing_text(),
                        any_modifier,
                    },
                ) {
                    apply_desktop_gizmo_shortcut(&mut self.lens.state, action);
                }
            }
            if escape_toggles_dash(pressed, event.repeat, is_synthetic) && code == KeyCode::Escape {
                if self.ui.close_gateway_prefs_panel() {
                    self.sync_ime_allowed();
                    log::info!("gateway display prefs closed (Esc)");
                } else if self.garden_laser_grab.is_grabbing() {
                    self.cancel_garden_laser_grab();
                } else if self.garden.is_dragging() {
                    self.garden.clear_pointer_hover();
                } else if self.lens.release_held_ref() {
                    self.grab_needs_release = true;
                    log::info!("spatial lens ref-grab cancelled (Esc)");
                } else if self.context_radial.open {
                    self.close_context_radial();
                    log::info!("context radial closed (Esc)");
                } else {
                    self.ui.toggle();
                    if self.ui.state.open {
                        self.release_look_for_dash();
                    } else {
                        self.ui.on_ime_disabled();
                    }
                    self.sync_ime_allowed();
                    log::info!("system_ui open={}", self.ui.state.open);
                }
            }
            if pressed
                && !event.repeat
                && code == KeyCode::KeyT
                && self.owns_input()
                && !self.ui.state.open
                && !garden_exploring
            {
                self.toggle_context_radial();
            }
            if self.try_handle_garden_key(code, pressed, event.repeat, is_synthetic, shortcut_chord)
            {
                return;
            }
            if pressed {
                match code {
                    KeyCode::Backspace
                        if self.ui.accepts_text_input() && self.ui.ime_preedit().is_empty() =>
                    {
                        crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                        self.ui.on_home_backspace();
                    }
                    KeyCode::Tab if self.ui.state.open && self.ui.ime_preedit().is_empty() => {
                        crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                        if self.modifiers.shift_key() {
                            self.ui.on_home_shift_tab_key();
                        } else {
                            self.ui.on_home_tab_key();
                        }
                    }
                    KeyCode::Space if !event.repeat && self.ui.has_space_activatable_focus() => {
                        space_consumed = true;
                        crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                        let action = self.ui.on_home_space_key();
                        if action != UiAction::None {
                            self.dispatch_ui_action(action, event_loop);
                        }
                    }
                    KeyCode::Enter | KeyCode::NumpadEnter
                        if !event.repeat && self.ui.state.open =>
                    {
                        // Never submit forms on IME composition Enter or its immediate Commit echo (s-978).
                        if !self.ui.ime_preedit().is_empty()
                            || self.take_ime_commit_enter_suppress()
                        {
                            // skip — IME owns this Enter
                        } else {
                            // Cancel before `on_home_enter` so local validation/confirmation notices
                            // (e.g. password mismatch, cleartext warning) are never clobbered by a
                            // late boot restore even when `action == UiAction::None`.
                            crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                                &mut self.ui,
                                &self.shared,
                            );
                            let action = self.ui.on_home_enter();
                            if action != UiAction::None {
                                self.dispatch_ui_action(action, event_loop);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if pressed && !space_consumed {
            if let Some(text) = event.text.as_ref() {
                if self.ui.accepts_text_input()
                    && !shortcut_chord
                    && text != "\u{8}"
                    && text != "\t"
                    && text != "\r"
                    && text != "\n"
                {
                    // Composing → skip. Commit echo → skip. Non-ASCII+IME → Commit SoT.
                    // Companion + IMM **open**: XR VK romanji must not ASCII-dump via
                    // KeyEvent (Preedit/Commit are SSoT). Companion + IMM **closed**:
                    // accept ASCII KeyEvent (ImeToggle OFF = Latin). Solo unchanged.
                    if !self.ui.ime_preedit().is_empty() {
                        // skip
                    } else if self.take_ime_commit_echo(text) {
                        // One-shot: consume Commit echo suppress (cleared here).
                    } else if self.role == DesktopRole::Companion
                        && self.ime_allowed_latched
                        && self.shared.ime_bridge.ime_open()
                    {
                        // skip — wait for Ime::Preedit / Ime::Commit
                    } else if self.ime_allowed_latched && !text.is_ascii() {
                        // skip — wait for Ime::Commit
                    } else {
                        crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                        self.ui.on_text_input(text);
                    }
                }
            }
        }
        // Tab / Enter / shell advances can grant focus without a click.
        if self.ui.state.open {
            self.sync_ime_allowed();
        }
        // Mid-frame Grab: `ensure_display_frame` reuses last Redraw freeze
        // (what is still on screen) until the next `begin_display_frame`.
        self.rebuild_intent();
    }
}
