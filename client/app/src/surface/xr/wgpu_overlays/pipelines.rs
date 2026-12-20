//! Shared wgpu overlay pipelines, shaders, render pass setup, and buffer/texture upload helpers.
//!
//! Guarantees: depth-tested load passes compatible with `SceneGpu` (`Depth32Float`, `Less`)
//! and POD uniform/vertex layouts for overlay draw passes.
//! Non-guarantees: laser Bezier geometry (see [`super::laser_geometry`]) or Gizmo passes.

use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;

#[cfg(feature = "xr-emulator")]
use super::laser_geometry::LASER_COLOR;
use crate::mesh::CpuSubmesh;

pub(super) const TEX_WGSL: &str = r#"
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
pub(super) struct OverlayUniforms {
    pub(super) mvp: [[f32; 4]; 4],
    pub(super) color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct TexVertex {
    pub(super) pos: [f32; 3],
    pub(super) uv: [f32; 2],
}

pub(super) struct GpuMesh {
    pub(super) vbo: wgpu::Buffer,
    pub(super) ibo: wgpu::Buffer,
    pub(super) index_count: u32,
}

pub(super) fn begin_load_pass<'a>(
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

pub(super) fn write_uniforms(queue: &wgpu::Queue, buf: &wgpu::Buffer, mvp: Mat4, color: [f32; 4]) {
    let u = OverlayUniforms {
        mvp: mvp.to_cols_array_2d(),
        color,
    };
    queue.write_buffer(buf, 0, bytemuck::bytes_of(&u));
}

pub(super) fn create_rgba_texture(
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

pub(super) fn upload_textured_mesh(device: &wgpu::Device, sub: &CpuSubmesh) -> Result<GpuMesh> {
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
pub(super) fn upload_pos_mesh(device: &wgpu::Device, sub: &CpuSubmesh) -> Result<GpuMesh> {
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
pub(super) fn unit_proxy_box_submesh() -> CpuSubmesh {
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

pub(super) fn create_flat_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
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

pub(super) fn create_flat_pipeline(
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
