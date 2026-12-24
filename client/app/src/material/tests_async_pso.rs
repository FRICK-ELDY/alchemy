//! Unit and GPU validation tests for Dual-AST WGSL naga validation, `AsyncPsoCacheCore`
//! concurrency / queue / LRU / panic / failed-cap invariants, and wgpu error-scope compilation
//! (s-1049).

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use alchemy_shared_sim::{builtin_liltoon_dsl, builtin_pbs_dsl, emit_wgsl, parse_shader_dsl};

use super::async_pso::{
    compile_dual_ast_pipeline, create_dual_ast_material_bgl, validate_dual_ast_wgsl,
    wgsl_blake3_hash, AsyncPsoCacheCore, PsoBuildState, MAX_CONCURRENT_PSO_BUILDS,
    MAX_PENDING_PSO_QUEUE,
};

fn emit_from_dsl(dsl: &str) -> Result<String, String> {
    let graph = parse_shader_dsl(dsl).map_err(|e| format!("parse error: {e:?}"))?;
    let emitted = emit_wgsl(&graph).map_err(|e| format!("emit error: {e:?}"))?;
    Ok(emitted.wgsl)
}

fn wait_until_settled<T: Send + 'static>(
    cache: &mut AsyncPsoCacheCore<T>,
    hash: [u8; 32],
) -> PsoBuildState {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cache.poll_completed();
        let st = cache.state(&hash);
        if !matches!(st, PsoBuildState::Pending) {
            return st;
        }
        assert!(Instant::now() < deadline, "async PSO build timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn make_test_device() -> Option<(wgpu::Device, wgpu::TextureFormat)> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .or_else(|| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
    })?;
    let (device, _queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .ok()?;
    Some((device, wgpu::TextureFormat::Bgra8UnormSrgb))
}

#[test]
fn naga_validates_builtin_liltoon_and_pbs_emitted_wgsl() -> Result<(), String> {
    let liltoon_wgsl = emit_from_dsl(builtin_liltoon_dsl())?;
    validate_dual_ast_wgsl(&liltoon_wgsl)?;
    let pbs_wgsl = emit_from_dsl(builtin_pbs_dsl())?;
    validate_dual_ast_wgsl(&pbs_wgsl)?;
    Ok(())
}

#[test]
fn naga_validates_custom_multi_texture_cutout_emitted_wgsl() -> Result<(), String> {
    let dsl = r#"
param ColorTint: color = color(1.0, 0.9, 0.8, 1.0);
param Cutoff: float = 0.5 range(0.0, 1.0);
tex MainTex;
tex MaskTex;
let coord: vec2 = uv0();
let c: color = sample_tex2d(MainTex, coord);
let m: color = sample_tex2d(MaskTex, coord);
let tinted: color = c * ColorTint;
let alpha: float = tinted.w * m.x;
let cut: float = step(Cutoff, alpha);
surface {
    albedo: tinted,
    alpha: cut,
    emission: color(0.1, 0.0, 0.0, 1.0),
}
"#;
    let wgsl = emit_from_dsl(dsl)?;
    validate_dual_ast_wgsl(&wgsl)?;
    Ok(())
}

#[test]
fn naga_rejects_malformed_wgsl_and_missing_entry_point() {
    assert!(validate_dual_ast_wgsl("not valid wgsl @@@").is_err());
    assert!(validate_dual_ast_wgsl(
        "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(0.0); }"
    )
    .is_err());
}

#[test]
fn wgpu_compiles_valid_and_rejects_invalid_dual_ast_wgsl() -> Result<(), String> {
    let Some((device, format)) = make_test_device() else {
        return Ok(());
    };
    let draw_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("test-draw-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let dual_ast_bgl = create_dual_ast_material_bgl(&device);
    let lights_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("test-lights-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("test-dual-ast-layout"),
        bind_group_layouts: &[&draw_bgl, &dual_ast_bgl, &lights_bgl],
        push_constant_ranges: &[],
    });

    for (name, dsl) in [
        ("builtin-liltoon", builtin_liltoon_dsl()),
        ("builtin-pbs", builtin_pbs_dsl()),
    ] {
        let wgsl = emit_from_dsl(dsl)?;
        compile_dual_ast_pipeline(&device, &layout, format, &wgsl, name)
            .map_err(|e| format!("{name} wgpu compile failed: {e}"))?;
    }
    assert!(compile_dual_ast_pipeline(&device, &layout, format, "broken wgsl", "bad").is_err());
    Ok(())
}

#[test]
fn async_pso_transitions_pending_to_ready_and_reuses_blake3_cache() -> Result<(), String> {
    let compile_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&compile_calls);
    let mut cache = AsyncPsoCacheCore::new(
        Arc::new(move |wgsl: &str| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(wgsl.len())
        }),
        MAX_CONCURRENT_PSO_BUILDS,
        8,
    );
    let wgsl = emit_from_dsl(builtin_pbs_dsl())?;
    let hash = wgsl_blake3_hash(&wgsl);

    assert_eq!(cache.state(&hash), PsoBuildState::NotRequested);
    assert_eq!(cache.request(hash, &wgsl), PsoBuildState::Pending);
    assert_eq!(wait_until_settled(&mut cache, hash), PsoBuildState::Ready);
    assert_eq!(cache.get_ready(&hash), Some(&wgsl.len()));
    assert_eq!(cache.request(hash, &wgsl), PsoBuildState::Ready);
    assert_eq!(compile_calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn async_pso_failure_and_worker_panic_both_fail_closed_without_leaking_in_flight() {
    let mut cache = AsyncPsoCacheCore::<usize>::new(
        Arc::new(|wgsl: &str| {
            if wgsl == "panic" {
                panic!("simulated worker panic");
            }
            Err("validation failed".to_owned())
        }),
        2,
        8,
    );

    let h_err = wgsl_blake3_hash("bad");
    assert_eq!(cache.request(h_err, "bad"), PsoBuildState::Pending);
    assert!(matches!(
        wait_until_settled(&mut cache, h_err),
        PsoBuildState::Failed(_)
    ));
    assert!(cache.get_ready(&h_err).is_none());

    let h_panic = wgsl_blake3_hash("panic");
    assert_eq!(cache.request(h_panic, "panic"), PsoBuildState::Pending);
    assert!(matches!(
        wait_until_settled(&mut cache, h_panic),
        PsoBuildState::Failed(msg) if msg.contains("panicked")
    ));
    assert_eq!(cache.in_flight_count(), 0);
}

#[test]
fn async_pso_enforces_concurrency_cap_and_pending_queue_saturation() {
    let gate = Arc::new(Barrier::new(3));
    let gate_worker = Arc::clone(&gate);
    let mut cache = AsyncPsoCacheCore::new(
        Arc::new(move |wgsl: &str| {
            if wgsl.starts_with("block-") {
                gate_worker.wait();
            }
            Ok(wgsl.len())
        }),
        MAX_CONCURRENT_PSO_BUILDS,
        32,
    );

    let h0 = wgsl_blake3_hash("block-0");
    let h1 = wgsl_blake3_hash("block-1");
    assert_eq!(cache.request(h0, "block-0"), PsoBuildState::Pending);
    assert_eq!(cache.request(h1, "block-1"), PsoBuildState::Pending);
    assert_eq!(cache.in_flight_count(), 2);

    for i in 0..MAX_PENDING_PSO_QUEUE {
        let src = format!("queued-{i}");
        assert_eq!(
            cache.request(wgsl_blake3_hash(&src), &src),
            PsoBuildState::Pending
        );
    }
    assert_eq!(cache.pending_queue_len(), MAX_PENDING_PSO_QUEUE);

    let overflow_src = "overflow-item";
    let overflow_hash = wgsl_blake3_hash(overflow_src);
    assert_eq!(
        cache.request(overflow_hash, overflow_src),
        PsoBuildState::NotRequested
    );

    gate.wait();
    assert_eq!(wait_until_settled(&mut cache, h0), PsoBuildState::Ready);
    assert_eq!(wait_until_settled(&mut cache, h1), PsoBuildState::Ready);
    let last_q = format!("queued-{}", MAX_PENDING_PSO_QUEUE - 1);
    assert_eq!(
        wait_until_settled(&mut cache, wgsl_blake3_hash(&last_q)),
        PsoBuildState::Ready
    );
    assert_eq!(
        cache.request(overflow_hash, overflow_src),
        PsoBuildState::Pending
    );
    assert_eq!(
        wait_until_settled(&mut cache, overflow_hash),
        PsoBuildState::Ready
    );
}

#[test]
fn async_pso_evicts_lru_ready_and_failed_entries_at_capacity() {
    let mut ready_cache = AsyncPsoCacheCore::new(Arc::new(|w: &str| Ok(w.len())), 1, 2);
    let h1 = wgsl_blake3_hash("s1");
    let h2 = wgsl_blake3_hash("s2");
    let h3 = wgsl_blake3_hash("s3");

    ready_cache.request(h1, "s1");
    assert_eq!(
        wait_until_settled(&mut ready_cache, h1),
        PsoBuildState::Ready
    );
    ready_cache.request(h2, "s2");
    assert_eq!(
        wait_until_settled(&mut ready_cache, h2),
        PsoBuildState::Ready
    );
    assert_eq!(ready_cache.request(h1, "s1"), PsoBuildState::Ready);
    ready_cache.request(h3, "s3");
    assert_eq!(
        wait_until_settled(&mut ready_cache, h3),
        PsoBuildState::Ready
    );

    assert_eq!(ready_cache.cached_ready_count(), 2);
    assert_eq!(ready_cache.state(&h1), PsoBuildState::Ready);
    assert_eq!(ready_cache.state(&h2), PsoBuildState::NotRequested);
    assert_eq!(ready_cache.state(&h3), PsoBuildState::Ready);

    let mut fail_cache =
        AsyncPsoCacheCore::<usize>::new(Arc::new(|_| Err("boom".to_owned())), 1, 2);
    for i in 0..12 {
        let src = format!("bad-{i}");
        let h = wgsl_blake3_hash(&src);
        fail_cache.request(h, &src);
        assert!(matches!(
            wait_until_settled(&mut fail_cache, h),
            PsoBuildState::Failed(_)
        ));
    }
    assert!(fail_cache.cached_failed_count() <= 8);
}
