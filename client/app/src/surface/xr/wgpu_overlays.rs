//! XR-only wgpu overlays: laser + controller render models (x0051).
//!
//! Guarantees: draw order world→controllers→SpatialLensGpu(dash)→laser is enforced by
//! the session caller; no `openxr` types here.
//! Non-guarantees: Dash paint (→ SpatialLensGpu · x00f8 S3); PBR; multiview.

use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};

use crate::mesh::{CpuSubmesh, CpuTexturedMesh};
use crate::spatial_lens::{LaserCursorKind, QuadraticBezier3};
use alchemy_client_core::gizmo::{GizmoMeshData, GizmoVertex};

pub const LASER_COLOR: [f32; 4] = [0.15, 0.95, 1.0, 1.0];

/// CPU-side draw description for a Bezier laser beam and its context-sensitive tip cursor (#556).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaserBeamDraw {
    pub curve: QuadraticBezier3,
    pub cursor: LaserCursorKind,
}

/// Max concurrent XR interaction lasers (Primary trigger on each hand).
pub const LASER_BEAM_SLOTS: usize = 2;

/// Frame-local handle returned by [`LaserBeamOverlay::prepare`] for per-eye / desktop draw.
#[derive(Clone, Copy, Debug)]
pub struct PreparedLaser {
    slot: usize,
    tip_pos: Vec3,
    cursor_radius: f32,
    cursor_color: [f32; 4],
}

/// Segment count for the quadratic Bezier laser tube (s-554).
pub const LASER_BEZIER_SEGMENTS: usize = 16;
const LASER_CURVE_RINGS: usize = LASER_BEZIER_SEGMENTS + 1;
const LASER_CURVE_SIDES: usize = 4;
pub(crate) const LASER_CURVE_VERTICES: usize = LASER_CURVE_RINGS * LASER_CURVE_SIDES;
const LASER_CURVE_INDICES: usize = LASER_BEZIER_SEGMENTS * LASER_CURVE_SIDES * 6;
const LASER_CURSOR_INDICES: usize = 24;

const TEX_WGSL: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    color: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
}
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = uniforms.mvp * vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    return out;
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv);
    return t * uniforms.color;
}
"#;

const FLAT_WGSL: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    color: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: Uniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
}
struct VsOut {
    @builtin(position) clip: vec4<f32>,
}
@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = uniforms.mvp * vec4<f32>(in.pos, 1.0);
    return out;
}
@fragment
fn fs_main(_in: VsOut) -> @location(0) vec4<f32> {
    return uniforms.color;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct OverlayUniforms {
    mvp: [[f32; 4]; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TexVertex {
    pos: [f32; 3],
    uv: [f32; 2],
}

struct GpuMesh {
    vbo: wgpu::Buffer,
    ibo: wgpu::Buffer,
    index_count: u32,
}

struct TexturedSubGpu {
    mesh: GpuMesh,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    factor: [f32; 4],
    node_index: usize,
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
}

pub struct GpuController {
    submeshes: Vec<TexturedSubGpu>,
}

/// Per-slot GPU resources so multiple beams can share one encoder/submit without VBO/UBO stomping.
struct LaserBeamSlot {
    curve_vbo: wgpu::Buffer,
    curve_ubo: wgpu::Buffer,
    curve_bg: wgpu::BindGroup,
    cursor_ubo: wgpu::Buffer,
    cursor_bg: wgpu::BindGroup,
}

/// Standalone pre-allocated Bezier laser + tip cursor overlay (shared by XR and Desktop · #556).
///
/// Up to [`LASER_BEAM_SLOTS`] beams can be prepared into distinct slots before the per-eye loop
/// so a single submit does not clobber earlier `queue.write_buffer` uploads.
pub struct LaserBeamOverlay {
    queue: wgpu::Queue,
    flat_pipeline: wgpu::RenderPipeline,
    curve_ibo: wgpu::Buffer,
    cursor_vbo: wgpu::Buffer,
    cursor_ibo: wgpu::Buffer,
    slots: [LaserBeamSlot; LASER_BEAM_SLOTS],
}

impl LaserBeamOverlay {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let flat_bgl = create_flat_bgl(device);
        let flat_pipeline = create_flat_pipeline(device, &flat_bgl, format);
        Self::from_flat_pipeline(device, queue.clone(), &flat_bgl, flat_pipeline)
    }

    fn from_flat_pipeline(
        device: &wgpu::Device,
        queue: wgpu::Queue,
        flat_bgl: &wgpu::BindGroupLayout,
        flat_pipeline: wgpu::RenderPipeline,
    ) -> Self {
        let (_, curve_ibo, _, _) = create_laser_curve_resources(device, flat_bgl);
        let (cursor_vbo, cursor_ibo, _, _) = create_laser_cursor_resources(device, flat_bgl);
        let slots = std::array::from_fn(|_| {
            let (curve_vbo, _, curve_ubo, curve_bg) =
                create_laser_curve_resources(device, flat_bgl);
            let (_, _, cursor_ubo, cursor_bg) = create_laser_cursor_resources(device, flat_bgl);
            LaserBeamSlot {
                curve_vbo,
                curve_ubo,
                curve_bg,
                cursor_ubo,
                cursor_bg,
            }
        });
        Self {
            queue,
            flat_pipeline,
            curve_ibo,
            cursor_vbo,
            cursor_ibo,
            slots,
        }
    }

    /// Uploads curve vertices into slot 0 (Desktop single-beam path).
    pub fn prepare(&self, draw: LaserBeamDraw, radius: f32) -> Option<PreparedLaser> {
        self.prepare_slot(0, draw, radius)
    }

    /// Uploads curve vertices into `slot` (`0..LASER_BEAM_SLOTS`) for multi-beam XR frames.
    pub fn prepare_slot(
        &self,
        slot: usize,
        draw: LaserBeamDraw,
        radius: f32,
    ) -> Option<PreparedLaser> {
        if slot >= LASER_BEAM_SLOTS {
            return None;
        }
        if !laser_curve_is_drawable(draw.curve, radius) {
            return None;
        }
        let verts = build_laser_curve_vertices(draw.curve, radius);
        let gpu = &self.slots[slot];
        self.queue
            .write_buffer(&gpu.curve_vbo, 0, bytemuck::cast_slice(&verts));
        let origin = Vec3::from_array(draw.curve.origin);
        let tip_pos = Vec3::from_array(draw.curve.target);
        let dist = (tip_pos - origin).length();
        Some(PreparedLaser {
            slot,
            tip_pos,
            cursor_radius: draw.cursor.tip_radius(dist),
            cursor_color: draw.cursor.color(),
        })
    }

    /// Prepare up to [`LASER_BEAM_SLOTS`] beams into distinct slots (call once before the eye loop).
    pub fn prepare_many(
        &self,
        draws: &[Option<LaserBeamDraw>],
        radius: f32,
    ) -> [Option<PreparedLaser>; LASER_BEAM_SLOTS] {
        let mut out = [None; LASER_BEAM_SLOTS];
        for (slot, draw) in draws.iter().flatten().enumerate().take(LASER_BEAM_SLOTS) {
            out[slot] = self.prepare_slot(slot, *draw, radius);
        }
        out
    }

    /// Draws the curve and tip cursor for a prepared slot (per-eye `view_proj` → slot UBO).
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        prepared: PreparedLaser,
    ) {
        let Some(gpu) = self.slots.get(prepared.slot) else {
            return;
        };
        write_uniforms(&self.queue, &gpu.curve_ubo, view_proj, LASER_COLOR);
        let cursor_model = Mat4::from_scale_rotation_translation(
            Vec3::splat(prepared.cursor_radius),
            Quat::IDENTITY,
            prepared.tip_pos,
        );
        write_uniforms(
            &self.queue,
            &gpu.cursor_ubo,
            view_proj * cursor_model,
            prepared.cursor_color,
        );
        let mut pass = begin_load_pass(encoder, color_view, depth_view, "overlay-laser-beam");
        pass.set_pipeline(&self.flat_pipeline);
        pass.set_bind_group(0, &gpu.curve_bg, &[]);
        pass.set_vertex_buffer(0, gpu.curve_vbo.slice(..));
        pass.set_index_buffer(self.curve_ibo.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..LASER_CURVE_INDICES as u32, 0, 0..1);

        pass.set_bind_group(0, &gpu.cursor_bg, &[]);
        pass.set_vertex_buffer(0, self.cursor_vbo.slice(..));
        pass.set_index_buffer(self.cursor_ibo.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..LASER_CURSOR_INDICES as u32, 0, 0..1);
    }
}

const GIZMO_WGSL: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    color: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: Uniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec4<f32>,
}
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
}
@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = uniforms.mvp * vec4<f32>(in.pos, 1.0);
    out.color = in.color;
    return out;
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

/// Single-draw-call 3D Gizmo overlay shared by Desktop & OpenXR surfaces (S14).
///
/// Renders depth-always vertex-colored triangles so handles remain visible over scene geometry.
pub struct GizmoOverlay {
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    ubo: wgpu::Buffer,
    bg: wgpu::BindGroup,
    vbo: wgpu::Buffer,
    ibo: wgpu::Buffer,
    vbo_cap: usize,
    ibo_cap: usize,
    index_count: u32,
    last_uploaded_gen: u64,
}

impl GizmoOverlay {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let flat_bgl = create_flat_bgl(device);
        let pipeline = create_gizmo_pipeline(device, &flat_bgl, format);
        let ubo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gizmo-overlay-ubo"),
            size: std::mem::size_of::<OverlayUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gizmo-overlay-bg"),
            layout: &flat_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ubo.as_entire_binding(),
            }],
        });
        let vbo_cap = 2048;
        let ibo_cap = 6144;
        let vbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gizmo-overlay-vbo"),
            size: (vbo_cap * std::mem::size_of::<GizmoVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ibo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gizmo-overlay-ibo"),
            size: (ibo_cap * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            queue: queue.clone(),
            pipeline,
            ubo,
            bg,
            vbo,
            ibo,
            vbo_cap,
            ibo_cap,
            index_count: 0,
            last_uploaded_gen: 0,
        }
    }

    /// Upload CPU-built [`GizmoMeshData`] once per frame (skipping GPU writes when generation matches).
    pub fn prepare(&mut self, device: &wgpu::Device, mesh: &GizmoMeshData) -> bool {
        if mesh.is_empty() {
            self.index_count = 0;
            self.last_uploaded_gen = 0;
            return false;
        }
        if mesh.generation != 0
            && mesh.generation == self.last_uploaded_gen
            && self.index_count == mesh.indices.len() as u32
        {
            return true;
        }
        if mesh.vertices.len() > self.vbo_cap {
            self.vbo_cap = mesh.vertices.len().next_power_of_two();
            self.vbo = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gizmo-overlay-vbo"),
                size: (self.vbo_cap * std::mem::size_of::<GizmoVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if mesh.indices.len() > self.ibo_cap {
            self.ibo_cap = mesh.indices.len().next_power_of_two();
            self.ibo = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gizmo-overlay-ibo"),
                size: (self.ibo_cap * std::mem::size_of::<u32>()) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        self.queue
            .write_buffer(&self.vbo, 0, bytemuck::cast_slice(&mesh.vertices));
        self.queue
            .write_buffer(&self.ibo, 0, bytemuck::cast_slice(&mesh.indices));
        self.index_count = mesh.indices.len() as u32;
        self.last_uploaded_gen = mesh.generation;
        true
    }

    /// Draw the prepared Gizmo mesh for a single eye / Desktop viewport.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
    ) {
        if self.index_count == 0 {
            return;
        }
        write_uniforms(&self.queue, &self.ubo, view_proj, [1.0, 1.0, 1.0, 1.0]);
        let mut pass = begin_load_pass(encoder, color_view, depth_view, "overlay-gizmo-3d");
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bg, &[]);
        pass.set_vertex_buffer(0, self.vbo.slice(..));
        pass.set_index_buffer(self.ibo.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..1);
    }
}

fn create_gizmo_pipeline(
    device: &wgpu::Device,
    flat_bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gizmo-overlay-shader"),
        source: wgpu::ShaderSource::Wgsl(GIZMO_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("gizmo-overlay-layout"),
        bind_group_layouts: &[flat_bgl],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("gizmo-overlay-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<GizmoVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 12,
                        shader_location: 1,
                    },
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::Always,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

/// Pipelines + laser geometry for XR overlays (Dash is SpatialLensGpu).
pub struct XrOverlays {
    device: wgpu::Device,
    queue: wgpu::Queue,
    tex_pipeline: wgpu::RenderPipeline,
    #[cfg(feature = "xr-emulator")]
    flat_pipeline: wgpu::RenderPipeline,
    tex_bgl: wgpu::BindGroupLayout,
    #[cfg(feature = "xr-emulator")]
    flat_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white_tex: wgpu::Texture,
    white_view: wgpu::TextureView,
    #[cfg(feature = "xr-emulator")]
    proxy_box_mesh: GpuMesh,
    laser: LaserBeamOverlay,
    gizmo: GizmoOverlay,
    /// Owned UBO/BG for in-flight `draw_solid` commands (cleared after submit).
    #[cfg(feature = "xr-emulator")]
    solid_keep: std::sync::Mutex<Vec<(wgpu::Buffer, wgpu::BindGroup)>>,
}

impl XrOverlays {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let device = device.clone();
        let queue = queue.clone();

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("xr-overlay-tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let flat_bgl = create_flat_bgl(&device);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("xr-overlay-samp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let tex_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("xr-overlay-tex"),
            source: wgpu::ShaderSource::Wgsl(TEX_WGSL.into()),
        });

        let tex_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("xr-overlay-tex-pl"),
            bind_group_layouts: &[&tex_bgl],
            push_constant_ranges: &[],
        });

        // Match SceneGpu (`Less`) — shared depth Load; LessEqual caused ash/SceneGpu mismatch.
        let depth_stencil = Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });

        let tex_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("xr-overlay-tex-pipe"),
            layout: Some(&tex_pl),
            vertex: wgpu::VertexState {
                module: &tex_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TexVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &tex_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let flat_pipeline = create_flat_pipeline(&device, &flat_bgl, format);
        #[cfg(feature = "xr-emulator")]
        let laser_flat_pipeline = flat_pipeline.clone();
        #[cfg(not(feature = "xr-emulator"))]
        let laser_flat_pipeline = flat_pipeline;

        let (white_tex, white_view) =
            create_rgba_texture(&device, &queue, &[255, 255, 255, 255], 1, 1);

        #[cfg(feature = "xr-emulator")]
        let proxy_box_mesh = upload_pos_mesh(&device, &unit_proxy_box_submesh())?;
        let laser = LaserBeamOverlay::from_flat_pipeline(
            &device,
            queue.clone(),
            &flat_bgl,
            laser_flat_pipeline,
        );
        let gizmo = GizmoOverlay::new(&device, &queue, format);

        Ok(Self {
            device,
            queue,
            tex_pipeline,
            #[cfg(feature = "xr-emulator")]
            flat_pipeline,
            tex_bgl,
            #[cfg(feature = "xr-emulator")]
            flat_bgl,
            sampler,
            white_tex,
            white_view,
            #[cfg(feature = "xr-emulator")]
            proxy_box_mesh,
            laser,
            gizmo,
            #[cfg(feature = "xr-emulator")]
            solid_keep: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// Drop ephemeral solid UBO/BG after the encoder that used them has been submitted.
    #[cfg(feature = "xr-emulator")]
    pub fn recycle_solid_scratch(&self) {
        if let Ok(mut slot) = self.solid_keep.lock() {
            slot.clear();
        }
    }

    pub fn upload_controller(&self, mesh: &CpuTexturedMesh) -> Result<GpuController> {
        let mut submeshes = Vec::with_capacity(mesh.submeshes.len());
        for sub in &mesh.submeshes {
            submeshes.push(self.upload_textured_sub(sub)?);
        }
        Ok(GpuController { submeshes })
    }

    fn upload_textured_sub(&self, sub: &CpuSubmesh) -> Result<TexturedSubGpu> {
        let mesh = upload_textured_mesh(&self.device, sub)?;
        let (tex, view) = match &sub.base_color {
            Some(img) => create_rgba_texture(
                &self.device,
                &self.queue,
                &img.pixels,
                img.width,
                img.height,
            ),
            None => (self.white_tex.clone(), self.white_view.clone()),
        };
        let uniform = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("xr-ctrl-ubo"),
            size: std::mem::size_of::<OverlayUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("xr-ctrl-bg"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Ok(TexturedSubGpu {
            mesh,
            uniform,
            bind_group,
            factor: sub.base_color_factor,
            node_index: sub.node_index,
            _texture: tex,
            _view: view,
        })
    }

    /// One pass for all controllers; caller supplies slices (no owned Vec) via `emit`.
    pub fn draw_controllers(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        mut emit: impl FnMut(&mut dyn FnMut(&GpuController, Mat4, &[Mat4], &[bool])),
    ) {
        let mut pass = begin_load_pass(encoder, color_view, depth_view, "xr-overlay-ctrl");
        pass.set_pipeline(&self.tex_pipeline);
        emit(&mut |gpu, root, worlds, visible| {
            for sub in &gpu.submeshes {
                if !visible.get(sub.node_index).copied().unwrap_or(false) {
                    continue;
                }
                let node_world = worlds
                    .get(sub.node_index)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                let mvp = view_proj * root * node_world;
                write_uniforms(&self.queue, &sub.uniform, mvp, sub.factor);
                pass.set_bind_group(0, &sub.bind_group, &[]);
                pass.set_vertex_buffer(0, sub.mesh.vbo.slice(..));
                pass.set_index_buffer(sub.mesh.ibo.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..sub.mesh.index_count, 0, 0..1);
            }
        });
    }

    /// Upload up to [`LASER_BEAM_SLOTS`] stage-space Bezier tubes **once** before the per-eye
    /// loop (s-554 / #556). Distinct GPU slots avoid submit-time VBO/UBO stomping when both
    /// hands draw a beam.
    pub fn prepare_lasers(
        &self,
        draws: &[Option<LaserBeamDraw>],
        radius: f32,
    ) -> [Option<PreparedLaser>; LASER_BEAM_SLOTS] {
        self.laser.prepare_many(draws, radius)
    }

    /// Draws one prepared laser slot for an eye's `view_proj` (s-554 / #556).
    ///
    /// Slot UBOs are rewritten per eye; curve VBOs stay from [`Self::prepare_lasers`].
    pub fn draw_prepared_laser(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        prepared: PreparedLaser,
    ) {
        self.laser
            .draw(encoder, color_view, depth_view, view_proj, prepared);
    }

    /// Upload 3D Gizmo mesh once per frame before per-eye [`Self::draw_gizmo`] calls (S14).
    pub fn prepare_gizmo(&mut self, mesh: &GizmoMeshData) -> bool {
        self.gizmo.prepare(&self.device, mesh)
    }

    /// Draw the prepared 3D Gizmo mesh for one eye (S14).
    pub fn draw_gizmo(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
    ) {
        self.gizmo.draw(encoder, color_view, depth_view, view_proj);
    }

    /// Flat-shaded proxy mesh (unit box). Used by XR emulator hand proxies.
    ///
    /// Each call creates a fresh uniform buffer so multiple solids in one encoder keep
    /// distinct transforms/colors. Call [`Self::recycle_solid_scratch`] after submit.
    #[cfg(feature = "xr-emulator")]
    pub fn draw_solid(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        model: Mat4,
        color: [f32; 4],
    ) {
        use wgpu::util::DeviceExt;
        let u = OverlayUniforms {
            mvp: (view_proj * model).to_cols_array_2d(),
            color,
        };
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("xr-overlay-solid-ubo"),
                contents: bytemuck::bytes_of(&u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("xr-overlay-solid-bg"),
            layout: &self.flat_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        {
            let mut pass = begin_load_pass(encoder, color_view, depth_view, "xr-overlay-solid");
            pass.set_pipeline(&self.flat_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.proxy_box_mesh.vbo.slice(..));
            pass.set_index_buffer(self.proxy_box_mesh.ibo.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.proxy_box_mesh.index_count, 0, 0..1);
        }
        if let Ok(mut slot) = self.solid_keep.lock() {
            slot.push((uniform, bg));
        }
    }
}

fn begin_load_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    color_view: &'a wgpu::TextureView,
    depth_view: &'a wgpu::TextureView,
    label: &str,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color_view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

fn write_uniforms(queue: &wgpu::Queue, buf: &wgpu::Buffer, mvp: Mat4, color: [f32; 4]) {
    let u = OverlayUniforms {
        mvp: mvp.to_cols_array_2d(),
        color,
    };
    queue.write_buffer(buf, 0, bytemuck::bytes_of(&u));
}

fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pixels: &[u8],
    w: u32,
    h: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("xr-overlay-rgba"),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w.max(1) * 4),
            rows_per_image: Some(h.max(1)),
        },
        wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn upload_textured_mesh(device: &wgpu::Device, sub: &CpuSubmesh) -> Result<GpuMesh> {
    use wgpu::util::DeviceExt;
    let mut verts = Vec::with_capacity(sub.positions.len());
    for (i, p) in sub.positions.iter().enumerate() {
        let uv = sub.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        verts.push(TexVertex { pos: *p, uv });
    }
    let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("xr-overlay-tex-vbo"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("xr-overlay-tex-ibo"),
        contents: bytemuck::cast_slice(&sub.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    Ok(GpuMesh {
        vbo,
        ibo,
        index_count: sub.indices.len() as u32,
    })
}

#[cfg(feature = "xr-emulator")]
fn upload_pos_mesh(device: &wgpu::Device, sub: &CpuSubmesh) -> Result<GpuMesh> {
    use wgpu::util::DeviceExt;
    let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("xr-overlay-pos-vbo"),
        contents: bytemuck::cast_slice(&sub.positions),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("xr-overlay-pos-ibo"),
        contents: bytemuck::cast_slice(&sub.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    Ok(GpuMesh {
        vbo,
        ibo,
        index_count: sub.indices.len() as u32,
    })
}

/// Unit box along local -Z from z=0 to z=-1 (emulator hand proxy).
#[cfg(feature = "xr-emulator")]
fn unit_proxy_box_submesh() -> CpuSubmesh {
    let positions = vec![
        [-0.5, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
        [-0.5, -0.5, -1.0],
        [0.5, -0.5, -1.0],
        [0.5, 0.5, -1.0],
        [-0.5, 0.5, -1.0],
    ];
    let indices = vec![
        0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 1, 5, 6, 1, 6, 2, 0, 3, 7, 0, 7, 4, 3, 2, 6, 3, 6, 7,
        0, 4, 5, 0, 5, 1,
    ];
    CpuSubmesh {
        positions,
        uvs: vec![[0.0, 0.0]; 8],
        indices,
        base_color: None,
        base_color_factor: LASER_COLOR,
        node_index: 0,
    }
}

fn create_flat_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("xr-overlay-flat-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn create_flat_pipeline(
    device: &wgpu::Device,
    flat_bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let flat_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("xr-overlay-flat"),
        source: wgpu::ShaderSource::Wgsl(FLAT_WGSL.into()),
    });
    let flat_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("xr-overlay-flat-pl"),
        bind_group_layouts: &[flat_bgl],
        push_constant_ranges: &[],
    });
    let depth_stencil = Some(wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth32Float,
        depth_write_enabled: true,
        depth_compare: wgpu::CompareFunction::Less,
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("xr-overlay-flat-pipe"),
        layout: Some(&flat_pl),
        vertex: wgpu::VertexState {
            module: &flat_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &flat_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn laser_cursor_octahedron() -> ([[f32; 3]; 6], [u32; LASER_CURSOR_INDICES]) {
    let verts = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let indices = [
        0, 2, 4, 4, 2, 1, 1, 2, 5, 5, 2, 0, // upper hemisphere
        4, 3, 0, 1, 3, 4, 5, 3, 1, 0, 3, 5, // lower hemisphere
    ];
    (verts, indices)
}

fn create_laser_cursor_resources(
    device: &wgpu::Device,
    flat_bgl: &wgpu::BindGroupLayout,
) -> (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup) {
    use wgpu::util::DeviceExt;
    let (verts, indices) = laser_cursor_octahedron();
    let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("overlay-laser-cursor-vbo"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("overlay-laser-cursor-ibo"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let ubo = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("overlay-laser-cursor-ubo"),
        size: std::mem::size_of::<OverlayUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("overlay-laser-cursor-bg"),
        layout: flat_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: ubo.as_entire_binding(),
        }],
    });
    (vbo, ibo, ubo, bg)
}

fn create_laser_curve_resources(
    device: &wgpu::Device,
    flat_bgl: &wgpu::BindGroupLayout,
) -> (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup) {
    use wgpu::util::DeviceExt;
    let vbo = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xr-overlay-laser-curve-vbo"),
        size: (LASER_CURVE_VERTICES * std::mem::size_of::<[f32; 3]>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indices = laser_curve_indices();
    let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("xr-overlay-laser-curve-ibo"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let ubo = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xr-overlay-laser-curve-ubo"),
        size: std::mem::size_of::<OverlayUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("xr-overlay-laser-curve-bg"),
        layout: flat_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: ubo.as_entire_binding(),
        }],
    });
    (vbo, ibo, ubo, bg)
}

fn laser_curve_indices() -> [u32; LASER_CURVE_INDICES] {
    let mut out = [0u32; LASER_CURVE_INDICES];
    let mut cursor = 0;
    for seg in 0..LASER_BEZIER_SEGMENTS {
        let a = (seg * LASER_CURVE_SIDES) as u32;
        let b = ((seg + 1) * LASER_CURVE_SIDES) as u32;
        for side in 0..LASER_CURVE_SIDES {
            let next = ((side + 1) % LASER_CURVE_SIDES) as u32;
            let s = side as u32;
            let a0 = a + s;
            let a1 = a + next;
            let b0 = b + s;
            let b1 = b + next;
            out[cursor] = a0;
            out[cursor + 1] = a1;
            out[cursor + 2] = b1;
            out[cursor + 3] = a0;
            out[cursor + 4] = b1;
            out[cursor + 5] = b0;
            cursor += 6;
        }
    }
    out
}

fn basis_from_tangent(tan: Vec3) -> (Vec3, Vec3) {
    let ref_up = if tan.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let right = tan.cross(ref_up).normalize_or_zero();
    let up = right.cross(tan).normalize_or_zero();
    (right, up)
}

fn laser_curve_is_drawable(curve: QuadraticBezier3, radius: f32) -> bool {
    if !radius.is_finite() || radius <= 0.0 {
        return false;
    }
    if !curve.origin.iter().all(|c| c.is_finite())
        || !curve.control.iter().all(|c| c.is_finite())
        || !curve.target.iter().all(|c| c.is_finite())
    {
        return false;
    }
    let span = Vec3::from_array(curve.target) - Vec3::from_array(curve.origin);
    let len_sq = span.length_squared();
    span.is_finite() && len_sq.is_finite() && len_sq >= 1e-8
}

/// Generates a 4-sided tube along `curve` in stage space without heap allocation (s-554).
///
/// Uses parallel transport between adjacent tangents so the cross-section never flips
/// when the laser sweeps past ±Y poles.
pub(crate) fn build_laser_curve_vertices(
    curve: QuadraticBezier3,
    radius: f32,
) -> [[f32; 3]; LASER_CURVE_VERTICES] {
    let mut verts = [[0.0f32; 3]; LASER_CURVE_VERTICES];
    let chord = Vec3::from_array(curve.target) - Vec3::from_array(curve.origin);
    let chord_len_sq = chord.length_squared();
    let fallback_tan = if chord.is_finite() && chord_len_sq.is_finite() && chord_len_sq > 1e-12 {
        chord.normalize()
    } else {
        Vec3::NEG_Z
    };

    let mut prev_tan = Vec3::ZERO;
    let mut right = Vec3::X;

    for ring in 0..LASER_CURVE_RINGS {
        let t = ring as f32 / LASER_BEZIER_SEGMENTS as f32;
        let center = Vec3::from_array(curve.sample(t));
        let raw_tan = Vec3::from_array(curve.tangent(t));
        let raw_tan_len_sq = raw_tan.length_squared();
        let tan = if raw_tan.is_finite() && raw_tan_len_sq.is_finite() && raw_tan_len_sq > 1e-12 {
            raw_tan.normalize()
        } else {
            fallback_tan
        };

        let up = if ring == 0 {
            let (r, u) = basis_from_tangent(tan);
            right = r;
            u
        } else {
            let dot = prev_tan.dot(tan).clamp(-1.0, 1.0);
            if dot < -0.999 {
                let (r, u) = basis_from_tangent(tan);
                right = r;
                u
            } else {
                let transported = Quat::from_rotation_arc(prev_tan, tan) * right;
                let u = transported.cross(tan).normalize_or_zero();
                if u.length_squared() > 1e-12 {
                    right = tan.cross(u).normalize_or_zero();
                    u
                } else {
                    let (r, u) = basis_from_tangent(tan);
                    right = r;
                    u
                }
            }
        };
        prev_tan = tan;

        let rx = right * radius;
        let uy = up * radius;
        let base = ring * LASER_CURVE_SIDES;
        verts[base] = (center - rx - uy).to_array();
        verts[base + 1] = (center + rx - uy).to_array();
        verts[base + 2] = (center + rx + uy).to_array();
        verts[base + 3] = (center - rx + uy).to_array();
    }
    verts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_centroid(verts: &[[f32; 3]; LASER_CURVE_VERTICES], ring: usize) -> Vec3 {
        let base = ring * LASER_CURVE_SIDES;
        let mut sum = Vec3::ZERO;
        for i in 0..LASER_CURVE_SIDES {
            sum += Vec3::from_array(verts[base + i]);
        }
        sum / LASER_CURVE_SIDES as f32
    }

    #[test]
    fn laser_curve_vertices_match_endpoints_and_bend_at_mid() {
        let curve =
            QuadraticBezier3::from_raw_aim([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, -2.0]);
        let radius = 0.004;
        let verts = build_laser_curve_vertices(curve, radius);
        assert!(verts.iter().all(|v| v.iter().all(|c| c.is_finite())));

        let start = ring_centroid(&verts, 0);
        let end = ring_centroid(&verts, LASER_BEZIER_SEGMENTS);
        let mid = ring_centroid(&verts, LASER_BEZIER_SEGMENTS / 2);
        assert!((start - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);
        assert!((end - Vec3::new(0.0, 1.0, -2.0)).length() < 1e-5);
        assert!(mid.x > 0.4, "expected bend toward +X, mid={mid:?}");

        // Corner distance from ring center equals sqrt(2) * radius.
        let corner0 = Vec3::from_array(verts[0]);
        let expected_corner = radius * std::f32::consts::SQRT_2;
        assert!(
            ((corner0 - start).length() - expected_corner).abs() < 1e-5,
            "corner distance mismatch"
        );
    }

    #[test]
    fn laser_curve_vertices_handle_vertical_and_reversal_curves() {
        for (raw_dir, target) in [
            ([0.0, 1.0, 0.0], [0.0, 3.0, 0.0]),
            ([0.0, -1.0, 0.0], [0.0, 3.0, 0.0]),
            ([0.0, 0.0, 1.0], [0.0, 0.0, -2.0]),
        ] {
            let curve = QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], raw_dir, target);
            let verts = build_laser_curve_vertices(curve, 0.005);
            assert!(verts.iter().all(|v| v.iter().all(|c| c.is_finite())));
        }
    }

    #[test]
    fn laser_curve_indices_in_bounds() {
        let idx = laser_curve_indices();
        assert!(idx.iter().all(|&i| (i as usize) < LASER_CURVE_VERTICES));
    }

    #[test]
    fn laser_curve_drawable_rejects_non_finite_control_or_radius() {
        let valid =
            QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 0.0, -2.0]);
        assert!(laser_curve_is_drawable(valid, 0.004));
        assert!(!laser_curve_is_drawable(valid, 0.0));
        assert!(!laser_curve_is_drawable(valid, f32::NAN));
        let bad_ctrl = QuadraticBezier3 {
            control: [0.0, f32::NAN, 0.0],
            ..valid
        };
        assert!(!laser_curve_is_drawable(bad_ctrl, 0.004));
    }

    #[test]
    fn laser_cursor_octahedron_indices_in_bounds() {
        let (verts, indices) = laser_cursor_octahedron();
        assert!(indices.iter().all(|&i| (i as usize) < verts.len()));
        assert!(verts.iter().all(|v| v.iter().all(|c| c.is_finite())));
    }
}
