//! Shared headless `wgpu` adapter bootstrap, offscreen render target, pixel readback, and
//! common `@group(0)` / `@group(2)` world-pass fixtures (s-1095).
//!
//! Guarantees:
//! - Acquires a windowless `wgpu::Device` / `wgpu::Queue` without WSI surfaces, honoring
//!   `ALCHEMY_HEADLESS_WGPU_BACKEND=vulkan` to enforce Vulkan (Mesa Lavapipe / VROOOM ICD on CI).
//! - Allocates 256-byte row-aligned staging buffers for lossless RGBA8 pixel readback.
//! - Wraps pipeline setup (`with_validation_scope`) and staging/copy/submit
//!   (`submit_and_readback_rgba8`) with `wgpu::ErrorFilter::Validation` checks.
//!
//! Non-guarantees:
//! - Swapchain presentation, window creation, or hardware vendor performance tuning.

#![forbid(unsafe_code)]

use std::sync::mpsc;

use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::lighting::{FrameLightsGpu, FrameLightsPacker};
use crate::mesh::unit_cube_cpu_mesh;
use crate::scene::{MeshVertex, Uniforms};
use crate::sync::epoch_view::GpuEpochRow;

/// Default offscreen color format matching production sRGB render targets.
pub(super) const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Default offscreen render target size (small enough for fast software rasterization).
pub(super) const DEFAULT_WIDTH: u32 = 128;
pub(super) const DEFAULT_HEIGHT: u32 = 128;

/// Windowless `wgpu` device and queue for headless rendering tests.
pub(super) struct HeadlessGpu {
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
}

impl HeadlessGpu {
    /// Bootstrap a headless `wgpu` device/queue. Fails closed with `Err` if no adapter exists
    /// or if `ALCHEMY_HEADLESS_WGPU_BACKEND` is set to an unknown backend name.
    pub(super) fn new() -> Result<Self, String> {
        let _ = env_logger::try_init();
        let backends = select_backends()?;
        let flags = select_instance_flags();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            flags,
            ..Default::default()
        });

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
        })
        .ok_or_else(|| format!("no headless wgpu adapter found for backends={backends:?}"))?;

        let adapter_info = adapter.get_info();
        eprintln!(
            "[headless-gpu] adapter={:?} backend={:?} type={:?} driver={:?} ({:?})",
            adapter_info.name,
            adapter_info.backend,
            adapter_info.device_type,
            adapter_info.driver,
            adapter_info.driver_info,
        );

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("headless-gpu-test-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|err| format!("failed to request headless wgpu device: {err}"))?;

        Ok(Self { device, queue })
    }

    /// Run `f` inside a `wgpu::ErrorFilter::Validation` scope and fail closed on any error.
    pub(super) fn with_validation_scope<T>(
        &self,
        label: &str,
        f: impl FnOnce() -> T,
    ) -> Result<T, String> {
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let out = f();
        let err = pollster::block_on(self.device.pop_error_scope());
        if let Some(validation_err) = err {
            return Err(format!(
                "wgpu validation error in `{label}`: {validation_err}"
            ));
        }
        Ok(out)
    }

    /// Create an offscreen `Rgba8UnormSrgb` + `Depth32Float` target pair.
    pub(super) fn create_target(&self, width: u32, height: u32) -> OffscreenTarget {
        OffscreenTarget::new(&self.device, width, height, OFFSCREEN_FORMAT)
    }

    /// Submit `encoder`, copy `target.color` into a staging buffer, and read back `width * height` RGBA8 pixels.
    pub(super) fn submit_and_readback_rgba8(
        &self,
        mut encoder: wgpu::CommandEncoder,
        target: &OffscreenTarget,
    ) -> Result<ImageRgba8, String> {
        let bytes_per_pixel = 4u32;
        let unpadded_bytes_per_row = target.width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
        let buffer_size = u64::from(padded_bytes_per_row) * u64::from(target.height);

        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless-readback-staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(target.height),
                },
            },
            wgpu::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()));
        let validation_err = pollster::block_on(self.device.pop_error_scope());
        if let Some(err) = validation_err {
            return Err(format!("wgpu validation error during submit/copy: {err}"));
        }

        let slice = staging.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        let map_res = rx
            .recv()
            .map_err(|err| format!("readback map_async channel error: {err}"))?;
        map_res.map_err(|err| format!("readback buffer map failed: {err}"))?;

        let mapped = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((target.width * target.height) as usize);
        for row in 0..target.height as usize {
            let row_start = row * padded_bytes_per_row as usize;
            let row_end = row_start + unpadded_bytes_per_row as usize;
            for &px in mapped[row_start..row_end].as_chunks::<4>().0 {
                pixels.push(px);
            }
        }
        drop(mapped);
        staging.unmap();

        Ok(ImageRgba8 {
            width: target.width,
            height: target.height,
            pixels,
        })
    }
}

fn select_backends() -> Result<wgpu::Backends, String> {
    let raw = std::env::var("ALCHEMY_HEADLESS_WGPU_BACKEND").unwrap_or_default();
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => {
            #[cfg(target_os = "linux")]
            {
                Ok(wgpu::Backends::VULKAN)
            }
            #[cfg(not(target_os = "linux"))]
            {
                Ok(wgpu::Backends::PRIMARY)
            }
        }
        "vulkan" => Ok(wgpu::Backends::VULKAN),
        "dx12" => Ok(wgpu::Backends::DX12),
        "metal" => Ok(wgpu::Backends::METAL),
        "gl" => Ok(wgpu::Backends::GL),
        other => Err(format!(
            "unknown ALCHEMY_HEADLESS_WGPU_BACKEND={other:?} (expected vulkan, dx12, metal, or gl)"
        )),
    }
}

fn select_instance_flags() -> wgpu::InstanceFlags {
    let mut flags = wgpu::InstanceFlags::from_build_config();
    let allow = std::env::var("ALCHEMY_HEADLESS_WGPU_ALLOW_NONCOMPLIANT")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if matches!(allow.as_str(), "1" | "true") {
        flags |= wgpu::InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER;
    }
    flags
}

/// Offscreen color + depth render target pair.
pub(super) struct OffscreenTarget {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) color: wgpu::Texture,
    pub(super) color_view: wgpu::TextureView,
    pub(super) depth_view: wgpu::TextureView,
}

impl OffscreenTarget {
    fn new(device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> Self {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("headless-color-target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());

        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("headless-depth-target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            width: size.width,
            height: size.height,
            color,
            color_view,
            depth_view,
        }
    }
}

/// Readback RGBA8 image with pixel inspection helpers.
pub(super) struct ImageRgba8 {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: Vec<[u8; 4]>,
}

impl ImageRgba8 {
    pub(super) fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let ix = x.min(self.width.saturating_sub(1)) as usize;
        let iy = y.min(self.height.saturating_sub(1)) as usize;
        self.pixels[iy * self.width as usize + ix]
    }

    /// Count pixels whose RGB channels are not all zero.
    pub(super) fn non_black_count(&self) -> usize {
        self.pixels
            .iter()
            .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
            .count()
    }

    /// Count pixels whose RGB differs from `bg` by more than `tol` on any channel.
    pub(super) fn pixels_differing_from(&self, bg: [u8; 3], tol: u8) -> usize {
        self.pixels
            .iter()
            .filter(|px| {
                px[0].abs_diff(bg[0]) > tol
                    || px[1].abs_diff(bg[1]) > tol
                    || px[2].abs_diff(bg[2]) > tol
            })
            .count()
    }

    /// Count pixels differing between two same-sized images by more than `tol` on any RGB channel.
    pub(super) fn diff_pixels(&self, other: &Self, tol: u8) -> usize {
        assert_eq!(
            (self.width, self.height),
            (other.width, other.height),
            "diff_pixels requires identical image dimensions"
        );
        self.pixels
            .iter()
            .zip(other.pixels.iter())
            .filter(|(a, b)| {
                a[0].abs_diff(b[0]) > tol || a[1].abs_diff(b[1]) > tol || a[2].abs_diff(b[2]) > tol
            })
            .count()
    }

    /// Average RGB over a rectangular region `[x0..x1, y0..y1)`.
    pub(super) fn mean_rgb_in_rect(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> [f32; 3] {
        let mut sum = [0.0f64; 3];
        let mut n = 0u64;
        for y in y0.min(self.height)..y1.min(self.height) {
            for x in x0.min(self.width)..x1.min(self.width) {
                let px = self.pixel(x, y);
                sum[0] += f64::from(px[0]);
                sum[1] += f64::from(px[1]);
                sum[2] += f64::from(px[2]);
                n += 1;
            }
        }
        if n == 0 {
            return [0.0; 3];
        }
        let inv = 1.0 / (n as f64);
        [
            (sum[0] * inv) as f32,
            (sum[1] * inv) as f32,
            (sum[2] * inv) as f32,
        ]
    }
}

/// Shared `@group(0)` (Uniforms + epoch_out), `@group(2)` (`FrameLightsGpu`), and unit cube mesh
/// matching production `SceneGpu` bindings for Toon and Dual-AST rendering tests.
pub(super) struct WorldPassFixture {
    pub(super) draw_bgl: wgpu::BindGroupLayout,
    pub(super) draw_bg: wgpu::BindGroup,
    pub(super) uniform_buf: wgpu::Buffer,
    pub(super) frame_lights: FrameLightsGpu,
    pub(super) sampler: wgpu::Sampler,
    pub(super) cube_vb: wgpu::Buffer,
    pub(super) cube_ib: wgpu::Buffer,
    pub(super) cube_index_count: u32,
}

impl WorldPassFixture {
    pub(super) fn new(gpu: &HeadlessGpu) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;

        let draw_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("headless-draw-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<Uniforms>() as u64,
                        ),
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

        let align = device.limits().min_uniform_buffer_offset_alignment.max(256) as u64;
        let uniform_size = (std::mem::size_of::<Uniforms>() as u64).max(align);
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless-draw-uniform"),
            size: uniform_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let dummy_epoch = [GpuEpochRow::default()];
        let epoch_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("headless-epoch-out"),
            contents: bytemuck::cast_slice(&dummy_epoch),
            usage: wgpu::BufferUsages::STORAGE,
        });

        let draw_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("headless-draw-bg"),
            layout: &draw_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform_buf,
                        offset: 0,
                        size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: epoch_buf.as_entire_binding(),
                },
            ],
        });

        let packer = FrameLightsPacker::new_default();
        let frame_lights = FrameLightsGpu::new(device, queue, &packer);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("headless-linear-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let cube = unit_cube_cpu_mesh();
        let verts: Vec<MeshVertex> = cube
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
        let cube_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("headless-cube-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let cube_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("headless-cube-ib"),
            contents: bytemuck::cast_slice(&cube.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        Self {
            draw_bgl,
            draw_bg,
            uniform_buf,
            frame_lights,
            sampler,
            cube_vb,
            cube_ib,
            cube_index_count: cube.indices.len() as u32,
        }
    }

    /// Write a front-facing perspective camera looking at the unit cube at origin.
    pub(super) fn write_front_camera(&self, queue: &wgpu::Queue, model: Mat4) {
        let eye = Vec3::new(0.0, 0.25, 2.2);
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(45f32.to_radians(), 1.0, 0.1, 50.0);
        let uniforms =
            Uniforms::with_model(proj * view, model, [1.0, 1.0, 1.0, 1.0]).with_camera_pos(eye);
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));
    }
}
