//! Unit tests for optional progressive garden scenery, particles, and quality switching (s-985):
//! - Strict `SkyGradient -> DistantScenery -> Particles` staging order
//! - Per-frame upload byte cap and resident memory ceiling
//! - Immediate fallback to minimal static garden on `lightweight_display` and `reduced_motion`
//! - Missing/corrupt asset tolerance without breaking minimal garden interaction
//! - Fail-closed rejection of late chunks when entering a room during async loading
//! - Same-condition Initial / Interacting / Decorated measurement and budget-exceeded downgrade re-evaluation.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::super::handoff::{
    GardenHandoffController, GardenHandoffEvent, MAX_GARDEN_STAGED_RESOURCES,
};
use super::super::interaction::GardenInteractionState;
use super::super::scene::{build_garden_objects_for_state, GardenObject, GardenRole, GardenShape};
use super::super::state::{
    GardenInputGate, GardenKey, GardenKeyOutcome, GardenTouchPhase, GardenVisualState,
};
use super::assets::{
    bundled_distant_scenery, bundled_particles, bundled_sky_gradient, ParticleInstanceGpu,
    SceneryAssetSource, SceneryStageData, SkyGradientParams,
};
use super::quality::{
    GardenQualityPrefs, GardenSceneryMode, SceneryStage, MAX_SCENERY_RESIDENT_BYTES,
    MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
};
use super::staging::{
    GardenSceneryController, DISTANT_OBJECT_GPU_STRIDE_BYTES, PARTICLE_GPU_STRIDE_BYTES,
    PARTICLE_PASS_UNIFORM_GPU_BYTES, SKY_UNIFORM_GPU_BYTES,
};

fn enhanced_prefs() -> GardenQualityPrefs {
    GardenQualityPrefs {
        lightweight_display: false,
        reduced_motion: false,
    }
}

/// Helper that polls `controller` frame-by-frame until all available stages finish uploading or
/// `max_frames` is reached, asserting the per-frame upload cap on every single frame.
fn drive_until_staged(
    controller: &mut GardenSceneryController,
    handoff: &mut GardenHandoffController,
    prefs: GardenQualityPrefs,
    max_frames: usize,
) -> (usize, usize) {
    let mut frames = 0usize;
    let mut max_upload = 0usize;
    let base = Instant::now();
    for i in 0..max_frames {
        let now = base + Duration::from_millis((i as u64) * 16);
        let (upload_bytes, token) = {
            let frame = controller.tick_and_plan_frame(handoff, prefs, now);
            assert!(
                frame.upload_bytes_this_frame <= MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
                "per-frame upload exceeded ceiling: {} > {}",
                frame.upload_bytes_this_frame,
                MAX_SCENERY_UPLOAD_BYTES_PER_FRAME
            );
            (frame.upload_bytes_this_frame, frame.commit_token)
        };
        controller.commit_gpu_applied(token);
        if upload_bytes > max_upload {
            max_upload = upload_bytes;
        }
        frames = i + 1;
        if controller.is_fully_staged() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    (frames, max_upload)
}

#[test]
fn progressive_stages_apply_strictly_in_order_with_per_frame_upload_and_residency_caps() {
    let mut handoff = GardenHandoffController::new();
    let mut scenery = GardenSceneryController::new();

    let mut saw_sky_only_or_first = false;
    let mut saw_distant_before_particles = false;
    let mut saw_particles_last = false;
    let mut prev_distant = 0usize;
    let mut prev_particles = 0usize;

    let base = Instant::now();
    for i in 0..120 {
        let now = base + Duration::from_millis((i as u64) * 16);
        let (sky_active, distant_count, particle_count, token) = {
            let frame = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), now);
            assert_eq!(frame.mode, GardenSceneryMode::Enhanced);
            let actual_sync_bytes =
                usize::from(frame.sky.richness > 0.5 || frame.reset_gpu_scenery)
                    * SKY_UNIFORM_GPU_BYTES
                    + frame.distant_upload.len() * DISTANT_OBJECT_GPU_STRIDE_BYTES
                    + frame.particles_upload.len() * PARTICLE_GPU_STRIDE_BYTES
                    + usize::from(frame.particle_draw_count > 0) * PARTICLE_PASS_UNIFORM_GPU_BYTES;
            assert_eq!(
                frame.upload_bytes_this_frame, actual_sync_bytes,
                "planned upload bytes must match actual sync_frame bytes on frame {i}"
            );
            assert!(
                actual_sync_bytes <= MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
                "actual sync_frame upload cap violated on frame {i}: {actual_sync_bytes}"
            );
            (
                frame.sky.richness > 0.5,
                frame.distant_draw_count,
                frame.particle_draw_count,
                frame.commit_token,
            )
        };
        scenery.commit_gpu_applied(token);
        assert!(
            scenery.resident_bytes() <= MAX_SCENERY_RESIDENT_BYTES,
            "resident memory cap violated: {} > {}",
            scenery.resident_bytes(),
            MAX_SCENERY_RESIDENT_BYTES
        );
        assert!(handoff.staged_resource_count() <= MAX_GARDEN_STAGED_RESOURCES);

        if distant_count > 0 {
            assert!(
                sky_active,
                "DistantScenery must never appear before SkyGradient"
            );
        }
        if particle_count > 0 {
            assert!(
                sky_active && distant_count == bundled_distant_scenery().len(),
                "Particles must never appear before SkyGradient and DistantScenery finish"
            );
            saw_particles_last = true;
        }
        if sky_active && particle_count == 0 {
            saw_sky_only_or_first = true;
        }
        if distant_count > 0 && particle_count == 0 {
            saw_distant_before_particles = true;
        }
        assert!(distant_count >= prev_distant);
        assert!(particle_count >= prev_particles);
        prev_distant = distant_count;
        prev_particles = particle_count;

        if scenery.is_fully_staged() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    assert!(
        scenery.is_fully_staged(),
        "bundled scenery must finish staging"
    );
    assert!(saw_sky_only_or_first);
    assert!(saw_distant_before_particles);
    assert!(saw_particles_last);
    assert_eq!(prev_distant, bundled_distant_scenery().len());
    assert_eq!(prev_particles, bundled_particles().len());
    assert_eq!(handoff.staged_resource_count(), 3);
    assert!(scenery.peak_upload_bytes_per_frame() <= MAX_SCENERY_UPLOAD_BYTES_PER_FRAME);
    assert!(scenery.resident_bytes() <= MAX_SCENERY_RESIDENT_BYTES);
}

#[test]
fn lightweight_and_reduced_motion_immediately_switch_to_minimal_static_garden() {
    let mut handoff = GardenHandoffController::new();
    let mut scenery = GardenSceneryController::new();

    let (_frames, _max_up) = drive_until_staged(&mut scenery, &mut handoff, enhanced_prefs(), 120);
    assert!(scenery.is_fully_staged());

    // 1. Toggle lightweight_display ON -> immediate minimal static fallback.
    let light_prefs = GardenQualityPrefs {
        lightweight_display: true,
        reduced_motion: false,
    };
    let frame = scenery.tick_and_plan_frame(&mut handoff, light_prefs, Instant::now());
    assert_eq!(frame.mode, GardenSceneryMode::MinimalStatic);
    assert_eq!(frame.sky, SkyGradientParams::MINIMAL_STATIC);
    assert_eq!(frame.distant_draw_count, 0);
    assert_eq!(frame.particle_draw_count, 0);
    assert_eq!(frame.upload_bytes_this_frame, 0);
    assert!(frame.reset_gpu_scenery);
    assert_eq!(scenery.resident_bytes(), 0);

    // 2. Toggle back to Enhanced -> stages recover cleanly.
    let (_frames2, _max_up2) =
        drive_until_staged(&mut scenery, &mut handoff, enhanced_prefs(), 120);
    assert!(scenery.is_fully_staged());

    // 3. Toggle reduced_motion ON -> immediate minimal static fallback.
    let reduced_prefs = GardenQualityPrefs {
        lightweight_display: false,
        reduced_motion: true,
    };
    let frame_rm = scenery.tick_and_plan_frame(&mut handoff, reduced_prefs, Instant::now());
    assert_eq!(frame_rm.mode, GardenSceneryMode::MinimalStatic);
    assert_eq!(frame_rm.sky, SkyGradientParams::MINIMAL_STATIC);
    assert_eq!(frame_rm.distant_draw_count, 0);
    assert_eq!(frame_rm.particle_draw_count, 0);
    assert_eq!(frame_rm.upload_bytes_this_frame, 0);
    assert!(frame_rm.reset_gpu_scenery);

    // Minimal garden interaction still completes instantaneously under reduced_motion.
    let mut garden = GardenInteractionState::default();
    let t0 = Instant::now();
    garden.set_reduced_motion(true, t0);
    let gate = GardenInputGate {
        garden_visible: true,
        renderer_ready: true,
        owns_input: true,
        dash_open: true,
        welcome_active: true,
        modal_active: false,
        text_input_active: false,
        warning_active: false,
        context_radial_open: false,
        look_captured: false,
    };
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::FocusToggle, t0),
        GardenKeyOutcome::Consumed {
            phase_changed: false
        }
    );
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, t0),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, t0),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);
}

struct FaultyScenerySource {
    missing_sky: bool,
    missing_distant: bool,
    missing_particles: bool,
    corrupt_payloads: bool,
}

impl SceneryAssetSource for FaultyScenerySource {
    fn load_stage(&self, stage: SceneryStage) -> Option<SceneryStageData> {
        match stage {
            SceneryStage::SkyGradient => {
                if self.missing_sky {
                    return None;
                }
                if self.corrupt_payloads {
                    let mut bad = bundled_sky_gradient();
                    bad.richness = f32::NAN;
                    return Some(SceneryStageData::SkyGradient(bad));
                }
                Some(SceneryStageData::SkyGradient(bundled_sky_gradient()))
            }
            SceneryStage::DistantScenery => {
                if self.missing_distant {
                    return None;
                }
                if self.corrupt_payloads {
                    let bad = GardenObject {
                        role: GardenRole::DistantScenery,
                        shape: GardenShape::Cube,
                        position: [f32::INFINITY, 0.0, -12.0],
                        rotation_euler_y: 0.0,
                        scale: [1.0, 1.0, 1.0],
                        base_color: [0.2, 0.2, 0.3],
                        emissive: [0.0, 0.0, 0.0],
                    };
                    return Some(SceneryStageData::DistantScenery(vec![bad]));
                }
                Some(SceneryStageData::DistantScenery(bundled_distant_scenery()))
            }
            SceneryStage::Particles => {
                if self.missing_particles {
                    return None;
                }
                if self.corrupt_payloads {
                    let bad = ParticleInstanceGpu {
                        base_pos_size: [0.0, 0.0, -5.0, -1.0],
                        drift_phase: [0.1, 0.2, 0.3, 0.4],
                        color_alpha: [0.5, 0.5, 0.5, 0.5],
                    };
                    return Some(SceneryStageData::Particles(vec![bad]));
                }
                Some(SceneryStageData::Particles(bundled_particles()))
            }
        }
    }
}

#[test]
fn missing_and_corrupt_assets_never_crash_and_preserve_minimal_garden() {
    // Case A: All assets missing -> minimal static sky, 0 distant, 0 particles, minimal objects intact.
    {
        let mut handoff = GardenHandoffController::new();
        let mut scenery = GardenSceneryController::with_source(Arc::new(FaultyScenerySource {
            missing_sky: true,
            missing_distant: true,
            missing_particles: true,
            corrupt_payloads: false,
        }));
        let (_frames, _up) = drive_until_staged(&mut scenery, &mut handoff, enhanced_prefs(), 80);
        assert!(scenery.is_fully_staged());
        let frame = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), Instant::now());
        assert_eq!(frame.sky, SkyGradientParams::MINIMAL_STATIC);
        assert_eq!(frame.distant_draw_count, 0);
        assert_eq!(frame.particle_draw_count, 0);
        assert_eq!(handoff.staged_resource_count(), 0);
    }

    // Case B: Corrupt NaN/Inf/invalid payloads -> all rejected fail-closed, 0 crash.
    {
        let mut handoff = GardenHandoffController::new();
        let mut scenery = GardenSceneryController::with_source(Arc::new(FaultyScenerySource {
            missing_sky: false,
            missing_distant: false,
            missing_particles: false,
            corrupt_payloads: true,
        }));
        let (_frames, _up) = drive_until_staged(&mut scenery, &mut handoff, enhanced_prefs(), 80);
        assert!(scenery.is_fully_staged());
        let frame = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), Instant::now());
        assert_eq!(frame.sky, SkyGradientParams::MINIMAL_STATIC);
        assert_eq!(frame.distant_draw_count, 0);
        assert_eq!(frame.particle_draw_count, 0);
        assert_eq!(handoff.staged_resource_count(), 0);
    }

    // Case C: Partial missing (Distant missing, Sky & Particles valid) -> Sky + Particles still work safely.
    {
        let mut handoff = GardenHandoffController::new();
        let mut scenery = GardenSceneryController::with_source(Arc::new(FaultyScenerySource {
            missing_sky: false,
            missing_distant: true,
            missing_particles: false,
            corrupt_payloads: false,
        }));
        let (_frames, _up) = drive_until_staged(&mut scenery, &mut handoff, enhanced_prefs(), 120);
        assert!(scenery.is_fully_staged());
        let frame = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), Instant::now());
        assert!(frame.sky.richness > 0.5);
        assert_eq!(frame.distant_draw_count, 0);
        assert_eq!(frame.particle_draw_count, bundled_particles().len());
        assert_eq!(handoff.staged_resource_count(), 2);
    }

    // Minimal garden objects remain completely intact regardless of scenery faults.
    let minimal = build_garden_objects_for_state(GardenVisualState::default());
    assert!(minimal.iter().any(|o| o.role == GardenRole::Crystal));
    assert!(minimal.iter().any(|o| o.role == GardenRole::Pedestal));
    assert!(minimal.iter().any(|o| o.role == GardenRole::NearIsland));
    assert!(minimal.iter().any(|o| o.role == GardenRole::FarIsland));
}

struct GatedDelayedSource {
    gate: Arc<(Mutex<bool>, Condvar)>,
    started: Arc<AtomicBool>,
    /// Signaled when Stage 2 (`DistantScenery`) begins, proving Stage 1 (`SkyGradient`) was
    /// already sent over the channel to the main thread (deterministic synchronization).
    stage1_sent: Arc<(Mutex<bool>, Condvar)>,
}

impl SceneryAssetSource for GatedDelayedSource {
    fn load_stage(&self, stage: SceneryStage) -> Option<SceneryStageData> {
        if stage == SceneryStage::DistantScenery {
            let (lock, cvar) = &*self.stage1_sent;
            if let Ok(mut sent) = lock.lock() {
                *sent = true;
                cvar.notify_all();
            }
        }
        self.started.store(true, Ordering::SeqCst);
        let (lock, cvar) = &*self.gate;
        if let Ok(mut released) = lock.lock() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !*released {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match cvar.wait_timeout(released, deadline.saturating_duration_since(now)) {
                    Ok((guard, _)) => released = guard,
                    Err(poisoned) => released = poisoned.into_inner().0,
                }
            }
        }
        match stage {
            SceneryStage::SkyGradient => {
                Some(SceneryStageData::SkyGradient(bundled_sky_gradient()))
            }
            SceneryStage::DistantScenery => {
                Some(SceneryStageData::DistantScenery(bundled_distant_scenery()))
            }
            SceneryStage::Particles => Some(SceneryStageData::Particles(bundled_particles())),
        }
    }
}

#[test]
fn room_entry_during_async_loading_rejects_late_chunks_fail_closed() {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let started = Arc::new(AtomicBool::new(false));
    let stage1_sent = Arc::new((Mutex::new(false), Condvar::new()));
    let mut handoff = GardenHandoffController::new();
    let mut interaction = GardenInteractionState::default();
    let mut scenery = GardenSceneryController::with_source(Arc::new(GatedDelayedSource {
        gate: Arc::clone(&gate),
        started: Arc::clone(&started),
        stage1_sent: Arc::clone(&stage1_sent),
    }));

    // Kick off async preparation on generation 1.
    let f0 = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), Instant::now());
    assert_eq!(f0.distant_draw_count, 0);
    assert_eq!(f0.particle_draw_count, 0);

    // Wait until background worker has actually entered load_stage.
    for _ in 0..200 {
        if started.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(started.load(Ordering::SeqCst));

    // User enters a room while optional scenery is still loading!
    let eff = handoff.apply_event(GardenHandoffEvent::EnterStarted, &mut interaction);
    assert!(eff.release_gpu_transient);
    // Release the delayed worker and deterministically wait until Stage 1 has been sent into the channel.
    {
        let (lock, cvar) = &*gate;
        if let Ok(mut released) = lock.lock() {
            *released = true;
            cvar.notify_all();
        }
    }
    {
        let (lock, cvar) = &*stage1_sent;
        if let Ok(mut sent) = lock.lock() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !*sent {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match cvar.wait_timeout(sent, deadline.saturating_duration_since(now)) {
                    Ok((guard, _)) => sent = guard,
                    Err(poisoned) => sent = poisoned.into_inner().0,
                }
            }
            assert!(
                *sent,
                "worker must deliver Stage 1 chunk before drain check"
            );
        }
    }

    let f_entering = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), Instant::now());
    assert_eq!(f_entering.mode, GardenSceneryMode::MinimalStatic);
    assert_eq!(f_entering.distant_draw_count, 0);
    assert_eq!(f_entering.particle_draw_count, 0);
    assert_eq!(f_entering.upload_bytes_this_frame, 0);
    assert_eq!(handoff.staged_resource_count(), 0);
    assert!(
        scenery.rejected_stale_chunks() > 0,
        "late chunks from generation 1 must be rejected fail-closed during room entry"
    );

    // Transition to Live and then Leave: fresh generation starts clean with zero stale leak.
    let _ = handoff.apply_event(GardenHandoffEvent::RoomLive, &mut interaction);
    scenery.on_handoff_clear();
    let _ = handoff.apply_event(GardenHandoffEvent::RoomLeft, &mut interaction);
    let (_frames, _up) = drive_until_staged(&mut scenery, &mut handoff, enhanced_prefs(), 120);
    assert!(scenery.is_fully_staged());
    assert_eq!(handoff.staged_resource_count(), 3);
}
