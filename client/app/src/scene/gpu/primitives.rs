//! Primitive GPU mesh builders, depth target creation, and window wgpu bootstrap.
//!
//! Guarantees: unit cube/sphere/quad vertex+index buffers matching `MeshVertex` layout,
//! non-zero depth texture views, and sRGB-preferred window surface initialization.
//! Non-guarantees: swapchain resize handling or XR graphics bindings.

use std::sync::Arc;

use anyhow::{Context, Result};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::scene::MeshVertex;

pub(super) struct GpuPrimitiveMesh {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) index_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrimitiveMeshSlot {
    Cube,
    Sphere(usize),
    Quad,
    Cone(usize),
}

/// Axis-aligned unit cube centered at origin (half-extent 0.5 → scale by 2*half).
pub(in crate::scene) fn unit_cube_mesh() -> (Vec<MeshVertex>, Vec<u32>) {
    let cube = crate::mesh::unit_cube_cpu_mesh();
    let vertices = cube
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: cube.normals[i],
            tangent: cube.tangents[i],
            uv0: cube.uv0[i],
        })
        .collect();
    (vertices, cube.indices)
}

/// UV sphere centered at origin (radius 0.5 → scale uniformly by `2 * radius`; s-772).
pub(in crate::scene) fn unit_sphere_mesh(segments: u32) -> (Vec<MeshVertex>, Vec<u32>) {
    let sphere = crate::mesh::unit_sphere_cpu_mesh(segments);
    let vertices = sphere
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: sphere.normals[i],
            tangent: sphere.tangents[i],
            uv0: sphere.uv0[i],
        })
        .collect();
    (vertices, sphere.indices)
}

/// Right circular cone centered at origin (radius 0.5, height 1.0 → scale by `(2*r, h, 2*r)`; s-926).
pub(in crate::scene) fn unit_cone_mesh(sides: u32) -> (Vec<MeshVertex>, Vec<u32>) {
    let cone = crate::mesh::unit_cone_cpu_mesh(sides);
    let vertices = cone
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: cone.normals[i],
            tangent: cone.tangents[i],
            uv0: cone.uv0[i],
        })
        .collect();
    (vertices, cone.indices)
}

pub(super) fn create_quad_buffers(device: &wgpu::Device) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    let quad_n = crate::mesh::DEFAULT_NORMAL;
    // +U = +X, +V = +Z, N = +Y → cross(N, T) = -Z = -V → handedness w = -1.0.
    let quad_t = [1.0, 0.0, 0.0, -1.0];
    let quad_verts = [
        MeshVertex {
            position: [-0.5, 0.0, -0.5],
            normal: quad_n,
            tangent: quad_t,
            uv0: [0.0, 0.0],
        },
        MeshVertex {
            position: [0.5, 0.0, -0.5],
            normal: quad_n,
            tangent: quad_t,
            uv0: [1.0, 0.0],
        },
        MeshVertex {
            position: [0.5, 0.0, 0.5],
            normal: quad_n,
            tangent: quad_t,
            uv0: [1.0, 1.0],
        },
        MeshVertex {
            position: [-0.5, 0.0, 0.5],
            normal: quad_n,
            tangent: quad_t,
            uv0: [0.0, 1.0],
        },
    ];
    // CCW when viewed from +Y so geometric normal aligns with `quad_n = +Y`.
    let quad_indices: [u32; 6] = [0, 3, 2, 0, 2, 1];
    let quad_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("quad-vertices"),
        contents: bytemuck::cast_slice(&quad_verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let quad_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("quad-indices"),
        contents: bytemuck::cast_slice(&quad_indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    (
        quad_vertex_buffer,
        quad_index_buffer,
        quad_indices.len() as u32,
    )
}

pub(super) fn create_box_buffers(device: &wgpu::Device) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    let (box_verts, box_indices) = unit_cube_mesh();
    let box_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("box-vertices"),
        contents: bytemuck::cast_slice(&box_verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let box_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("box-indices"),
        contents: bytemuck::cast_slice(&box_indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    (
        box_vertex_buffer,
        box_index_buffer,
        box_indices.len() as u32,
    )
}

pub(super) fn create_sphere_meshes(
    device: &wgpu::Device,
) -> [GpuPrimitiveMesh; alchemy_shared_sim::SPHERE_MESH_SEGMENT_COUNTS.len()] {
    alchemy_shared_sim::SPHERE_MESH_SEGMENT_COUNTS.map(|segments| {
        let (verts, indices) = unit_sphere_mesh(segments);
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sphere-vertices"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sphere-indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        GpuPrimitiveMesh {
            vertex_buffer,
            index_buffer,
            index_count: indices.len() as u32,
        }
    })
}

pub(super) fn create_cone_meshes(
    device: &wgpu::Device,
) -> [GpuPrimitiveMesh; alchemy_shared_sim::CONE_MESH_SIDES_COUNTS.len()] {
    alchemy_shared_sim::CONE_MESH_SIDES_COUNTS.map(|sides| {
        let (verts, indices) = unit_cone_mesh(sides);
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cone-vertices"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cone-indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        GpuPrimitiveMesh {
            vertex_buffer,
            index_buffer,
            index_count: indices.len() as u32,
        }
    })
}

pub fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub async fn create_wgpu_for_window(
    window: Arc<Window>,
) -> Result<(
    wgpu::Instance,
    wgpu::Surface<'static>,
    wgpu::Adapter,
    wgpu::Device,
    wgpu::Queue,
    wgpu::SurfaceConfiguration,
    wgpu::TextureFormat,
)> {
    let size = window.inner_size();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12 | wgpu::Backends::METAL,
        ..Default::default()
    });
    let surface = instance.create_surface(window.clone())?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        })
        .await
        .context("no wgpu adapter")?;
    let (device, queue) = adapter
        .request_device(
            &wgpu::DeviceDescriptor {
                label: Some("alchemy-client"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
            },
            None,
        )
        .await
        .context("request_device")?;

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(caps.formats[0]);

    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);
    Ok((instance, surface, adapter, device, queue, config, format))
}
