//! World GLB mesh GPU buffer/texture upload helpers and `SceneStore` render-def projection.
//!
//! Guarantees: converts `CpuMesh` into wgpu vertex/index buffers and sRGB texture bind groups,
//! and projects `SceneStore` MeshRenderer/Grab components into `BoxDefs` + mesh list.
//! Non-guarantees: swapchain management or per-frame draw pass orchestration (see `gpu`).

use wgpu::util::DeviceExt;

use crate::mesh::CpuMesh;

use super::pose_uniforms::{BoxDefs, MeshVertex, ProceduralDrawShape};

/// Build world mesh GPU buffers. Empty shell uses a 1-vert dummy + `index_count=0` (x007d).
pub(super) fn world_mesh_buffers(
    device: &wgpu::Device,
    mesh: &CpuMesh,
) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    if mesh.indices.is_empty() {
        let dummy = [MeshVertex {
            position: [0.0, 0.0, 0.0],
            normal: crate::mesh::DEFAULT_NORMAL,
            tangent: crate::mesh::DEFAULT_TANGENT,
            uv0: [0.0, 0.0],
        }];
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh-vertices-empty"),
            contents: bytemuck::cast_slice(&dummy),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh-indices-empty"),
            contents: bytemuck::cast_slice(&[0u32]),
            usage: wgpu::BufferUsages::INDEX,
        });
        return (vertex_buffer, index_buffer, 0);
    }
    let vertices: Vec<MeshVertex> = mesh
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: mesh
                .normals
                .get(i)
                .copied()
                .unwrap_or(crate::mesh::DEFAULT_NORMAL),
            tangent: mesh
                .tangents
                .get(i)
                .copied()
                .unwrap_or(crate::mesh::DEFAULT_TANGENT),
            uv0: mesh.uv0.get(i).copied().unwrap_or([0.0, 0.0]),
        })
        .collect();
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-indices"),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    (vertex_buffer, index_buffer, mesh.indices.len() as u32)
}

/// Upload an RGBA8 sRGB texture and return both its PBS `@group(1)` bind group and raw
/// `TextureView` (shared by Toon `@group(1)` baseColor fallback · s-1044).
///
/// Fail-closed: returns `None` when dimensions exceed `max_texture_dimension_2d`, are zero,
/// overflow byte stride, or do not match `pixels.len()`.
#[allow(clippy::too_many_arguments)]
pub(super) fn create_srgb_texture_and_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    material_pbs_buffer: &wgpu::Buffer,
    width: u32,
    height: u32,
    pixels: &[u8],
    label: &str,
) -> Option<(wgpu::BindGroup, wgpu::TextureView)> {
    let max_dim = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > max_dim || height > max_dim {
        log::warn!("skipping texture `{label}`: dims {width}x{height} outside 1..={max_dim}");
        return None;
    }
    let bytes_per_row = width.checked_mul(4)?;
    let expected_len = (bytes_per_row as usize).checked_mul(height as usize)?;
    if pixels.len() != expected_len {
        log::warn!(
            "skipping texture `{label}`: pixel buffer len {} != expected {expected_len}",
            pixels.len()
        );
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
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
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: material_pbs_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<
                        crate::material::MaterialPbsUniform,
                    >() as u64),
                }),
            },
        ],
    });
    Some((bg, view))
}

/// Upload an RGBA8 sRGB texture and bind it with `sampler` to `@group(1)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn create_srgb_texture_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    material_pbs_buffer: &wgpu::Buffer,
    width: u32,
    height: u32,
    pixels: &[u8],
    label: &str,
) -> Option<wgpu::BindGroup> {
    create_srgb_texture_and_bind_group(
        device,
        queue,
        bgl,
        sampler,
        material_pbs_buffer,
        width,
        height,
        pixels,
        label,
    )
    .map(|(bg, _)| bg)
}

/// GPU buffers for one remounted world GLB (#354 / s-1044).
pub(super) struct GpuWorldMesh {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) index_count: u32,
    pub(super) radius: f32,
    pub(super) base_color_bg: Option<wgpu::BindGroup>,
    /// Raw sRGB view of the GLB `baseColorTexture` for Toon `@group(1)` binding (s-1044).
    pub(super) base_color_view: Option<wgpu::TextureView>,
    /// Non-zero monotonic cache ID identifying `base_color_view` (`0` when untextured · s-1044).
    pub(super) base_color_tex_id: u64,
    /// Tracks whether the source `CpuMesh` carried `base_color` so a rejected/oversized GPU
    /// texture upload does not trigger repeated re-upload attempts on subsequent polls.
    pub(super) has_source_base_color: bool,
}

/// Merge sparse SceneStore shape/mesh/grab definitions into box_defs and scene_meshes
/// (S12 / s-715 / s-735 / s-737 / s-770).
///
/// Priority: valid 64-hex `BLAKE3` mesh wins over procedural shapes. Procedural draw uses
/// enabled `Renderer`-role + explicit resolved `Mesh` / `Material`-role views. Material-only
/// `HALF_EXTENT` draw is **removed**
/// ([`alchemy_shared_sim::MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`] = `"removed"`).
/// Manifest / primitive nodes without enabled `Material` or `Renderer` roles may still
/// project node `HALF_EXTENT` (draw gate is narrower than Grab FLAGS gate; s-737
/// only removes Material-only draw).
/// Grab: ObjectRoot-subtree (or Phase1 same-entity) `Grab` + valid `Collider` roles; hit OBB
/// (`half_extents` + `offset`, s-883) from `ColliderAssetView` via
/// [`alchemy_shared_sim::entity_grab_hit_collider_view`] (kept out
/// of draw map so ObjectRoot is not double-drawn). Legacy `SCENE_FLAG_GRABBABLE` is suppressed
/// whenever [`alchemy_shared_sim::entity_has_component_authoring_role`] is true
/// (component authoring path; FLAGS are not Grab SSoT there).
/// When `store` is non-empty, trashed / missing entities are removed from both projections.
/// Returns the first live mesh entity id if any.
pub(crate) fn project_render_defs_from_scene_store(
    store: &alchemy_shared_sim::SceneStore,
    box_defs: &mut BoxDefs,
    scene_meshes: &mut Vec<(u32, String)>,
) -> Option<u32> {
    if !store.is_empty() {
        box_defs.half_extents.retain(|&eid, _| store.is_live(eid));
        box_defs.draw_shapes.retain(|&eid, _| store.is_live(eid));
        box_defs
            .grab_half_extents
            .retain(|&eid, _| store.is_live(eid));
        box_defs.grab_hit_obbs.retain(|&eid, _| store.is_live(eid));
        box_defs.grabbable.retain(|&eid| store.is_live(eid));
        box_defs.static_meshes.retain(|&eid, _| store.is_live(eid));
        scene_meshes.retain(|(eid, _)| store.is_live(*eid));
    }

    let mut ids: Vec<u32> = store.entity_ids().to_vec();
    ids.sort_unstable();

    for eid in ids {
        if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) {
            continue;
        }
        if store.is_trashed(eid) || !store.is_live(eid) {
            box_defs.half_extents.remove(&eid);
            box_defs.draw_shapes.remove(&eid);
            box_defs.grab_half_extents.remove(&eid);
            box_defs.grab_hit_obbs.remove(&eid);
            box_defs.grabbable.remove(&eid);
            box_defs.static_meshes.remove(&eid);
            scene_meshes.retain(|(id, _)| *id != eid);
            continue;
        }
        if let Some(hex) = store.node_blake3_hex(eid) {
            box_defs.half_extents.remove(&eid);
            box_defs.draw_shapes.remove(&eid);
            box_defs.grab_half_extents.remove(&eid);
            box_defs.grab_hit_obbs.remove(&eid);
            box_defs.grabbable.remove(&eid);
            box_defs.static_meshes.remove(&eid);
            if let Some((_, existing)) = scene_meshes.iter_mut().find(|(id, _)| *id == eid) {
                *existing = hex;
            } else {
                scene_meshes.push((eid, hex));
            }
            continue;
        }

        let has_draw_extent =
            if let Some(he) = alchemy_shared_sim::entity_projected_draw_half_extent(store, eid) {
                box_defs.half_extents.insert(eid, he);
                true
            } else {
                box_defs.half_extents.remove(&eid);
                false
            };

        match alchemy_shared_sim::entity_projected_draw_mesh(store, eid) {
            Some(alchemy_shared_sim::MeshAssetView::Box { half_extents, .. }) => {
                box_defs.static_meshes.remove(&eid);
                box_defs
                    .draw_shapes
                    .insert(eid, ProceduralDrawShape::Box { half_extents });
            }
            Some(alchemy_shared_sim::MeshAssetView::Sphere { radius, segments }) => {
                box_defs.static_meshes.remove(&eid);
                box_defs
                    .draw_shapes
                    .insert(eid, ProceduralDrawShape::Sphere { radius, segments });
            }
            Some(alchemy_shared_sim::MeshAssetView::Quad { width, depth }) => {
                box_defs.static_meshes.remove(&eid);
                box_defs
                    .draw_shapes
                    .insert(eid, ProceduralDrawShape::Quad { width, depth });
            }
            Some(alchemy_shared_sim::MeshAssetView::Cone {
                radius,
                height,
                sides,
            }) => {
                box_defs.static_meshes.remove(&eid);
                box_defs.draw_shapes.insert(
                    eid,
                    ProceduralDrawShape::Cone {
                        radius,
                        height,
                        sides,
                    },
                );
            }
            Some(alchemy_shared_sim::MeshAssetView::Static { blake3 }) => {
                // StaticMesh draws its GLB (or placeholder) directly via `static_meshes`
                // rather than as a procedural box/sphere/quad (s-814).
                box_defs.draw_shapes.remove(&eid);
                box_defs.half_extents.remove(&eid);
                let hex = alchemy_protocol::encode_blake3_hex_32(&blake3);
                let needs_update = box_defs
                    .static_meshes
                    .get(&eid)
                    .is_none_or(|existing| existing.as_ref() != hex.as_str());
                if needs_update {
                    box_defs
                        .static_meshes
                        .insert(eid, std::sync::Arc::<str>::from(hex));
                }
            }
            None => {
                box_defs.draw_shapes.remove(&eid);
                box_defs.static_meshes.remove(&eid);
            }
        }

        // Canonical grab: ObjectRoot subtree (or Phase1 same-entity) Grab + Collider roles.
        // Legacy component-less node grab is isolated in `alchemy_shared_sim::legacy_compat` (s-773).
        let component_grab = alchemy_shared_sim::entity_component_grabbable(store, eid);
        let legacy_grab = !component_grab
            && alchemy_shared_sim::legacy_compat::legacy_node_grab_eligible(
                store,
                eid,
                has_draw_extent,
            );
        if component_grab || legacy_grab {
            box_defs.grabbable.insert(eid);
        } else {
            box_defs.grabbable.remove(&eid);
        }
        if let Some(collider) = alchemy_shared_sim::entity_grab_hit_collider_view(store, eid) {
            box_defs
                .grab_half_extents
                .insert(eid, collider.uniform_half_extent());
            box_defs.grab_hit_obbs.insert(
                eid,
                super::pose_uniforms::GrabHitObb {
                    half_extents: collider.bounding_half_extents(),
                    offset: collider.local_offset(),
                },
            );
        } else {
            box_defs.grab_half_extents.remove(&eid);
            box_defs.grab_hit_obbs.remove(&eid);
        }
    }

    scene_meshes.first().map(|(id, _)| *id)
}
