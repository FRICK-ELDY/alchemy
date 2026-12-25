//! Headless `wgpu` rendering regression tests for Dual-AST emitted WGSL (`s-1049` / `s-1050` /
//! `s-1095`): live pipeline compilation, offscreen pixel verification, zero-PSO-rebuild dynamic
//! parameter updates, and fail-closed broken shader rejection.

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, DynamicParamValue, MaterialDynamicParams, OpTimestamp, PropValue,
    SceneStore, ShaderMode, ShaderOp, ShaderValueType, MAX_SHADER_TEX_SLOTS,
};
use glam::Mat4;

use crate::material::{
    compile_dual_ast_pipeline, create_dual_ast_material_bgl, extract_dual_ast_shader_entry,
    resolve_dual_ast_material_instance, DefaultTextureKind, GpuTextureCache,
};

use super::harness::{
    HeadlessGpu, ImageRgba8, WorldPassFixture, DEFAULT_HEIGHT, DEFAULT_WIDTH, OFFSCREEN_FORMAT,
};

fn build_parameterized_dual_ast_scene() -> Result<SceneStore, String> {
    let mut store = SceneStore::new();
    let ts1 = OpTimestamp::new(1, 1);
    let ts2 = OpTimestamp::new(2, 1);

    for (node, parent) in [(1, None), (2, None), (3, None)] {
        if !store
            .apply(CrdtOp::SpawnNode {
                node,
                parent,
                ts: ts1,
            })
            .is_success()
        {
            return Err(format!("failed to spawn root node {node}"));
        }
    }
    for (owner, component_id, kind) in [
        (1, 10, ComponentKind::MeshRenderer),
        (2, 100, ComponentKind::Material),
        (3, 200, ComponentKind::ShaderRoot),
    ] {
        if !store
            .apply(CrdtOp::AttachComponent {
                owner,
                component_id,
                kind,
                ts: ts1,
            })
            .is_success()
        {
            return Err(format!("failed to attach component {component_id}"));
        }
    }
    for (component_id, prop_key, value) in [
        (
            10,
            edit_field_id::MESH_RENDERER_MATERIAL,
            PropValue::ComponentRef(100),
        ),
        (
            100,
            edit_field_id::MATERIAL_SHADER_REF,
            PropValue::ComponentRef(200),
        ),
        (
            200,
            edit_field_id::SHADER_ROOT_MODE,
            PropValue::U32(ShaderMode::DualAst as u32),
        ),
    ] {
        if !store
            .apply(CrdtOp::SetComponentProperty {
                component_id,
                prop_key,
                value,
                ts: ts1,
            })
            .is_success()
        {
            return Err(format!("failed to set prop {prop_key} on {component_id}"));
        }
    }

    for (node, cid, name, op, vtype) in [
        (
            10,
            300,
            "tint",
            ShaderOp::ParamColor,
            ShaderValueType::Color,
        ),
        (
            11,
            301,
            "surface_out",
            ShaderOp::SurfaceOut,
            ShaderValueType::SurfaceOutput,
        ),
    ] {
        if !store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: Some(3),
                ts: ts2,
            })
            .is_success()
        {
            return Err(format!("failed to spawn shader node {node}"));
        }
        if !store
            .apply(CrdtOp::SetProperty {
                node,
                prop_key: edit_field_id::NODE_NAME,
                value: PropValue::Bytes(name.as_bytes().to_vec()),
                ts: ts2,
            })
            .is_success()
        {
            return Err(format!("failed to name shader node {node}"));
        }
        if !store
            .apply(CrdtOp::AttachComponent {
                owner: node,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts: ts2,
            })
            .is_success()
        {
            return Err(format!("failed to attach ShaderNode {cid}"));
        }
        for (prop_key, value) in [
            (edit_field_id::SHADER_NODE_OP, PropValue::U32(op as u32)),
            (
                edit_field_id::SHADER_NODE_VALUE_TYPE,
                PropValue::U32(vtype as u32),
            ),
        ] {
            if !store
                .apply(CrdtOp::SetComponentProperty {
                    component_id: cid,
                    prop_key,
                    value,
                    ts: ts2,
                })
                .is_success()
            {
                return Err(format!("failed to configure ShaderNode {cid}"));
            }
        }
    }

    // Default tint = bright blue; wire tint -> SurfaceOut base_color (IN_A).
    for (component_id, prop_key, value) in [
        (
            300,
            edit_field_id::SHADER_NODE_CONST_F32X4,
            PropValue::F32x4([0.05, 0.15, 0.95, 1.0]),
        ),
        (
            301,
            edit_field_id::SHADER_NODE_IN_A,
            PropValue::ComponentRef(300),
        ),
    ] {
        if !store
            .apply(CrdtOp::SetComponentProperty {
                component_id,
                prop_key,
                value,
                ts: ts2,
            })
            .is_success()
        {
            return Err(format!("failed to wire ShaderNode {component_id}"));
        }
    }

    Ok(store)
}

fn render_dual_ast_cube(
    gpu: &HeadlessGpu,
    world: &WorldPassFixture,
    pipeline: &wgpu::RenderPipeline,
    material_bg: &wgpu::BindGroup,
) -> Result<ImageRgba8, String> {
    let target = gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    world.write_front_camera(&gpu.queue, Mat4::IDENTITY);

    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless-dual-ast-encoder"),
        });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("headless-dual-ast-pass"),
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

        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &world.draw_bg, &[0]);
        pass.set_bind_group(1, material_bg, &[]);
        pass.set_bind_group(2, &world.frame_lights.bind_group, &[]);
        pass.set_vertex_buffer(0, world.cube_vb.slice(..));
        pass.set_index_buffer(world.cube_ib.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..world.cube_index_count, 0, 0..1);
    }

    gpu.submit_and_readback_rgba8(encoder, &target)
}

#[test]
fn dual_ast_emitted_wgsl_draws_and_updates_dynamic_params_without_pso_rebuild() -> Result<(), String>
{
    let gpu = HeadlessGpu::new()?;
    let world = WorldPassFixture::new(&gpu);
    let texture_cache = GpuTextureCache::new(&gpu.device, &gpu.queue);

    let store = build_parameterized_dual_ast_scene()?;
    let entry = extract_dual_ast_shader_entry(&store, 200)
        .ok_or_else(|| "extract_dual_ast_shader_entry returned None for valid graph".to_owned())?;

    let dual_ast_bgl = create_dual_ast_material_bgl(&gpu.device);
    let pipeline_layout = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("headless-dual-ast-layout"),
            bind_group_layouts: &[&world.draw_bgl, &dual_ast_bgl, &world.frame_lights.bgl],
            push_constant_ranges: &[],
        });

    let pipeline = compile_dual_ast_pipeline(
        &gpu.device,
        &pipeline_layout,
        OFFSCREEN_FORMAT,
        &entry.wgsl,
        "headless-dual-ast-pso",
    )?;

    let buf_size = (entry.default_uniform_bytes.len().max(16)) as u64;
    let params_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("headless-dual-ast-params"),
        size: buf_size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    gpu.queue
        .write_buffer(&params_buf, 0, &entry.default_uniform_bytes);

    let white_view = texture_cache.default_view(DefaultTextureKind::WhiteSrgb);
    let mut bg_entries = Vec::with_capacity(2 + MAX_SHADER_TEX_SLOTS);
    bg_entries.push(wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Sampler(&world.sampler),
    });
    bg_entries.push(wgpu::BindGroupEntry {
        binding: 1,
        resource: params_buf.as_entire_binding(),
    });
    for slot in 0..MAX_SHADER_TEX_SLOTS {
        bg_entries.push(wgpu::BindGroupEntry {
            binding: (2 + slot) as u32,
            resource: wgpu::BindingResource::TextureView(white_view),
        });
    }
    let material_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("headless-dual-ast-bg"),
        layout: &dual_ast_bgl,
        entries: &bg_entries,
    });

    // Pass 1: default tint (blue).
    let img_blue = render_dual_ast_cube(&gpu, &world, &pipeline, &material_bg)?;
    assert!(
        img_blue.non_black_count() > 500,
        "expected visible Dual-AST cube pixels, got {}",
        img_blue.non_black_count()
    );
    let center_blue = img_blue.mean_rgb_in_rect(54, 54, 74, 74);
    assert!(
        center_blue[2] > 80.0
            && center_blue[2] > center_blue[0] + 40.0
            && center_blue[2] > center_blue[1] + 20.0,
        "expected blue-dominant Dual-AST default render, got RGB={center_blue:?}"
    );

    // Pass 2: dynamic parameter override (red) via queue.write_buffer only — zero PSO rebuild.
    let mut overrides = MaterialDynamicParams::new();
    overrides
        .set(
            "tint".to_owned(),
            DynamicParamValue::Color([0.95, 0.08, 0.05, 1.0]),
        )
        .map_err(|err| format!("failed to set dynamic override `tint`: {err:?}"))?;
    let instance = resolve_dual_ast_material_instance(&store, 200, &entry, &overrides);
    gpu.queue
        .write_buffer(&params_buf, 0, &instance.uniform_bytes);

    let img_red = render_dual_ast_cube(&gpu, &world, &pipeline, &material_bg)?;
    let center_red = img_red.mean_rgb_in_rect(54, 54, 74, 74);
    assert!(
        center_red[0] > 80.0
            && center_red[0] > center_red[1] + 40.0
            && center_red[0] > center_red[2] + 40.0,
        "expected red-dominant Dual-AST dynamic update render, got RGB={center_red:?}"
    );
    assert!(
        img_blue.diff_pixels(&img_red, 20) > 500,
        "expected substantial pixel change after dynamic parameter update"
    );
    Ok(())
}

#[test]
fn dual_ast_broken_wgsl_fails_closed() -> Result<(), String> {
    let gpu = HeadlessGpu::new()?;
    let world = WorldPassFixture::new(&gpu);
    let dual_ast_bgl = create_dual_ast_material_bgl(&gpu.device);
    let pipeline_layout = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("headless-dual-ast-broken-layout"),
            bind_group_layouts: &[&world.draw_bgl, &dual_ast_bgl, &world.frame_lights.bgl],
            push_constant_ranges: &[],
        });

    let broken = "@vertex fn vs_only() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }";
    let res = compile_dual_ast_pipeline(
        &gpu.device,
        &pipeline_layout,
        OFFSCREEN_FORMAT,
        broken,
        "broken-dual-ast",
    );
    assert!(
        res.is_err(),
        "Dual-AST pipeline compilation must fail closed on missing fs_main / invalid WGSL"
    );
    Ok(())
}
