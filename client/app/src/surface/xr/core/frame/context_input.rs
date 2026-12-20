//! Context button edges, Safe Mode panic chord (x0152 Phase 3), and Hold-to-talk PTT
//! (x0152 Phase 2) for [`XrFrameCore`].
//!
//! Guarantees: Safe Mode chord suppresses radial open and forces mic OFF; Hold PTT reserves
//! the right context button and requires a fresh rising edge.
//! Non-guarantees: Context Radial item dispatch or pointer stickiness (see [`super::context_step`]).

use glam::{Quat, Vec3};

use super::super::super::sample::XrInputSample;
use super::super::laser::snap_and_freeze_context;
use super::super::{XrFrameCore, CONTEXT_AIM_PENDING_FRAMES};
use crate::context_radial::HandSide;
use crate::scene::SharedState;

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_context_buttons_and_voice(
        &mut self,
        input: &XrInputSample,
        head_orient: Quat,
        aim_left_pose: Option<(Vec3, Quat)>,
        aim_right_pose: Option<(Vec3, Quat)>,
        smooth_left: &mut Option<(Vec3, Quat)>,
        smooth_right: &mut Option<(Vec3, Quat)>,
        shared: &SharedState,
    ) {
        let ctx_l = input.context[0];
        let ctx_r = input.context[1];
        // Safe Mode panic chord (x0152 Phase 3): both context buttons while Dash is closed —
        // works without opening Dash. Edge on becoming both-held; skips radial open this frame.
        // Hold PTT is suppressed while the left button is held and on the chord frame. A brief
        // window remains if the right button is pressed first (PTT until left joins); exit/chord
        // still force mic OFF.
        let both_context = ctx_l && ctx_r;
        let was_both_context = self.context_was_down_l && self.context_was_down_r;
        let safe_mode_chord = !self.ui.state.open && both_context && !was_both_context;
        // Hold-to-talk on the right context button (x0152 Phase 2). When Hold is active the
        // right button is reserved for PTT and does not open the context radial. Edge-trigger
        // so switching into Hold while context is already down cannot start send without a
        // fresh press. Left held / panic chord suppress PTT (Safe Mode territory).
        let hold_talk = shared.voice.control.talk_mode() == crate::voice::control::TalkMode::Hold;
        if hold_talk {
            if ctx_l || safe_mode_chord {
                shared.voice.control.release_ptt();
            } else if ctx_r && !self.context_was_down_r {
                shared.voice.control.set_ptt_held(true);
            } else if !ctx_r {
                shared.voice.control.release_ptt();
            }
        }
        if safe_mode_chord {
            use crate::system_ui::voice_ui::{self, VoiceUiOp};
            voice_ui::apply_op(&shared.voice.control, VoiceUiOp::ToggleSafeMode, None);
        }
        if !self.ui.state.open && !safe_mode_chord {
            if ctx_l && !self.context_was_down_l {
                let same_hand_close =
                    self.context_radial.open && self.context_radial.owner == Some(HandSide::Left);
                if same_hand_close {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Left);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                } else if let Some(raw) = aim_left_pose {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Left);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut self.laser, HandSide::Left, raw, head_orient);
                    *smooth_left = Some(snapped);
                    self.context_board = Some(board);
                    self.context_leave_miss = 0;
                } else {
                    self.context_pending_anchor =
                        Some((HandSide::Left, CONTEXT_AIM_PENDING_FRAMES));
                }
            }
            if ctx_r && !self.context_was_down_r && !hold_talk {
                let same_hand_close =
                    self.context_radial.open && self.context_radial.owner == Some(HandSide::Right);
                if same_hand_close {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Right);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                } else if let Some(raw) = aim_right_pose {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Right);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut self.laser, HandSide::Right, raw, head_orient);
                    *smooth_right = Some(snapped);
                    self.context_board = Some(board);
                    self.context_leave_miss = 0;
                } else {
                    self.context_pending_anchor =
                        Some((HandSide::Right, CONTEXT_AIM_PENDING_FRAMES));
                }
            }

            if let Some((hand, frames_left)) = self.context_pending_anchor {
                let aim = match hand {
                    HandSide::Left => aim_left_pose,
                    HandSide::Right => aim_right_pose,
                };
                if let Some(raw) = aim {
                    let same_hand_close =
                        self.context_radial.open && self.context_radial.owner == Some(hand);
                    if !same_hand_close {
                        let _ = self.context_radial.toggle_or_reanchor(hand);
                        let (board, snapped) =
                            snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => *smooth_left = Some(snapped),
                            HandSide::Right => *smooth_right = Some(snapped),
                        }
                        self.context_board = Some(board);
                        self.context_leave_miss = 0;
                    }
                    self.context_pending_anchor = None;
                } else if frames_left == 0 {
                    self.context_pending_anchor = None;
                } else {
                    self.context_pending_anchor = Some((hand, frames_left - 1));
                }
            }
        } else {
            self.context_pending_anchor = None;
        }
        self.context_was_down_l = ctx_l;
        self.context_was_down_r = ctx_r;
    }
}
