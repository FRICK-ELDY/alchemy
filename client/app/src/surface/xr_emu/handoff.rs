//! Desktop → emulator GPU device handoff (plan A: shared wgpu device).
//!
//! Guarantees: Device/Queue/format clone only; no texture bytes copied across the
//! thread boundary; wait aborts when `exit_requested`.
//! Non-guarantees: Desktop recreating the device mid-session.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use anyhow::{bail, Result};

use crate::scene::SharedState;

/// Cloneable offer from Desktop after `create_wgpu_for_window`.
#[derive(Clone)]
pub struct EmuGpuOffer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
}

/// One-shot publish / wait for the Desktop GPU offer.
#[derive(Default)]
pub struct EmuGpuHandoff {
    offer: Mutex<Option<EmuGpuOffer>>,
    cv: Condvar,
}

impl EmuGpuHandoff {
    pub fn new() -> Self {
        Self::default()
    }

    /// Desktop: publish after creating the window device (idempotent last-write-wins).
    pub fn publish(&self, offer: EmuGpuOffer) {
        let mut slot = self.offer.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(offer);
        self.cv.notify_all();
    }

    /// XR thread: block until offer exists or the process is exiting.
    pub fn wait_or_exit(&self, shared: &SharedState) -> Result<EmuGpuOffer> {
        loop {
            if shared.presentation.exit_requested() {
                bail!("XR emulator exited before Desktop GPU handoff");
            }
            let guard = self.offer.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(offer) = guard.as_ref() {
                return Ok(offer.clone());
            }
            let (guard, _) = self
                .cv
                .wait_timeout(guard, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            if let Some(offer) = guard.as_ref() {
                return Ok(offer.clone());
            }
        }
    }
}
