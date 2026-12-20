//! Single-draw-call 3D Gizmo overlay shared by Desktop & OpenXR surfaces (S14).
//!
//! Guarantees: depth-always vertex-colored triangles so handles remain visible over scene
//! geometry; generation-gated GPU upload avoids redundant buffer writes.
//! Non-guarantees: Gizmo interaction logic or mesh construction (`alchemy-client-core::gizmo`).

use glam::Mat4;

use alchemy_client_core::gizmo::{GizmoMeshData, GizmoVertex};

use super::pipelines::{begin_load_pass, create_flat_bgl, write_uniforms, OverlayUniforms};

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
