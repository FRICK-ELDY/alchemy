//! Emulator `XrBackend`: synthetic poses from `EmuInputState`, no OpenXR.
//!
//! Guarantees: never loads an OpenXR loader; fills `XrInputSample` from shared
//! input; `begin_frame` returns false on exit.
//! Non-guarantees: HMD timing; presence auto-hotswitch.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::surface::xr::backend::{EyeTargets, XrBackend};
use crate::surface::xr::sample::XrInputSample;

use super::input::EmuInputState;

/// Fixed-ish frame budget for interactive emulator (not script-deterministic).
pub const EMU_FRAME_DT: f32 = 1.0 / 72.0;

pub struct EmuBackend {
    input: Arc<Mutex<EmuInputState>>,
    exit: bool,
    last_frame: Instant,
    /// When false, caller should take the empty-compositor path.
    pub vr_active: bool,
}

impl EmuBackend {
    pub fn new(input: Arc<Mutex<EmuInputState>>) -> Self {
        Self {
            input,
            exit: false,
            last_frame: Instant::now(),
            vr_active: true,
        }
    }

    pub fn dt_and_pace(&mut self) -> f32 {
        let target = Duration::from_secs_f32(EMU_FRAME_DT);
        let elapsed = self.last_frame.elapsed();
        if elapsed < target {
            std::thread::sleep(target - elapsed);
        }
        let dt = self.last_frame.elapsed().as_secs_f32().clamp(0.001, 0.1);
        self.last_frame = Instant::now();
        dt
    }
}

impl XrBackend for EmuBackend {
    fn begin_frame(&mut self, sample: &mut XrInputSample) -> bool {
        if self.exit {
            return false;
        }
        if let Ok(state) = self.input.lock() {
            state.fill_sample(sample, self.vr_active);
        } else {
            *sample = XrInputSample::default();
            sample.vr_active = self.vr_active;
            sample.should_render = self.vr_active;
        }
        true
    }

    fn eye_targets(&mut self) -> Option<EyeTargets<'_>> {
        // Session owns GPU targets; Core receives None until step wiring uses them.
        None
    }

    fn end_frame(&mut self, _rendered: bool) {}

    fn request_exit(&mut self) {
        self.exit = true;
    }
}
