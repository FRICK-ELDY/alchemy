//! GPU skinned render pipelines (PBS + all 9 static lilToon `(RenderMode, CullMode)` variants
//! + Opaque/Transparent Outline) and offline `wgpu::naga` WGSL validation (s-1150).
//!
//! Guarantees:
//! - Shares `@group(0)` (Uniforms + epoch_out), `@group(1)` (PBS / 7-slot lilToon material), and
//!   `@group(2)` (FrameLights) verbatim with the static world pipelines.
//! - Adds `@group(3)` (`skinning_bgl`: dynamic `SkinParamsUniform`, `bone_palette`,
//!   `morph_ranges`, `morph_deltas`).
//! - Pre-builds all pipelines at startup with zero per-frame PSO recreation.

use super::super::toon_pipeline::{
    toon_pipeline_variant_desc, ALL_CULL_MODES, ALL_RENDER_MODES, TOON_PIPELINE_VARIANT_COUNT,
};
use super::params::{SkinParamsUniform, SkinnedMeshVertex};

/// WGSL source for GPU skinned PBS rendering (s-1150).
pub const SHADER_SKINNED_PBS_WGSL: &str = include_str!("../../../shader_skinned.wgsl");

/// WGSL source for GPU skinned Standard Toon (lilToon core + Outline) rendering (s-1150).
pub const SHADER_SKINNED_TOON_WGSL: &str = include_str!("../../../shader_toon_skinned.wgsl");

/// Pre-built GPU skinned pipelines and `@group(3)` layout.
pub struct SkinnedPipelines {
    pub pbs_pipeline: wgpu::RenderPipeline,
    pub toon_pipelines: [wgpu::RenderPipeline; TOON_PIPELINE_VARIANT_COUNT],
    pub toon_outline_pipeline: wgpu::RenderPipeline,
    pub toon_outline_transparent_pipeline: wgpu::RenderPipeline,
    /// Flipped-cull (`Face::Back`) outline pipelines for planar mirror passes (`det(view) < 0`).
    pub toon_outline_mirror_pipeline: wgpu::RenderPipeline,
    pub toon_outline_transparent_mirror_pipeline: wgpu::RenderPipeline,
    // 未結線 (s-1150): アバターアップロード時の @group(3) BindGroup 構築で s-1151/headless テストから使用
    #[allow(dead_code)]
    pub skinning_bgl: wgpu::BindGroupLayout,
}

/// Offline `wgpu::naga` validation for a skinned WGSL shader source and its expected entry points.
#[cfg(test)]
pub fn validate_skinned_wgsl(source: &str, expected_entries: &[&str]) -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(source)
        .map_err(|err| format!("WGSL parse failed: {}", err.emit_to_string(source)))?;
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .map_err(|err| format!("WGSL naga validation failed: {err}"))?;

    for &entry in expected_entries {
        if !module.entry_points.iter().any(|ep| ep.name == entry) {
            return Err(format!("missing expected WGSL entry point `{entry}`"));
        }
    }
    Ok(())
}

/// Create `@group(3)` bind group layout for skinning + BlendShape buffers.
#[must_use]
pub fn create_skinning_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("skinned-mesh-group3-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<SkinParamsUniform>() as u64,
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
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::VERTEX,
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

fn build_skinned_outline_pipeline(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
    toon_pipeline_layout: &wgpu::PipelineLayout,
    toon_shader: &wgpu::ShaderModule,
    vertex_layout: &wgpu::VertexBufferLayout<'_>,
    transparent: bool,
    cull_face: wgpu::Face,
) -> wgpu::RenderPipeline {
    let (blend, depth_write_enabled, label) = match (transparent, cull_face) {
        (true, wgpu::Face::Front) => (
            wgpu::BlendState::ALPHA_BLENDING,
            false,
            "skinned-toon-outline-transparent-pipeline",
        ),
        (true, wgpu::Face::Back) => (
            wgpu::BlendState::ALPHA_BLENDING,
            false,
            "skinned-toon-outline-transparent-mirror-pipeline",
        ),
        (false, wgpu::Face::Front) => (
            wgpu::BlendState::REPLACE,
            true,
            "skinned-toon-outline-pipeline",
        ),
        (false, wgpu::Face::Back) => (
            wgpu::BlendState::REPLACE,
            true,
            "skinned-toon-outline-mirror-pipeline",
        ),
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(toon_pipeline_layout),
        vertex: wgpu::VertexState {
            module: toon_shader,
            entry_point: Some("vs_outline"),
            buffers: std::slice::from_ref(vertex_layout),
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: toon_shader,
            entry_point: Some("fs_outline"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(cull_face),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

/// Pre-build all GPU skinned pipelines (PBS + 9 lilToon static variants + Opaque/Transparent Outline).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn create_skinned_pipelines(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
    draw_bgl: &wgpu::BindGroupLayout,
    material_bgl: &wgpu::BindGroupLayout,
    toon_material_bgl: &wgpu::BindGroupLayout,
    frame_lights_bgl: &wgpu::BindGroupLayout,
) -> SkinnedPipelines {
    let skinning_bgl = create_skinning_bgl(device);

    let pbs_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("world-skinned-pbs-shader"),
        source: wgpu::ShaderSource::Wgsl(SHADER_SKINNED_PBS_WGSL.into()),
    });
    let toon_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("world-skinned-toon-shader"),
        source: wgpu::ShaderSource::Wgsl(SHADER_SKINNED_TOON_WGSL.into()),
    });

    let pbs_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("skinned-pbs-pipeline-layout"),
        bind_group_layouts: &[draw_bgl, material_bgl, frame_lights_bgl, &skinning_bgl],
        push_constant_ranges: &[],
    });
    let toon_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("skinned-toon-pipeline-layout"),
        bind_group_layouts: &[draw_bgl, toon_material_bgl, frame_lights_bgl, &skinning_bgl],
        push_constant_ranges: &[],
    });

    let vertex_attrs = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x4,
        3 => Float32x2,
        4 => Uint32x4,
        5 => Float32x4,
    ];
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<SkinnedMeshVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &vertex_attrs,
    };

    let pbs_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("skinned-pbs-pipeline"),
        layout: Some(&pbs_layout),
        vertex: wgpu::VertexState {
            module: &pbs_shader,
            entry_point: Some("vs_main"),
            buffers: std::slice::from_ref(&vertex_layout),
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &pbs_shader,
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

    let toon_pipelines = std::array::from_fn(|idx| {
        let render_mode = ALL_RENDER_MODES[idx / 3];
        let cull_mode = ALL_CULL_MODES[idx % 3];
        let desc = toon_pipeline_variant_desc(render_mode, cull_mode);
        let label = format!("skinned-toon-pipeline-{render_mode:?}-{cull_mode:?}");
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&label),
            layout: Some(&toon_layout),
            vertex: wgpu::VertexState {
                module: &toon_shader,
                entry_point: Some("vs_main"),
                buffers: std::slice::from_ref(&vertex_layout),
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &toon_shader,
                entry_point: Some("fs_toon"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(desc.blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: desc.wgpu_cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: desc.depth_write_enabled,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    });

    let toon_outline_pipeline = build_skinned_outline_pipeline(
        device,
        surface_format,
        &toon_layout,
        &toon_shader,
        &vertex_layout,
        false,
        wgpu::Face::Front,
    );
    let toon_outline_transparent_pipeline = build_skinned_outline_pipeline(
        device,
        surface_format,
        &toon_layout,
        &toon_shader,
        &vertex_layout,
        true,
        wgpu::Face::Front,
    );
    let toon_outline_mirror_pipeline = build_skinned_outline_pipeline(
        device,
        surface_format,
        &toon_layout,
        &toon_shader,
        &vertex_layout,
        false,
        wgpu::Face::Back,
    );
    let toon_outline_transparent_mirror_pipeline = build_skinned_outline_pipeline(
        device,
        surface_format,
        &toon_layout,
        &toon_shader,
        &vertex_layout,
        true,
        wgpu::Face::Back,
    );

    SkinnedPipelines {
        pbs_pipeline,
        toon_pipelines,
        toon_outline_pipeline,
        toon_outline_transparent_pipeline,
        toon_outline_mirror_pipeline,
        toon_outline_transparent_mirror_pipeline,
        skinning_bgl,
    }
}
