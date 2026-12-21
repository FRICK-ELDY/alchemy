//! Interactive emulator input (keyboard / mouse → `XrInputSample`).
//!
//! Guarantees: Desktop forwards events only while `!owns_input` ∧ emulator ∧
//! no script; F8 stays on Desktop; hands follow head yaw/pitch with local
//! offsets. Script playback (x0122) mutates the same state on a virtual clock.
//! Non-guarantees: OpenXR conformance; E2E determinism with live mouse.

use glam::{Quat, Vec2, Vec3};
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::scene::CameraLook;
use crate::surface::xr::sample::{XrEyeView, XrInputSample};

const DEFAULT_HEAD_Y: f32 = 1.6;
const IPD: f32 = 0.064;
const HALF_FOV: f32 = std::f32::consts::FRAC_PI_4; // 90° symmetric
const LOOK_SENSITIVITY: f32 = 0.0025;
const PITCH_LIMIT: f32 = 1.54;
const DEFAULT_HAND_OFFSET_RIGHT: Vec3 = Vec3::new(0.22, -0.28, -0.42);
const DEFAULT_HAND_OFFSET_LEFT: Vec3 = Vec3::new(-0.22, -0.28, -0.42);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EmuTarget {
    #[default]
    Head,
    Right,
    Left,
}

impl EmuTarget {
    fn next(self) -> Self {
        match self {
            Self::Head => Self::Right,
            Self::Right => Self::Left,
            Self::Left => Self::Head,
        }
    }

    fn hand_index(self) -> Option<usize> {
        match self {
            Self::Head => None,
            Self::Right => Some(1),
            Self::Left => Some(0),
        }
    }
}

/// Mutable input state written by Desktop / script, sampled by `EmuBackend`.
#[derive(Debug)]
pub struct EmuInputState {
    pub target: EmuTarget,
    pub head_pos: Vec3,
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub hand_yaw: [f32; 2],
    pub hand_pitch: [f32; 2],
    pub hand_offset: [Vec3; 2],
    /// When set (script `stick`), overrides keyboard-derived sticks.
    pub script_stick: Option<[Vec2; 2]>,
    key_w: bool,
    key_a: bool,
    key_s: bool,
    key_d: bool,
    key_q: bool,
    key_e: bool,
    pub menu: bool,
    pub context: [bool; 2],
    pub select: bool,
    /// Per-hand values from script (`trigger` / `grab` actions).
    trigger: [f32; 2],
    grab: [f32; 2],
    /// Interactive mouse: applied to the *current* target hand at `fill_sample` time.
    trigger_down: bool,
    grab_down: bool,
}

impl Default for EmuInputState {
    fn default() -> Self {
        Self {
            target: EmuTarget::Head,
            head_pos: Vec3::new(0.0, DEFAULT_HEAD_Y, 0.0),
            head_yaw: 0.0,
            head_pitch: 0.0,
            hand_yaw: [0.0, 0.0],
            hand_pitch: [0.0, 0.0],
            hand_offset: [DEFAULT_HAND_OFFSET_LEFT, DEFAULT_HAND_OFFSET_RIGHT],
            script_stick: None,
            key_w: false,
            key_a: false,
            key_s: false,
            key_d: false,
            key_q: false,
            key_e: false,
            menu: false,
            context: [false, false],
            select: false,
            trigger: [0.0, 0.0],
            grab: [0.0, 0.0],
            trigger_down: false,
            grab_down: false,
        }
    }
}

impl EmuInputState {
    pub fn on_mouse_delta(&mut self, dx: f64, dy: f64) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        // Same yaw/pitch signs as Desktop `CameraLook::apply_mouse_delta`.
        match self.target {
            EmuTarget::Head => {
                let next = CameraLook {
                    yaw: self.head_yaw,
                    pitch: self.head_pitch,
                }
                .apply_mouse_delta(dx, dy, LOOK_SENSITIVITY, PITCH_LIMIT);
                self.head_yaw = next.yaw;
                self.head_pitch = next.pitch;
            }
            EmuTarget::Right => {
                let next = CameraLook {
                    yaw: self.hand_yaw[1],
                    pitch: self.hand_pitch[1],
                }
                .apply_mouse_delta(dx, dy, LOOK_SENSITIVITY, PITCH_LIMIT);
                self.hand_yaw[1] = next.yaw;
                self.hand_pitch[1] = next.pitch;
            }
            EmuTarget::Left => {
                let next = CameraLook {
                    yaw: self.hand_yaw[0],
                    pitch: self.hand_pitch[0],
                }
                .apply_mouse_delta(dx, dy, LOOK_SENSITIVITY, PITCH_LIMIT);
                self.hand_yaw[0] = next.yaw;
                self.hand_pitch[0] = next.pitch;
            }
        }
    }

    pub fn on_key(&mut self, code: KeyCode, pressed: bool) {
        match code {
            KeyCode::KeyW => self.key_w = pressed,
            KeyCode::KeyA => self.key_a = pressed,
            KeyCode::KeyS => self.key_s = pressed,
            KeyCode::KeyD => self.key_d = pressed,
            KeyCode::KeyQ => self.key_q = pressed,
            KeyCode::KeyE => self.key_e = pressed,
            KeyCode::Space => self.select = pressed,
            KeyCode::KeyM => self.menu = pressed,
            KeyCode::KeyB => self.context[1] = pressed,
            KeyCode::KeyY => self.context[0] = pressed,
            KeyCode::Tab if pressed => {
                self.target = self.target.next();
                log::info!("xr-emu: manipulate target → {:?}", self.target);
            }
            KeyCode::Digit1 if pressed => self.reset_hand(1),
            KeyCode::Digit2 if pressed => self.reset_hand(0),
            _ => {}
        }
    }

    pub fn on_mouse_button(&mut self, button: MouseButton, pressed: bool) {
        match button {
            MouseButton::Left => self.trigger_down = pressed,
            MouseButton::Right => self.grab_down = pressed,
            _ => {}
        }
    }

    pub fn set_trigger(&mut self, hand: usize, value: f32) {
        if let Some(slot) = self.trigger.get_mut(hand) {
            *slot = value.clamp(0.0, 1.0);
        }
    }

    pub fn set_grab(&mut self, hand: usize, value: f32) {
        if let Some(slot) = self.grab.get_mut(hand) {
            *slot = value.clamp(0.0, 1.0);
        }
    }

    /// Clear held keys/buttons on Desktop↔emulator ownership edges (avoid sticky Intent).
    pub fn clear_held_controls(&mut self) {
        self.key_w = false;
        self.key_a = false;
        self.key_s = false;
        self.key_d = false;
        self.key_q = false;
        self.key_e = false;
        self.menu = false;
        self.context = [false, false];
        self.select = false;
        self.trigger = [0.0, 0.0];
        self.grab = [0.0, 0.0];
        self.trigger_down = false;
        self.grab_down = false;
        self.script_stick = None;
    }

    fn reset_hand(&mut self, hand: usize) {
        self.hand_yaw[hand] = 0.0;
        self.hand_pitch[hand] = 0.0;
        self.hand_offset[hand] = if hand == 1 {
            DEFAULT_HAND_OFFSET_RIGHT
        } else {
            DEFAULT_HAND_OFFSET_LEFT
        };
        log::info!(
            "xr-emu: reset {} hand to head-forward",
            if hand == 1 { "right" } else { "left" }
        );
    }

    /// Fill a reused sample buffer for `XrFrameCore::step`.
    pub fn fill_sample(&self, sample: &mut XrInputSample, vr_active: bool) {
        let head_ori = yaw_pitch_quat(self.head_yaw, self.head_pitch);
        sample.head = (self.head_pos, head_ori);
        sample.vr_active = vr_active;
        sample.should_render = vr_active;
        sample.menu = self.menu;
        sample.context = self.context;
        sample.select = self.select;

        sample.trigger = self.trigger;
        sample.grab = self.grab;
        // Interactive mouse overlays the active hand (head → right), matching x0121.
        let mouse_hand = self.target.hand_index().unwrap_or(1);
        if self.trigger_down {
            sample.trigger[mouse_hand] = 1.0;
        }
        if self.grab_down {
            sample.grab[mouse_hand] = 1.0;
        }

        if let Some(sticks) = self.script_stick {
            sample.stick = sticks;
        } else {
            // XR sticks: Y → aim move, X → comfort turn (see loco). WASD Y tracks the
            // active hand; A/D and Q/E feed turn on left/right X without mixing into move.
            let move_y = (self.key_w as i32 - self.key_s as i32) as f32;
            let strafe_turn_x = (self.key_d as i32 - self.key_a as i32) as f32;
            let qe_turn_x = (self.key_e as i32 - self.key_q as i32) as f32;
            sample.stick = [Vec2::ZERO, Vec2::ZERO];
            match self.target {
                EmuTarget::Right => {
                    // Draft: WASD → right stick while aiming the right hand (Y = move).
                    sample.stick[1] = Vec2::new(qe_turn_x, move_y);
                    sample.stick[0] = Vec2::new(strafe_turn_x, 0.0);
                }
                _ => {
                    sample.stick[0] = Vec2::new(strafe_turn_x, move_y);
                    sample.stick[1] = Vec2::new(qe_turn_x, 0.0);
                }
            }
        }

        let right = head_ori * Vec3::X;
        let half = IPD * 0.5;
        let fov = [-HALF_FOV, HALF_FOV, HALF_FOV, -HALF_FOV];
        sample.eyes[0] = XrEyeView {
            pose: (self.head_pos - right * half, head_ori),
            fov,
        };
        sample.eyes[1] = XrEyeView {
            pose: (self.head_pos + right * half, head_ori),
            fov,
        };

        for hand in 0..2 {
            let local = yaw_pitch_quat(self.hand_yaw[hand], self.hand_pitch[hand]);
            let ori = head_ori * local;
            let pos = self.head_pos + head_ori * self.hand_offset[hand];
            sample.aim[hand] = Some((pos, ori));
        }
    }
}

/// OpenXR pose quat from Desktop-convention yaw/pitch (local −Z forward).
///
/// `CameraLook` stores +yaw → turn toward +X; glam `from_rotation_y(+θ)` alone
/// would turn toward −X, so Y is negated here.
fn yaw_pitch_quat(yaw: f32, pitch: f32) -> Quat {
    Quat::from_rotation_y(-yaw) * Quat::from_rotation_x(pitch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_cycles_target() {
        let mut s = EmuInputState::default();
        assert_eq!(s.target, EmuTarget::Head);
        s.on_key(KeyCode::Tab, true);
        assert_eq!(s.target, EmuTarget::Right);
        s.on_key(KeyCode::Tab, true);
        assert_eq!(s.target, EmuTarget::Left);
        s.on_key(KeyCode::Tab, true);
        assert_eq!(s.target, EmuTarget::Head);
    }

    #[test]
    fn fill_sample_sets_stereo_eyes() {
        let s = EmuInputState::default();
        let mut sample = XrInputSample::default();
        s.fill_sample(&mut sample, true);
        assert!(sample.aim[0].is_some());
        assert!(sample.aim[1].is_some());
        let dx = (sample.eyes[1].pose.0.x - sample.eyes[0].pose.0.x).abs();
        assert!((dx - IPD).abs() < 1e-4, "ipd={dx}");
    }

    #[test]
    fn mouse_right_turns_view_toward_positive_x() {
        let mut s = EmuInputState::default();
        s.on_mouse_delta(100.0, 0.0);
        assert!(
            s.head_yaw > 0.0,
            "Desktop convention: +dx → +yaw; yaw={}",
            s.head_yaw
        );
        let fwd = yaw_pitch_quat(s.head_yaw, s.head_pitch) * Vec3::NEG_Z;
        assert!(
            fwd.x > 0.0,
            "mouse right should turn toward +X; fwd={fwd:?}"
        );
    }

    #[test]
    fn mouse_right_on_right_hand_aims_toward_positive_x() {
        let mut s = EmuInputState {
            target: EmuTarget::Right,
            ..Default::default()
        };
        s.on_mouse_delta(100.0, 0.0);
        assert!(
            s.hand_yaw[1] > 0.0,
            "right-hand +dx → +hand_yaw; yaw={}",
            s.hand_yaw[1]
        );
        let mut sample = XrInputSample::default();
        s.fill_sample(&mut sample, true);
        let (_pos, ori) = sample.aim[1].expect("right aim");
        let fwd = ori * Vec3::NEG_Z;
        assert!(
            fwd.x > 0.0,
            "right-hand mouse right should aim toward +X; fwd={fwd:?}"
        );
    }

    #[test]
    fn mouse_up_raises_pitch() {
        let mut s = EmuInputState::default();
        // winit dy is positive downward; mouse up → negative dy → look up (+pitch).
        s.on_mouse_delta(0.0, -50.0);
        assert!(s.head_pitch > 0.0, "pitch={}", s.head_pitch);
    }
}
