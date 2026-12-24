//! Background-thread async PSO compiler and BLAKE3-keyed pipeline cache for Dual-AST shaders
//! (E1-2 · s-1049).
//!
//! # Guarantees
//! - Never blocks the main render loop (VR 90–120Hz): compilation runs on bounded background
//!   worker threads (`MAX_CONCURRENT_PSO_BUILDS`), and the main thread only calls non-blocking
//!   [`AsyncPsoCacheCore::request`] / [`AsyncPsoCacheCore::poll_completed`].
//! - Keys compiled pipelines by deterministic BLAKE3 hash of emitted WGSL so identical shader
//!   graphs reuse cached PSOs without recompiling.
//! - Pre-validates WGSL via `wgpu::naga` (`ValidationFlags::all()`) in parallel and serializes
//!   the shared `wgpu::Device` `Validation` error scope (`push_error_scope` / `pop_error_scope`)
//!   with a dedicated mutex so concurrent worker threads can never misattribute device validation
//!   errors across shaders.
//! - Catches worker panics via `catch_unwind` so `in_flight` slots never leak and failing shaders
//!   transition fail-closed to [`PsoBuildState::Failed`].
//! - Enforces hard concurrency, pending-queue, `Ready` LRU cache, and `Failed` LRU cache ceilings.
//!
//! # Non-guarantees
//! - Disk persistence or network sharing of compiled pipeline caches.
//! - Execution of raw user-authored WGSL bypassing `shader_ast::wgsl_emit`.

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::{mpsc, Arc, Mutex};

use alchemy_shared_sim::MAX_SHADER_TEX_SLOTS;

/// Vertex stride matching `scene::MeshVertex` (`position: vec3 + normal: vec3 + tangent: vec4 + uv0: vec2 = 48 B`).
const DUAL_AST_VERTEX_STRIDE: wgpu::BufferAddress = (3 + 3 + 4 + 2) * 4;

/// Maximum concurrent background PSO compile threads (protects VR frame pacing).
pub const MAX_CONCURRENT_PSO_BUILDS: usize = 2;

/// Maximum queued compile requests waiting for a worker slot.
pub const MAX_PENDING_PSO_QUEUE: usize = 16;

/// Maximum resident `Ready` pipelines retained in LRU cache.
pub const MAX_CACHED_PSOS: usize = 64;

/// Maximum `Failed` error records retained in LRU cache (prevents unbounded growth).
pub const MAX_FAILED_PSOS: usize = 64;

/// Deterministic 32-byte BLAKE3 key of an emitted Dual-AST WGSL source.
pub type WgslHash = [u8; 32];

/// Compute deterministic BLAKE3 cache key for an emitted WGSL string.
#[inline]
#[must_use]
pub fn wgsl_blake3_hash(wgsl: &str) -> WgslHash {
    *blake3::hash(wgsl.as_bytes()).as_bytes()
}

/// Lifecycle state of a Dual-AST PSO keyed by [`WgslHash`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PsoBuildState {
    /// No compile has been requested for this hash (or queue was temporarily full).
    NotRequested,
    /// Queued or actively compiling on a background thread; draw path must use fallback.
    Pending,
    /// Pipeline compiled cleanly and is ready for immediate draw binding.
    Ready,
    /// Validation or wgpu pipeline creation failed; draw path must stay on safe fallback.
    Failed(Arc<str>),
}

enum CacheEntry<T> {
    Pending,
    Ready { value: T, last_used: u64 },
    Failed { reason: Arc<str>, last_used: u64 },
}

type CompileFn<T> = Arc<dyn Fn(&str) -> Result<T, String> + Send + Sync>;

/// Generic background PSO compilation queue and BLAKE3-keyed LRU cache (E1-2 · s-1049).
pub struct AsyncPsoCacheCore<T: Send + 'static> {
    compiler: CompileFn<T>,
    max_concurrent: usize,
    max_cached: usize,
    max_failed: usize,
    in_flight: usize,
    tx: mpsc::Sender<(WgslHash, Result<T, String>)>,
    rx: mpsc::Receiver<(WgslHash, Result<T, String>)>,
    pending_queue: VecDeque<(WgslHash, String)>,
    entries: HashMap<WgslHash, CacheEntry<T>>,
    access_tick: u64,
    compile_dispatch_count: u64,
}

impl<T: Send + 'static> AsyncPsoCacheCore<T> {
    /// Construct a cache with a custom compiler closure (used by both wgpu production and tests).
    #[must_use]
    pub fn new(compiler: CompileFn<T>, max_concurrent: usize, max_cached: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        let max_cached = max_cached.max(1);
        Self {
            compiler,
            max_concurrent: max_concurrent.max(1),
            max_cached,
            max_failed: MAX_FAILED_PSOS.min(max_cached.max(8)),
            in_flight: 0,
            tx,
            rx,
            pending_queue: VecDeque::new(),
            entries: HashMap::new(),
            access_tick: 0,
            compile_dispatch_count: 0,
        }
    }

    /// Request a PSO for `(hash, wgsl)` without blocking (zero heap allocation on cache hit).
    ///
    /// - Returns `Ready` on cache hit (refreshing LRU recency).
    /// - Returns `Pending` if already in flight / queued, or newly dispatched.
    /// - Returns `Failed` if this exact WGSL hash already failed validation/compilation.
    /// - Returns `NotRequested` only when the pending queue is at [`MAX_PENDING_PSO_QUEUE`].
    pub fn request(&mut self, hash: WgslHash, wgsl: &str) -> PsoBuildState {
        if let Some(entry) = self.entries.get_mut(&hash) {
            return match entry {
                CacheEntry::Pending => PsoBuildState::Pending,
                CacheEntry::Ready { last_used, .. } => {
                    self.access_tick = self.access_tick.wrapping_add(1);
                    *last_used = self.access_tick;
                    PsoBuildState::Ready
                }
                CacheEntry::Failed { reason, last_used } => {
                    self.access_tick = self.access_tick.wrapping_add(1);
                    *last_used = self.access_tick;
                    PsoBuildState::Failed(Arc::clone(reason))
                }
            };
        }

        if self.in_flight < self.max_concurrent {
            self.entries.insert(hash, CacheEntry::Pending);
            self.spawn_worker(hash, wgsl.to_owned());
            return self.state(&hash);
        }

        if self.pending_queue.len() >= MAX_PENDING_PSO_QUEUE {
            return PsoBuildState::NotRequested;
        }
        self.entries.insert(hash, CacheEntry::Pending);
        self.pending_queue.push_back((hash, wgsl.to_owned()));
        PsoBuildState::Pending
    }

    /// Drain all finished background compilations without blocking and launch queued work.
    /// Returns the number of newly settled (`Ready` or `Failed`) entries.
    pub fn poll_completed(&mut self) -> usize {
        let mut completed = 0usize;
        while let Ok((hash, outcome)) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            completed += 1;
            self.access_tick = self.access_tick.wrapping_add(1);
            match outcome {
                Ok(value) => {
                    self.entries.insert(
                        hash,
                        CacheEntry::Ready {
                            value,
                            last_used: self.access_tick,
                        },
                    );
                    self.evict_ready_if_over_cap(hash);
                }
                Err(reason) => {
                    log::warn!("Dual-AST async PSO build failed (fallback active): {reason}");
                    self.entries.insert(
                        hash,
                        CacheEntry::Failed {
                            reason: Arc::from(reason),
                            last_used: self.access_tick,
                        },
                    );
                    self.evict_failed_if_over_cap(hash);
                }
            }
        }

        while self.in_flight < self.max_concurrent {
            let Some((next_hash, next_wgsl)) = self.pending_queue.pop_front() else {
                break;
            };
            self.spawn_worker(next_hash, next_wgsl);
        }
        completed
    }

    /// Inspect current lifecycle state for `hash`.
    #[must_use]
    pub fn state(&self, hash: &WgslHash) -> PsoBuildState {
        match self.entries.get(hash) {
            None => PsoBuildState::NotRequested,
            Some(CacheEntry::Pending) => PsoBuildState::Pending,
            Some(CacheEntry::Ready { .. }) => PsoBuildState::Ready,
            Some(CacheEntry::Failed { reason, .. }) => PsoBuildState::Failed(Arc::clone(reason)),
        }
    }

    /// Borrow the compiled pipeline when `Ready`; returns `None` while `Pending` or `Failed`
    /// so callers cleanly route to standard PBS / lilToon fallback.
    #[inline]
    #[must_use]
    pub fn get_ready(&self, hash: &WgslHash) -> Option<&T> {
        match self.entries.get(hash) {
            Some(CacheEntry::Ready { value, .. }) => Some(value),
            _ => None,
        }
    }

    /// Current number of active background compilation threads.
    // テスト専用 (s-1049): 同時ビルド上限・状態遷移の単体テスト検証用
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    #[must_use]
    pub fn in_flight_count(&self) -> usize {
        self.in_flight
    }

    /// Current number of requests waiting in the bounded pending queue.
    // テスト専用 (s-1049): キュー待ち数の単体テスト検証用
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    #[must_use]
    pub fn pending_queue_len(&self) -> usize {
        self.pending_queue.len()
    }

    /// Number of currently resident `Ready` pipelines.
    // テスト専用 (s-1049): LRU キャッシュ上限の単体テスト検証用
    #[cfg_attr(not(test), allow(dead_code))]
    #[must_use]
    pub fn cached_ready_count(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e, CacheEntry::Ready { .. }))
            .count()
    }

    /// Number of currently resident `Failed` entries.
    // テスト専用 (s-1049): Failed LRU 上限の単体テスト検証用
    #[cfg_attr(not(test), allow(dead_code))]
    #[must_use]
    pub fn cached_failed_count(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e, CacheEntry::Failed { .. }))
            .count()
    }

    /// Total number of background PSO compile jobs dispatched since cache creation (s-1050).
    // テスト専用 (s-1050): パラメータ更新時に PSO 再ビルド回数が 0 であることを検証
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    #[must_use]
    pub fn compile_dispatch_count(&self) -> u64 {
        self.compile_dispatch_count
    }

    fn spawn_worker(&mut self, hash: WgslHash, wgsl: String) {
        self.compile_dispatch_count = self.compile_dispatch_count.wrapping_add(1);
        let compiler = Arc::clone(&self.compiler);
        let tx = self.tx.clone();
        let spawn_res = std::thread::Builder::new()
            .name("dual-ast-pso".to_owned())
            .spawn(move || {
                let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    compiler(&wgsl)
                })) {
                    Ok(res) => res,
                    Err(_) => Err("PSO compiler worker thread panicked".to_owned()),
                };
                let _ = tx.send((hash, outcome));
            });
        match spawn_res {
            Ok(_) => {
                self.in_flight += 1;
            }
            Err(err) => {
                let reason = format!("failed to spawn PSO worker thread: {err}");
                log::warn!("{reason}");
                self.access_tick = self.access_tick.wrapping_add(1);
                self.entries.insert(
                    hash,
                    CacheEntry::Failed {
                        reason: Arc::from(reason),
                        last_used: self.access_tick,
                    },
                );
                self.evict_failed_if_over_cap(hash);
            }
        }
    }

    fn evict_ready_if_over_cap(&mut self, keep: WgslHash) {
        while self.cached_ready_count() > self.max_cached {
            let victim = self
                .entries
                .iter()
                .filter_map(|(&k, v)| match v {
                    CacheEntry::Ready { last_used, .. } if k != keep => Some((k, *last_used)),
                    _ => None,
                })
                .min_by_key(|&(_, tick)| tick)
                .map(|(k, _)| k);
            let Some(victim_key) = victim else {
                break;
            };
            self.entries.remove(&victim_key);
        }
    }

    fn evict_failed_if_over_cap(&mut self, keep: WgslHash) {
        while self.cached_failed_count() > self.max_failed {
            let victim = self
                .entries
                .iter()
                .filter_map(|(&k, v)| match v {
                    CacheEntry::Failed { last_used, .. } if k != keep => Some((k, *last_used)),
                    _ => None,
                })
                .min_by_key(|&(_, tick)| tick)
                .map(|(k, _)| k);
            let Some(victim_key) = victim else {
                break;
            };
            self.entries.remove(&victim_key);
        }
    }
}

/// Production wgpu Dual-AST pipeline cache (E1-2 · s-1049).
pub type DualAstPsoCache = AsyncPsoCacheCore<Arc<wgpu::RenderPipeline>>;

impl DualAstPsoCache {
    /// Create a production wgpu async PSO cache sharing `device`, `pipeline_layout`,
    /// and `surface_format` with [`crate::scene::gpu::SceneGpu`].
    #[must_use]
    pub fn new_wgpu(
        device: wgpu::Device,
        pipeline_layout: Arc<wgpu::PipelineLayout>,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let device_scope_lock = Arc::new(Mutex::new(()));
        let compiler: CompileFn<Arc<wgpu::RenderPipeline>> = Arc::new(move |wgsl: &str| {
            // CPU naga validation runs in parallel; serialize only the shared Device error scope.
            validate_dual_ast_wgsl(wgsl)?;
            let _guard = device_scope_lock
                .lock()
                .map_err(|_| "wgpu error-scope mutex poisoned".to_owned())?;
            compile_dual_ast_pipeline_validated(
                &device,
                &pipeline_layout,
                surface_format,
                wgsl,
                "dual-ast-pipeline",
            )
            .map(Arc::new)
        });
        Self::new(compiler, MAX_CONCURRENT_PSO_BUILDS, MAX_CACHED_PSOS)
    }
}

/// Parse and validate emitted Dual-AST WGSL with `wgpu::naga`, verifying `vs_main` and `fs_main`
/// entry points and full uniformity / type rules without requiring a GPU adapter.
pub fn validate_dual_ast_wgsl(wgsl: &str) -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(wgsl)
        .map_err(|e| format!("naga WGSL parse error: {e}"))?;
    for required in ["vs_main", "fs_main"] {
        if !module.entry_points.iter().any(|ep| ep.name == required) {
            return Err(format!("missing required WGSL entry point `{required}`"));
        }
    }
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::empty(),
    );
    validator
        .validate(&module)
        .map_err(|e| format!("naga WGSL validation error: {e}"))?;
    Ok(())
}

/// Create the shared `@group(1)` bind group layout for all Dual-AST generated shaders
/// (`binding 0 = sampler`, `binding 1 = DualAstParams` uniform, `binding 2..=9 = 8x texture_2d<f32>`).
pub fn create_dual_ast_material_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let mut entries = Vec::with_capacity(2 + MAX_SHADER_TEX_SLOTS);
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    });
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 1,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    });
    for slot in 0..MAX_SHADER_TEX_SLOTS {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: (2 + slot) as u32,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("material-dual-ast-bgl"),
        entries: &entries,
    })
}

/// Validate and compile a Dual-AST WGSL module into a `wgpu::RenderPipeline` inside a
/// `Validation` error scope so any device validation error fails closed cleanly.
// テスト専用 (s-1049): 単発 wgpu バリデーションスコープ検証テスト用
#[cfg_attr(not(test), allow(dead_code))]
pub fn compile_dual_ast_pipeline(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    surface_format: wgpu::TextureFormat,
    wgsl: &str,
    label: &str,
) -> Result<wgpu::RenderPipeline, String> {
    validate_dual_ast_wgsl(wgsl)?;
    compile_dual_ast_pipeline_validated(device, pipeline_layout, surface_format, wgsl, label)
}

fn compile_dual_ast_pipeline_validated(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    surface_format: wgpu::TextureFormat,
    wgsl: &str,
    label: &str,
) -> Result<wgpu::RenderPipeline, String> {
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: DUAL_AST_VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32x3,
                    2 => Float32x4,
                    3 => Float32x2,
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    let validation_err = pollster::block_on(device.pop_error_scope());
    if let Some(err) = validation_err {
        return Err(format!("wgpu validation error: {err}"));
    }
    Ok(pipeline)
}
