//! 3-draw-call wgpu renderer (`DualEditorGpu`) for Unpacked `FormulaNode` cards,
//! non-coplanar 3D Bezier wire ribbons, and shared-atlas MSDF labels (s-913).
//!
//! Guarantees:
//! - Dirty-gated uploads (`last_uploaded_gen` matches `packer.gpu_generation()` -> zero writes).
//! - 0 instances -> 0 draw calls (render pass is not even opened).
//! - At most 3 draw calls per eye regardless of node count (up to `MAX_LOGIC_NODES_PER_TICK`).
//!
//! Non-guarantees:
//! - Per-node transparency sorting or MSAA resolve customization.

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

use super::super::instances::{
    DualEditorFrameUniforms, GpuLabelGlyphInstance, GpuNodeCardInstance, GpuWireInstance,
    WIRE_VERTICES_PER_INSTANCE,
};
use super::super::pack::DualEditorPacker;
use super::super::shaders::{
    card_wgsl, label_wgsl, wire_wgsl, FS_CARD, FS_LABEL, FS_WIRE, VS_CARD, VS_LABEL, VS_WIRE,
};

const INITIAL_CARD_CAP: usize = 64;
const INITIAL_WIRE_CAP: usize = 64;
const INITIAL_LABEL_CAP: usize = 256;

/// Constant-3-draw-call 3D instanced renderer for Unpacked `FormulaNode` graphs.
pub struct DualEditorGpu {
    card_pipeline: wgpu::RenderPipeline,
    wire_pipeline: wgpu::RenderPipeline,
    label_pipeline: wgpu::RenderPipeline,
    card_bgl: wgpu::BindGroupLayout,
    wire_bgl: wgpu::BindGroupLayout,
    label_bgl: wgpu::BindGroupLayout,
    frame_buf: wgpu::Buffer,
    card_buf: wgpu::Buffer,
    wire_buf: wgpu::Buffer,
    label_buf: wgpu::Buffer,
    card_cap: usize,
    wire_cap: usize,
    label_cap: usize,
    card_bg: wgpu::BindGroup,
    wire_bg: wgpu::BindGroup,
    label_bg: wgpu::BindGroup,
    msdf_view: wgpu::TextureView,
    msdf_samp: wgpu::Sampler,
    card_count: u32,
    wire_count: u32,
    label_count: u32,
    last_uploaded_gen: Option<u64>,
}

impl DualEditorGpu {
    /// Create all 3 pipelines sharing the existing `SpatialLensGpu` Tier-1 MSDF atlas.
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        msdf_view: &wgpu::TextureView,
        msdf_samp: &wgpu::Sampler,
    ) -> Self {
        let card_bgl = create_uniform_storage_bgl(device, "dual-editor-card-bgl");
        let wire_bgl = create_uniform_storage_bgl(device, "dual-editor-wire-bgl");
        let label_bgl = create_label_bgl(device);

        let card_pipeline = create_pipeline(
            device,
            "dual-editor-card",
            card_wgsl(),
            VS_CARD,
            FS_CARD,
            &card_bgl,
            surface_format,
            true,
        );
        let wire_pipeline = create_pipeline(
            device,
            "dual-editor-wire",
            wire_wgsl(),
            VS_WIRE,
            FS_WIRE,
            &wire_bgl,
            surface_format,
            false,
        );
        let label_pipeline = create_pipeline(
            device,
            "dual-editor-label",
            label_wgsl(),
            VS_LABEL,
            FS_LABEL,
            &label_bgl,
            surface_format,
            false,
        );

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dual-editor-frame-ubo"),
            size: std::mem::size_of::<DualEditorFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let card_buf = create_storage_buf(
            device,
            "dual-editor-cards",
            INITIAL_CARD_CAP * std::mem::size_of::<GpuNodeCardInstance>(),
        );
        let wire_buf = create_storage_buf(
            device,
            "dual-editor-wires",
            INITIAL_WIRE_CAP * std::mem::size_of::<GpuWireInstance>(),
        );
        let label_buf = create_storage_buf(
            device,
            "dual-editor-labels",
            INITIAL_LABEL_CAP * std::mem::size_of::<GpuLabelGlyphInstance>(),
        );

        let card_bg = make_uniform_storage_bg(device, &card_bgl, &frame_buf, &card_buf, "card");
        let wire_bg = make_uniform_storage_bg(device, &wire_bgl, &frame_buf, &wire_buf, "wire");
        let label_bg = make_label_bg(
            device, &label_bgl, &frame_buf, &label_buf, msdf_view, msdf_samp,
        );

        Self {
            card_pipeline,
            wire_pipeline,
            label_pipeline,
            card_bgl,
            wire_bgl,
            label_bgl,
            frame_buf,
            card_buf,
            wire_buf,
            label_buf,
            card_cap: INITIAL_CARD_CAP,
            wire_cap: INITIAL_WIRE_CAP,
            label_cap: INITIAL_LABEL_CAP,
            card_bg,
            wire_bg,
            label_bg,
            msdf_view: msdf_view.clone(),
            msdf_samp: msdf_samp.clone(),
            card_count: 0,
            wire_count: 0,
            label_count: 0,
            last_uploaded_gen: None,
        }
    }

    /// Upload packed instance buffers only when `packer.gpu_generation()` changed.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packer: &DualEditorPacker,
    ) {
        let gen = packer.gpu_generation();
        if self.last_uploaded_gen == Some(gen) {
            return;
        }
        self.last_uploaded_gen = Some(gen);

        let cards = packer.cards();
        let wires = packer.wires();
        let labels = packer.labels();

        self.card_count = cards.len() as u32;
        self.wire_count = wires.len() as u32;
        self.label_count = labels.len() as u32;

        if !cards.is_empty() {
            if cards.len() > self.card_cap {
                self.card_cap = cards.len().next_power_of_two();
                self.card_buf = create_storage_buf(
                    device,
                    "dual-editor-cards",
                    self.card_cap * std::mem::size_of::<GpuNodeCardInstance>(),
                );
                self.card_bg = make_uniform_storage_bg(
                    device,
                    &self.card_bgl,
                    &self.frame_buf,
                    &self.card_buf,
                    "card",
                );
            }
            queue.write_buffer(&self.card_buf, 0, bytemuck::cast_slice(cards));
        }

        if !wires.is_empty() {
            if wires.len() > self.wire_cap {
                self.wire_cap = wires.len().next_power_of_two();
                self.wire_buf = create_storage_buf(
                    device,
                    "dual-editor-wires",
                    self.wire_cap * std::mem::size_of::<GpuWireInstance>(),
                );
                self.wire_bg = make_uniform_storage_bg(
                    device,
                    &self.wire_bgl,
                    &self.frame_buf,
                    &self.wire_buf,
                    "wire",
                );
            }
            queue.write_buffer(&self.wire_buf, 0, bytemuck::cast_slice(wires));
        }

        if !labels.is_empty() {
            if labels.len() > self.label_cap {
                self.label_cap = labels.len().next_power_of_two();
                self.label_buf = create_storage_buf(
                    device,
                    "dual-editor-labels",
                    self.label_cap * std::mem::size_of::<GpuLabelGlyphInstance>(),
                );
                self.label_bg = make_label_bg(
                    device,
                    &self.label_bgl,
                    &self.frame_buf,
                    &self.label_buf,
                    &self.msdf_view,
                    &self.msdf_samp,
                );
            }
            queue.write_buffer(&self.label_buf, 0, bytemuck::cast_slice(labels));
        }
    }

    /// Issue up to 3 instanced draw calls (cards/ports -> wires -> MSDF labels) into the
    /// active world color/depth targets. Emits 0 draw calls when all counts are 0.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
    ) {
        if self.card_count == 0 && self.wire_count == 0 && self.label_count == 0 {
            return;
        }
        let inv_view = view.inverse();
        let cam_pos = if inv_view.is_finite() {
            inv_view.col(3).truncate()
        } else {
            Vec3::ZERO
        };
        let uniforms = DualEditorFrameUniforms {
            view_proj: (proj * view).to_cols_array_2d(),
            camera_pos: [cam_pos.x, cam_pos.y, cam_pos.z, 1.0],
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dual-editor-3d"),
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
        });

        // Pass 1: 3D node cards, port dots, and warning badges (writes depth so foreground
        // wires are never overwritten by farther cards).
        if self.card_count > 0 {
            pass.set_pipeline(&self.card_pipeline);
            pass.set_bind_group(0, &self.card_bg, &[]);
            pass.draw(0..6, 0..self.card_count);
        }

        // Pass 2: Non-coplanar 3D Bezier wire ribbons (depth-tested against cards & world).
        if self.wire_count > 0 {
            pass.set_pipeline(&self.wire_pipeline);
            pass.set_bind_group(0, &self.wire_bg, &[]);
            pass.draw(0..WIRE_VERTICES_PER_INSTANCE, 0..self.wire_count);
        }

        // Pass 3: Shared-atlas MSDF 3D text labels.
        if self.label_count > 0 {
            pass.set_pipeline(&self.label_pipeline);
            pass.set_bind_group(0, &self.label_bg, &[]);
            pass.draw(0..6, 0..self.label_count);
        }
    }
}

fn create_uniform_storage_bgl(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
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
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

fn create_label_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("dual-editor-label-bgl"),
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
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn create_pipeline(
    device: &wgpu::Device,
    label: &str,
    wgsl: &str,
    vs_entry: &str,
    fs_entry: &str,
    bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    depth_write: bool,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: depth_write,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn create_storage_buf(device: &wgpu::Device, label: &str, bytes: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (bytes as u64).max(64),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn make_uniform_storage_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame_buf: &wgpu::Buffer,
    storage_buf: &wgpu::Buffer,
    kind: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(kind),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: storage_buf.as_entire_binding(),
            },
        ],
    })
}

fn make_label_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame_buf: &wgpu::Buffer,
    label_buf: &wgpu::Buffer,
    msdf_view: &wgpu::TextureView,
    msdf_samp: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("dual-editor-label-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: label_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(msdf_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(msdf_samp),
            },
        ],
    })
}
