//! Presentation surface selection: Desktop (winit) vs OpenXR vs XR emulator.
//!
//! Guarantees: `ALCHEMY_FORCE_DESKTOP=1` → Desktop; runtime missing → Desktop;
//! non-Win/Linux (e.g. macOS Metal) → Desktop (`xr::probe` is false; no Vulkan HAL);
//! `--xremulator` / `ALCHEMY_XR_EMULATOR` → emulator without OpenXR probe (x0121/x0122,
//! feature-gated); on Windows/Linux, OpenXR boot runs XR session + Desktop companion
//! (x0053 hotswitch / F8); before XR READY, Desktop owns input (no boot dead zone);
//! OpenXR **init** failure demotes to Desktop Solo-like (process stays up);
//! XR thread panic always clears `xr_session_live` (catch_unwind);
//! Zenoh `Session` is owned only by Desktop (XR uses presentation request flags).
//! Non-guarantees: WSL HMD; macOS HMD / OpenXR; Quest standalone; Virtual Desktop
//! presence parity; companion window GPU cost while `vr_active` (best-effort mirror
//! every frame); emulator conformance / HMD performance.

mod desktop;
mod hotswitch;
pub mod ime_bridge;
pub(crate) mod xr;
#[cfg(feature = "xr-emulator")]
pub(crate) mod xr_emu;

pub use hotswitch::{DesktopRole, PresentationGate, XrAuthHandoff};
pub use ime_bridge::{ImeBridge, ImeFace, ImeKeyInject, ImeSnapshot};

use anyhow::Result;

use crate::mesh::CpuMesh;
use crate::scene::SharedState;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceKind {
    Desktop,
    OpenXr,
    #[cfg(feature = "xr-emulator")]
    XrEmulator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum XrCompanionKind {
    OpenXr,
    #[cfg(feature = "xr-emulator")]
    Emulator,
}

fn argv_has_xremulator() -> bool {
    std::env::args().skip(1).any(|a| a == "--xremulator")
}

fn env_xr_emulator_enabled() -> bool {
    match std::env::var("ALCHEMY_XR_EMULATOR") {
        Ok(v) => {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        }
        Err(_) => false,
    }
}

/// True when CLI or env requests the XR emulator path.
pub fn wants_xr_emulator() -> bool {
    argv_has_xremulator() || env_xr_emulator_enabled()
}

/// Pick surface. Emulator request skips OpenXR probe. Force-desktop → Desktop.
pub fn choose() -> SurfaceKind {
    let force_desktop = std::env::var_os("ALCHEMY_FORCE_DESKTOP").is_some();
    let want_emu = wants_xr_emulator();

    if want_emu && force_desktop {
        eprintln!(
            "error: --xremulator / ALCHEMY_XR_EMULATOR cannot be combined with ALCHEMY_FORCE_DESKTOP"
        );
        std::process::exit(2);
    }

    if want_emu {
        #[cfg(feature = "xr-emulator")]
        {
            log::info!("surface: XR emulator requested → XrEmulator (no OpenXR probe)");
            return SurfaceKind::XrEmulator;
        }
        #[cfg(not(feature = "xr-emulator"))]
        {
            // CLI path already exits in main; env-only path lands here.
            eprintln!(
                "error: ALCHEMY_XR_EMULATOR requires a build with --features xr-emulator\n\
                 This binary was compiled without the xr-emulator feature."
            );
            std::process::exit(2);
        }
    }

    if force_desktop {
        log::info!("surface: ALCHEMY_FORCE_DESKTOP set → Desktop");
        return SurfaceKind::Desktop;
    }
    match xr::probe() {
        Ok(true) => {
            log::info!("surface: OpenXR runtime present → trying XR");
            SurfaceKind::OpenXr
        }
        Ok(false) => {
            #[cfg(any(windows, target_os = "linux"))]
            log::info!("surface: no OpenXR HMD system → Desktop");
            #[cfg(not(any(windows, target_os = "linux")))]
            log::info!(
                "surface: OpenXR Vulkan unavailable on this platform → Desktop"
            );
            SurfaceKind::Desktop
        }
        Err(err) => {
            log::info!("surface: OpenXR probe failed ({err:#}) → Desktop");
            SurfaceKind::Desktop
        }
    }
}

fn hotswitch_auto_from_env() -> bool {
    match std::env::var("ALCHEMY_HOTSWITCH") {
        Ok(v) => {
            let v = v.trim();
            !(v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"))
        }
        Err(_) => true,
    }
}

pub fn run(
    kind: SurfaceKind,
    mesh: CpuMesh,
    shared: Arc<SharedState>,
    zenoh: Option<zenoh::Session>,
) -> Result<()> {
    match kind {
        SurfaceKind::Desktop => {
            shared.presentation.set_vr_active(false);
            #[cfg(feature = "xr-emulator")]
            {
                desktop::run(mesh, shared, zenoh, DesktopRole::Solo, None)
            }
            #[cfg(not(feature = "xr-emulator"))]
            {
                desktop::run(mesh, shared, zenoh, DesktopRole::Solo)
            }
        }
        SurfaceKind::OpenXr => run_xr_with_companion(mesh, shared, zenoh, XrCompanionKind::OpenXr),
        #[cfg(feature = "xr-emulator")]
        SurfaceKind::XrEmulator => {
            run_xr_with_companion(mesh, shared, zenoh, XrCompanionKind::Emulator)
        }
    }
}

/// Finish XR thread bookkeeping. Always clears live/started (panic-safe caller).
fn finish_xr_thread(shared: &SharedState, result: Result<()>) -> Result<()> {
    let started = shared.presentation.xr_session_started();
    shared
        .presentation
        .xr_session_live
        .store(false, Ordering::SeqCst);
    shared
        .presentation
        .xr_session_started
        .store(false, Ordering::SeqCst);

    let already_exiting = shared.presentation.exit_requested();
    match &result {
        Ok(()) => {
            if !already_exiting {
                shared.presentation.request_exit();
            }
        }
        Err(err) if started || already_exiting => {
            log::warn!("OpenXR session ended with error: {err:#}");
            if !already_exiting {
                shared.presentation.request_exit();
            }
        }
        Err(err) => {
            shared.presentation.set_vr_active(false);
            shared.clear_move_intent();
            log::warn!(
                "OpenXR failed before session ready ({err:#}); Desktop continues (Solo-like)"
            );
        }
    }
    result
}

/// XR session on a worker thread + Desktop companion on the UI thread (x0053 / x0121).
///
/// Zenoh stays on Desktop only. XR init failure (never READY) does **not**
/// `request_exit` — companion keeps running Solo-like (`!xr_session_live`).
fn run_xr_with_companion(
    mesh: CpuMesh,
    shared: Arc<SharedState>,
    zenoh: Option<zenoh::Session>,
    kind: XrCompanionKind,
) -> Result<()> {
    // Preferred present after READY; until then Desktop owns input (`!xr_session_started`).
    shared.presentation.set_vr_active(true);
    let hotswitch_auto = match kind {
        XrCompanionKind::OpenXr => hotswitch_auto_from_env(),
        #[cfg(feature = "xr-emulator")]
        XrCompanionKind::Emulator => false,
    };
    shared.presentation.set_hotswitch_auto(hotswitch_auto);
    shared
        .presentation
        .auto_suppressed
        .store(false, Ordering::SeqCst);
    shared
        .presentation
        .xr_session_started
        .store(false, Ordering::SeqCst);

    #[cfg(feature = "xr-emulator")]
    let emu_shared = match kind {
        XrCompanionKind::Emulator => Some(xr_emu::EmuShared::new()),
        XrCompanionKind::OpenXr => None,
    };

    match kind {
        XrCompanionKind::OpenXr => {
            log::info!(
                "surface: OpenXR + Desktop companion (hotswitch auto={hotswitch_auto}, F8 after READY; Zenoh=Desktop)"
            );
        }
        #[cfg(feature = "xr-emulator")]
        XrCompanionKind::Emulator => {
            log::info!(
                "surface: XR emulator + Desktop companion (hotswitch auto=false, F8 after READY; Zenoh=Desktop)"
            );
        }
    }

    let mesh_xr = mesh.clone();
    let shared_xr = Arc::clone(&shared);
    #[cfg(feature = "xr-emulator")]
    let emu_xr = emu_shared.clone();
    let xr_thread = match thread::Builder::new()
        .name("xr-session".into())
        .spawn(move || {
            shared_xr
                .presentation
                .xr_session_live
                .store(true, Ordering::SeqCst);
            let unwind = catch_unwind(AssertUnwindSafe(|| match kind {
                XrCompanionKind::OpenXr => xr::run(mesh_xr, Arc::clone(&shared_xr)),
                #[cfg(feature = "xr-emulator")]
                XrCompanionKind::Emulator => {
                    let emu = emu_xr.expect("emulator companion missing EmuShared");
                    xr_emu::run(mesh_xr, Arc::clone(&shared_xr), emu)
                }
            }));
            let result = match unwind {
                Ok(r) => r,
                Err(_) => {
                    log::error!("OpenXR thread panicked — clearing session flags");
                    Err(anyhow::anyhow!("xr-session panicked"))
                }
            };
            finish_xr_thread(&shared_xr, result)
        }) {
        Ok(handle) => handle,
        Err(err) => {
            log::warn!("spawn xr-session failed ({err}); falling back to Desktop Solo");
            shared.presentation.set_vr_active(false);
            #[cfg(feature = "xr-emulator")]
            {
                return desktop::run(mesh, shared, zenoh, DesktopRole::Solo, None);
            }
            #[cfg(not(feature = "xr-emulator"))]
            {
                return desktop::run(mesh, shared, zenoh, DesktopRole::Solo);
            }
        }
    };

    #[cfg(feature = "xr-emulator")]
    let desktop_result = desktop::run(
        mesh,
        Arc::clone(&shared),
        zenoh,
        DesktopRole::Companion,
        emu_shared,
    );
    #[cfg(not(feature = "xr-emulator"))]
    let desktop_result = desktop::run(mesh, Arc::clone(&shared), zenoh, DesktopRole::Companion);
    shared.presentation.request_exit();

    let xr_result = xr_thread
        .join()
        .unwrap_or_else(|_| Err(anyhow::anyhow!("xr-session thread panicked")));

    match (desktop_result, xr_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(desktop_err), Ok(())) => Err(desktop_err),
        (Ok(()), Err(xr_err)) => {
            log::debug!("OpenXR thread finished with error after Desktop exit: {xr_err:#}");
            Ok(())
        }
        (Err(desktop_err), Err(xr_err)) => {
            log::warn!("OpenXR session error (with Desktop failure): {xr_err:#}");
            Err(desktop_err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn force_desktop_env_selects_desktop() {
        // Safety: test process only; restore after.
        let prev = std::env::var_os("ALCHEMY_FORCE_DESKTOP");
        let prev_emu = std::env::var_os("ALCHEMY_XR_EMULATOR");
        std::env::remove_var("ALCHEMY_XR_EMULATOR");
        std::env::set_var("ALCHEMY_FORCE_DESKTOP", "1");
        assert_eq!(choose(), SurfaceKind::Desktop);
        match prev {
            Some(v) => std::env::set_var("ALCHEMY_FORCE_DESKTOP", v),
            None => std::env::remove_var("ALCHEMY_FORCE_DESKTOP"),
        }
        match prev_emu {
            Some(v) => std::env::set_var("ALCHEMY_XR_EMULATOR", v),
            None => std::env::remove_var("ALCHEMY_XR_EMULATOR"),
        }
    }
}
