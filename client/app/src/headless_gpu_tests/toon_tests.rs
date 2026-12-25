//! Headless `wgpu` rendering regression tests for `shader_toon.wgsl` (lilToon core,
//! 9 static `(RenderMode, CullMode)` variants, Outline, Cutout/Transparent alpha modes,
//! NaN sanitization, and fail-closed broken shader validation; s-1095).

#![forbid(unsafe_code)]

use alchemy_shared_sim::{LilToonCullMode, LilToonRenderMode};
use glam::Mat4;

use crate::material::{
    GpuTextureCache, MaterialToonUniform, ToonPipelineVariant, TOON_RENDER_MODE_CUTOUT,
    TOON_RENDER_MODE_OPAQUE, TOON_RENDER_MODE_TRANSPARENT,
};
use crate::scene::{create_toon_pipelines, toon_pipeline_variant_index, ToonPipelines};

use super::harness::{
    HeadlessGpu, ImageRgba8, WorldPassFixture, DEFAULT_HEIGHT, DEFAULT_WIDTH, OFFSCREEN_FORMAT,
};

struct ToonHarness {
    gpu: HeadlessGpu,
    world: WorldPassFixture,
    toon_uniform_buf: wgpu::Buffer,
    pipelines: ToonPipelines,
}

impl ToonHarness {
    fn new() -> Result<Self, String> {
        let gpu = HeadlessGpu::new()?;
        let world = WorldPassFixture::new(&gpu);
        let texture_cache = GpuTextureCache::new(&gpu.device, &gpu.queue);

        let align = gpu
            .device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(256) as u64;
        let toon_buf_size = (std::mem::size_of::<MaterialToonUniform>() as u64).max(align);
        let toon_uniform_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless-toon-uniform"),
            size: toon_buf_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let pipelines = gpu.with_validation_scope("create_toon_pipelines", || {
            create_toon_pipelines(
                &gpu.device,
                OFFSCREEN_FORMAT,
                &world.draw_bgl,
                &world.frame_lights.bgl,
                &world.sampler,
                &toon_uniform_buf,
                &texture_cache,
            )
        })?;

        Ok(Self {
            gpu,
            world,
            toon_uniform_buf,
            pipelines,
        })
    }

    fn render_cube(
        &self,
        clear_color: wgpu::Color,
        variant: ToonPipelineVariant,
        draw_outline: bool,
        material: &MaterialToonUniform,
    ) -> Result<ImageRgba8, String> {
        let target = self.gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
        self.world
            .write_front_camera(&self.gpu.queue, Mat4::IDENTITY);
        let sanitized = material.sanitized();
        self.gpu
            .queue
            .write_buffer(&self.toon_uniform_buf, 0, bytemuck::bytes_of(&sanitized));

        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("headless-toon-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("headless-toon-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            let pipe_idx = toon_pipeline_variant_index(variant);
            pass.set_pipeline(&self.pipelines.toon_pipelines[pipe_idx]);
            pass.set_bind_group(0, &self.world.draw_bg, &[0]);
            pass.set_bind_group(1, &self.pipelines.toon_default_bg, &[0]);
            pass.set_bind_group(2, &self.world.frame_lights.bind_group, &[]);
            pass.set_vertex_buffer(0, self.world.cube_vb.slice(..));
            pass.set_index_buffer(self.world.cube_ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.world.cube_index_count, 0, 0..1);

            if draw_outline {
                let outline_pipe = if variant.render_mode == LilToonRenderMode::Transparent {
                    &self.pipelines.toon_outline_transparent_pipeline
                } else {
                    &self.pipelines.toon_outline_pipeline
                };
                pass.set_pipeline(outline_pipe);
                pass.set_bind_group(0, &self.world.draw_bg, &[0]);
                pass.set_bind_group(1, &self.pipelines.toon_default_bg, &[0]);
                pass.set_bind_group(2, &self.world.frame_lights.bind_group, &[]);
                pass.set_vertex_buffer(0, self.world.cube_vb.slice(..));
                pass.set_index_buffer(self.world.cube_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.world.cube_index_count, 0, 0..1);
            }
        }

        self.gpu.submit_and_readback_rgba8(encoder, &target)
    }
}

#[test]
fn toon_opaque_core_and_outline_render_expected_colors() -> Result<(), String> {
    let harness = ToonHarness::new()?;

    let mut mat = MaterialToonUniform {
        base_color_factor: [0.95, 0.10, 0.10, 1.0],
        shade_color: [0.45, 0.05, 0.05, 0.6],
        outline_color: [0.05, 0.95, 0.10, 0.10],
        ..Default::default()
    };
    mat.alpha_outline_params[1] = TOON_RENDER_MODE_OPAQUE;

    let variant = ToonPipelineVariant {
        render_mode: LilToonRenderMode::Opaque,
        cull_mode: LilToonCullMode::Back,
    };

    let without_outline = harness.render_cube(wgpu::Color::BLACK, variant, false, &mat)?;
    let with_outline = harness.render_cube(wgpu::Color::BLACK, variant, true, &mat)?;

    assert!(
        without_outline.non_black_count() > 500,
        "expected visible Toon cube pixels, got {}",
        without_outline.non_black_count()
    );

    let center = without_outline.mean_rgb_in_rect(54, 54, 74, 74);
    assert!(
        center[0] > 80.0 && center[0] > center[1] + 40.0 && center[0] > center[2] + 40.0,
        "expected red-dominant center on Toon cube, got RGB={center:?}"
    );

    // Outline extrudes past the cube silhouette in bright green.
    let green_outline_pixels = with_outline
        .pixels
        .iter()
        .filter(|px| {
            px[1] > 100 && px[1] > px[0].saturating_add(40) && px[1] > px[2].saturating_add(40)
        })
        .count();
    assert!(
        green_outline_pixels > 50,
        "expected green outline pixels around Toon cube, got {green_outline_pixels}"
    );
    Ok(())
}

#[test]
fn toon_cutout_and_transparent_alpha_modes() -> Result<(), String> {
    let harness = ToonHarness::new()?;

    // Cutout with alpha below cutoff must discard the entire cube (matches clear color).
    let mut cutout_discard = MaterialToonUniform {
        base_color_factor: [0.1, 0.2, 0.95, 0.15],
        ..Default::default()
    };
    cutout_discard.alpha_outline_params[0] = 0.8;
    cutout_discard.alpha_outline_params[1] = TOON_RENDER_MODE_CUTOUT;

    let cutout_variant = ToonPipelineVariant {
        render_mode: LilToonRenderMode::Cutout,
        cull_mode: LilToonCullMode::Back,
    };
    let discarded =
        harness.render_cube(wgpu::Color::BLACK, cutout_variant, false, &cutout_discard)?;
    assert_eq!(
        discarded.non_black_count(),
        0,
        "cutout alpha < cutoff must discard all fragments"
    );

    // Cutout with alpha above cutoff must draw visibly.
    let mut cutout_keep = cutout_discard;
    cutout_keep.base_color_factor[3] = 1.0;
    let kept = harness.render_cube(wgpu::Color::BLACK, cutout_variant, false, &cutout_keep)?;
    assert!(
        kept.non_black_count() > 500,
        "cutout alpha >= cutoff must render visibly, got {}",
        kept.non_black_count()
    );

    // Transparent mode blends over a bright green background (produces mixed blue+green center).
    let mut transparent_mat = MaterialToonUniform {
        base_color_factor: [0.05, 0.05, 0.95, 0.5],
        ..Default::default()
    };
    transparent_mat.shade_2nd_params[2] = 1.0; // as_unlit = 1.0 for deterministic blend check
    transparent_mat.alpha_outline_params[1] = TOON_RENDER_MODE_TRANSPARENT;

    let transparent_variant = ToonPipelineVariant {
        render_mode: LilToonRenderMode::Transparent,
        cull_mode: LilToonCullMode::Off,
    };
    let blended = harness.render_cube(
        wgpu::Color {
            r: 0.0,
            g: 0.5,
            b: 0.0,
            a: 1.0,
        },
        transparent_variant,
        false,
        &transparent_mat,
    )?;
    let center = blended.mean_rgb_in_rect(54, 54, 74, 74);
    assert!(
        center[1] > 40.0 && center[2] > 40.0,
        "expected alpha-blended green+blue center in Transparent mode, got RGB={center:?}"
    );
    Ok(())
}

#[test]
fn toon_nan_inputs_sanitize_without_blackout_or_corruption() -> Result<(), String> {
    let harness = ToonHarness::new()?;

    let mat = MaterialToonUniform {
        base_color_factor: [0.85, 0.65, 0.20, 1.0],
        toon_params: [f32::NAN, f32::NAN, f32::INFINITY, f32::NEG_INFINITY],
        rim_params: [f32::NAN, 0.0, f32::NAN, f32::NAN],
        specular_params: [f32::NAN, 0.0, f32::NAN, f32::NAN],
        ..Default::default()
    };

    let variant = ToonPipelineVariant {
        render_mode: LilToonRenderMode::Opaque,
        cull_mode: LilToonCullMode::Back,
    };
    let img = harness.render_cube(wgpu::Color::BLACK, variant, false, &mat)?;
    assert!(
        img.non_black_count() > 500,
        "sanitized NaN Toon inputs must still render visibly, got {}",
        img.non_black_count()
    );
    let center = img.mean_rgb_in_rect(54, 54, 74, 74);
    assert!(
        center[0] > 60.0
            && center[1] > 40.0
            && center[0] > center[2] + 30.0
            && center[1] > center[2] + 15.0,
        "sanitized NaN Toon cube must retain warm amber base_color_factor, got RGB={center:?}"
    );
    Ok(())
}

#[test]
fn toon_all_nine_static_variants_render_without_validation_errors() -> Result<(), String> {
    let harness = ToonHarness::new()?;

    for render_mode in [
        LilToonRenderMode::Opaque,
        LilToonRenderMode::Cutout,
        LilToonRenderMode::Transparent,
    ] {
        let mode_f = match render_mode {
            LilToonRenderMode::Opaque => TOON_RENDER_MODE_OPAQUE,
            LilToonRenderMode::Cutout => TOON_RENDER_MODE_CUTOUT,
            LilToonRenderMode::Transparent => TOON_RENDER_MODE_TRANSPARENT,
        };
        let mut mat = MaterialToonUniform {
            base_color_factor: [0.20, 0.75, 0.30, 1.0],
            ..Default::default()
        };
        mat.alpha_outline_params[1] = mode_f;

        for cull_mode in [
            LilToonCullMode::Back,
            LilToonCullMode::Front,
            LilToonCullMode::Off,
        ] {
            let variant = ToonPipelineVariant {
                render_mode,
                cull_mode,
            };
            let img = harness.render_cube(wgpu::Color::BLACK, variant, false, &mat)?;
            assert!(
                img.non_black_count() > 400,
                "Toon variant ({render_mode:?}, {cull_mode:?}) must render visibly, got {}",
                img.non_black_count()
            );
        }
    }
    Ok(())
}

#[test]
fn missing_bind_group_fails_closed_under_wgpu_validation_scope() -> Result<(), String> {
    let harness = ToonHarness::new()?;
    let target = harness.gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    harness
        .world
        .write_front_camera(&harness.gpu.queue, Mat4::IDENTITY);

    let res = harness
        .gpu
        .with_validation_scope("missing-bind-group-pass", || {
            let mut encoder =
                harness
                    .gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("headless-missing-bg-encoder"),
                    });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("headless-missing-bg-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target.color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &target.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });

                let variant = ToonPipelineVariant {
                    render_mode: LilToonRenderMode::Opaque,
                    cull_mode: LilToonCullMode::Back,
                };
                let pipe_idx = toon_pipeline_variant_index(variant);
                pass.set_pipeline(&harness.pipelines.toon_pipelines[pipe_idx]);
                pass.set_bind_group(0, &harness.world.draw_bg, &[0]);
                // Intentionally omit @group(1) and @group(2) to verify fail-closed wgpu validation.
                pass.set_vertex_buffer(0, harness.world.cube_vb.slice(..));
                pass.set_index_buffer(harness.world.cube_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..harness.world.cube_index_count, 0, 0..1);
            }
            harness.gpu.queue.submit(std::iter::once(encoder.finish()));
        });
    assert!(
        res.is_err(),
        "draw with missing @group(1)/@group(2) bind groups must fail closed under Validation scope"
    );
    Ok(())
}

#[test]
fn broken_wgsl_fails_closed_under_wgpu_validation_scope() -> Result<(), String> {
    let gpu = HeadlessGpu::new()?;
    let broken_wgsl = r#"
        @vertex fn vs_main() -> @builtin(position) vec4<f32> {
            return vec4<f32>(undefined_symbol, 0.0, 0.0, 1.0);
        }
    "#;
    let res = gpu.with_validation_scope("intentionally-broken-wgsl", || {
        let _ = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("broken-shader"),
                source: wgpu::ShaderSource::Wgsl(broken_wgsl.into()),
            });
    });
    assert!(
        res.is_err(),
        "intentionally broken WGSL must fail closed under wgpu Validation scope"
    );
    Ok(())
}
