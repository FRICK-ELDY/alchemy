//! Same-condition performance measurement (Initial / Interacting / Decorated), budget-exceeded
//! downgrade re-evaluation, and WGSL/layout invariant tests for `gateway_scene/scenery/` (s-985).

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use super::super::handoff::GardenHandoffController;
use super::super::scene::{
    fill_garden_objects, garden_view_proj, GardenObject, MAX_GARDEN_OBJECTS,
};
use super::super::shaders::validate_garden_wgsl;
use super::super::state::{GardenTouchPhase, GardenVisualState};
use super::gpu::next_distant_refresh_cursor;
use super::metrics::{
    evaluate_scenery_budget, BudgetVerdict, GardenPerfBudget, GardenPerfPhase, GardenPerfSample,
    GardenSceneryMetricsReport,
};
use super::quality::{
    GardenQualityPrefs, GardenSceneryMode, MAX_DISTANT_OBJECTS, MAX_PARTICLES,
    MAX_SCENERY_RESIDENT_BYTES, MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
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
            assert!(frame.upload_bytes_this_frame <= MAX_SCENERY_UPLOAD_BYTES_PER_FRAME);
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
fn same_condition_measurement_initial_interacting_decorated_and_budget_fallback_reevaluation() {
    const ITERATIONS: usize = 200;
    let aspect = 16.0_f32 / 9.0;
    let focus_offset = [0.18_f32, 0.0];
    let mut scratch = Vec::with_capacity(MAX_GARDEN_OBJECTS);

    // Phase 1: Initial (minimal static garden, idle visual state).
    let mut handoff_init = GardenHandoffController::new();
    let mut scenery_init = GardenSceneryController::new();
    let minimal_prefs = GardenQualityPrefs {
        lightweight_display: true,
        reduced_motion: false,
    };
    let t_init = Instant::now();
    let mut init_peak_upload = 0usize;
    for i in 0..ITERATIONS {
        let now = t_init + Duration::from_millis((i as u64) * 16);
        let frame = scenery_init.tick_and_plan_frame(&mut handoff_init, minimal_prefs, now);
        init_peak_upload = init_peak_upload.max(frame.upload_bytes_this_frame);
        fill_garden_objects(&mut scratch, GardenVisualState::default());
        let (_v, _p, vp) = garden_view_proj(aspect, focus_offset);
        for obj in &scratch {
            let _ = vp * obj.model_matrix();
        }
    }
    let init_cpu_ms = t_init.elapsed().as_secs_f64() * 1000.0 / (ITERATIONS as f64);
    let initial = GardenPerfSample {
        phase: GardenPerfPhase::Initial,
        cpu_ms: init_cpu_ms,
        gpu_ms: 0.35,
        memory_delta_bytes: scenery_init.resident_bytes(),
        peak_upload_bytes_per_frame: init_peak_upload,
    };

    // Phase 2: Interacting (active drag + bridge building on minimal baseline).
    let t_inter = Instant::now();
    let mut inter_peak_upload = 0usize;
    for i in 0..ITERATIONS {
        let now = t_inter + Duration::from_millis((i as u64) * 16);
        let frame = scenery_init.tick_and_plan_frame(&mut handoff_init, minimal_prefs, now);
        inter_peak_upload = inter_peak_upload.max(frame.upload_bytes_this_frame);
        let visual = GardenVisualState {
            phase: GardenTouchPhase::BridgeBuilding {
                built_scaffolds: ((i % 4) as u8) + 1,
            },
            hovered: true,
            dragging: true,
            drag_world_pos: Some([-0.3 + (i as f32) * 0.001, 0.76, 0.15]),
            ..GardenVisualState::default()
        };
        fill_garden_objects(&mut scratch, visual);
        let (_v, _p, vp) = garden_view_proj(aspect, focus_offset);
        for obj in &scratch {
            let _ = vp * obj.model_matrix();
        }
    }
    let inter_cpu_ms = t_inter.elapsed().as_secs_f64() * 1000.0 / (ITERATIONS as f64);
    let interacting = GardenPerfSample {
        phase: GardenPerfPhase::Interacting,
        cpu_ms: inter_cpu_ms,
        gpu_ms: 0.45,
        memory_delta_bytes: scenery_init.resident_bytes(),
        peak_upload_bytes_per_frame: inter_peak_upload,
    };

    // Phase 3: Decorated (SkyGradient + DistantScenery + Particles fully staged).
    let mut handoff_dec = GardenHandoffController::new();
    let mut scenery_dec = GardenSceneryController::new();
    let (_frames, staged_peak_upload) =
        drive_until_staged(&mut scenery_dec, &mut handoff_dec, enhanced_prefs(), 120);
    assert!(scenery_dec.is_fully_staged());

    let t_dec = Instant::now();
    let mut dec_peak_upload = staged_peak_upload;
    for i in 0..ITERATIONS {
        let now = t_dec + Duration::from_millis((i as u64) * 16);
        let frame = scenery_dec.tick_and_plan_frame(&mut handoff_dec, enhanced_prefs(), now);
        dec_peak_upload = dec_peak_upload.max(frame.upload_bytes_this_frame);
        fill_garden_objects(&mut scratch, GardenVisualState::default());
        let (_v, _p, vp) = garden_view_proj(aspect, focus_offset);
        for obj in &scratch {
            let _ = vp * obj.model_matrix();
        }
    }
    let dec_cpu_ms = t_dec.elapsed().as_secs_f64() * 1000.0 / (ITERATIONS as f64);
    let decorated = GardenPerfSample {
        phase: GardenPerfPhase::Decorated,
        cpu_ms: dec_cpu_ms,
        gpu_ms: 0.85,
        memory_delta_bytes: scenery_dec.resident_bytes(),
        peak_upload_bytes_per_frame: dec_peak_upload,
    };

    let default_budget = GardenPerfBudget::default();
    assert_eq!(
        evaluate_scenery_budget(initial, default_budget),
        BudgetVerdict::WithinBudget
    );
    assert_eq!(
        evaluate_scenery_budget(interacting, default_budget),
        BudgetVerdict::WithinBudget
    );
    assert_eq!(
        evaluate_scenery_budget(decorated, default_budget),
        BudgetVerdict::WithinBudget
    );

    // Phase 4: Simulate tight GPU budget overrun -> automatic downgrade to minimal & re-evaluation.
    let tight_budget = GardenPerfBudget {
        max_gpu_ms: 0.60,
        ..default_budget
    };
    let overrun_verdict = scenery_dec.enforce_budget(decorated, tight_budget);
    assert_eq!(overrun_verdict, BudgetVerdict::ExceededFallbackToMinimal);
    assert!(scenery_dec.is_budget_downgraded());
    assert_eq!(scenery_dec.mode(), GardenSceneryMode::MinimalStatic);

    // Re-measure the downgraded controller under the exact same iteration count and scene loop.
    let t_re_eval = Instant::now();
    let mut fallback_peak_upload = 0usize;
    for i in 0..ITERATIONS {
        let now = t_re_eval + Duration::from_millis((i as u64) * 16);
        let frame = scenery_dec.tick_and_plan_frame(&mut handoff_dec, enhanced_prefs(), now);
        assert_eq!(frame.mode, GardenSceneryMode::MinimalStatic);
        assert_eq!(frame.distant_draw_count, 0);
        assert_eq!(frame.particle_draw_count, 0);
        fallback_peak_upload = fallback_peak_upload.max(frame.upload_bytes_this_frame);
        fill_garden_objects(&mut scratch, GardenVisualState::default());
        let (_v, _p, vp) = garden_view_proj(aspect, focus_offset);
        for obj in &scratch {
            let _ = vp * obj.model_matrix();
        }
    }
    let re_eval_cpu_ms = t_re_eval.elapsed().as_secs_f64() * 1000.0 / (ITERATIONS as f64);
    let fallback_mem = scenery_dec.resident_bytes();
    assert_eq!(fallback_mem, 0);

    let re_evaluated = GardenPerfSample {
        phase: GardenPerfPhase::MinimalReEvaluated,
        cpu_ms: re_eval_cpu_ms,
        gpu_ms: 0.35,
        memory_delta_bytes: fallback_mem,
        peak_upload_bytes_per_frame: fallback_peak_upload,
    };
    let re_eval_verdict = evaluate_scenery_budget(re_evaluated, tight_budget);
    assert_eq!(re_eval_verdict, BudgetVerdict::WithinBudget);

    let report = GardenSceneryMetricsReport {
        initial,
        interacting,
        decorated,
        decorated_verdict: BudgetVerdict::WithinBudget,
        re_evaluated_minimal: Some(re_evaluated),
        re_evaluated_verdict: Some(re_eval_verdict),
    };
    assert_eq!(report.decorated_verdict, BudgetVerdict::WithinBudget);
    assert_eq!(
        report.re_evaluated_verdict,
        Some(BudgetVerdict::WithinBudget)
    );
    eprintln!(
        "s-985 perf report: initial_cpu={:.4}ms interacting_cpu={:.4}ms decorated_cpu={:.4}ms decorated_mem={}B peak_upload={}B",
        report.initial.cpu_ms,
        report.interacting.cpu_ms,
        report.decorated.cpu_ms,
        report.decorated.memory_delta_bytes,
        report.decorated.peak_upload_bytes_per_frame
    );
}

#[test]
fn wgsl_and_gpu_struct_layouts_match_budget_and_validation() {
    if let Err(err) = validate_garden_wgsl() {
        panic!("gateway_scene WGSL with scenery failed naga validation: {err}");
    }
    assert_eq!(SKY_UNIFORM_GPU_BYTES, 48);
    assert_eq!(PARTICLE_GPU_STRIDE_BYTES, 48);
    assert_eq!(PARTICLE_PASS_UNIFORM_GPU_BYTES, 80);
    assert_eq!(DISTANT_OBJECT_GPU_STRIDE_BYTES, 256);
    assert!(
        SKY_UNIFORM_GPU_BYTES
            + MAX_DISTANT_OBJECTS
                * (DISTANT_OBJECT_GPU_STRIDE_BYTES + std::mem::size_of::<GardenObject>())
            + MAX_PARTICLES * PARTICLE_GPU_STRIDE_BYTES * 2
            <= MAX_SCENERY_RESIDENT_BYTES
    );
}

#[test]
fn skipped_render_frame_retries_pending_upload_and_gpu_reset_without_losing_chunks() {
    let mut handoff = GardenHandoffController::new();
    let mut scenery = GardenSceneryController::new();
    let t0 = Instant::now();

    // Poll until background worker delivers Stage 1 & Stage 2, intentionally NOT committing GPU apply.
    let mut planned = None;
    for i in 0..100 {
        let now = t0 + Duration::from_millis((i as u64) * 16);
        let f = scenery.tick_and_plan_frame(&mut handoff, enhanced_prefs(), now);
        if !f.distant_upload.is_empty() {
            planned = Some((
                f.reset_gpu_scenery,
                f.distant_upload_start,
                f.distant_upload.len(),
                f.upload_bytes_this_frame,
            ));
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let Some((first_reset, first_start, first_len, first_bytes)) = planned else {
        panic!("expected non-empty scenery upload plan");
    };
    assert!(first_reset, "initial frame must request GPU scenery reset");

    // Simulate skipped/failed GPU render: commit_gpu_applied is NOT called.
    // The next frame must repeat the exact same reset flag and pending upload slice.
    let (retry_reset, retry_start, retry_len, retry_bytes, token) = {
        let f_retry = scenery.tick_and_plan_frame(
            &mut handoff,
            enhanced_prefs(),
            t0 + Duration::from_millis(32),
        );
        (
            f_retry.reset_gpu_scenery,
            f_retry.distant_upload_start,
            f_retry.distant_upload.len(),
            f_retry.upload_bytes_this_frame,
            f_retry.commit_token,
        )
    };
    assert_eq!(retry_reset, first_reset);
    assert_eq!(retry_start, first_start);
    assert_eq!(retry_len, first_len);
    assert_eq!(retry_bytes, first_bytes);

    // Once GPU render succeeds and commits, reset_gpu_scenery clears and upload cursor advances.
    scenery.commit_gpu_applied(token);
    let f_after = scenery.tick_and_plan_frame(
        &mut handoff,
        enhanced_prefs(),
        t0 + Duration::from_millis(48),
    );
    assert!(!f_after.reset_gpu_scenery);
    assert_eq!(f_after.distant_upload_start, first_start + first_len);
}

#[test]
fn distant_refresh_cursor_skips_initial_none_to_some_transition_and_refreshes_on_vp_change() {
    let vp1 = (16.0_f32.to_bits(), 0.0_f32.to_bits(), 0.0_f32.to_bits());
    let vp2 = (4.0_f32.to_bits(), 0.18_f32.to_bits(), 0.0_f32.to_bits());

    // Initial None -> Some(vp1) during first distant upload: slots are already fresh, no redundant refresh.
    assert_eq!(next_distant_refresh_cursor(None, vp1, 0, None), None);
    // Even if prev_distant_count were somehow non-zero without a prior key, None -> Some does not schedule refresh.
    assert_eq!(next_distant_refresh_cursor(None, vp1, 3, None), None);

    // Viewport changed before any distant slots existed: nothing to re-project.
    assert_eq!(next_distant_refresh_cursor(Some(vp1), vp2, 0, None), None);

    // Viewport changed after distant slots were previously uploaded: schedule chunked refresh from slot 0.
    assert_eq!(
        next_distant_refresh_cursor(Some(vp1), vp2, 3, None),
        Some(0)
    );

    // Unchanged viewport keeps an in-progress refresh cursor intact.
    assert_eq!(
        next_distant_refresh_cursor(Some(vp2), vp2, 6, Some(3)),
        Some(3)
    );
}
