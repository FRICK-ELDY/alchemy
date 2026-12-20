//! Canvas pose resolution, distance LOD update, and scene signature helpers for `UixEngine`.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::UI_CANVAS_DEFAULT_BG_COLOR;
use alchemy_shared_sim::{ComponentKind, EntityId, SceneStore};
use glam::{Mat4, Quat, Vec3};

use crate::spatial_lens::lod::update_panel_lod;

use super::bake::{read_rgba, BakedCanvas};
use super::engine::{SceneSig, UixPoseSource};

pub(super) fn take_or_reuse_canvas(
    prev_canvases: &mut Vec<BakedCanvas>,
    free_pool: &mut Vec<BakedCanvas>,
    entity_id: EntityId,
) -> BakedCanvas {
    if let Some(pos) = prev_canvases.iter().position(|c| c.entity_id == entity_id) {
        return prev_canvases.swap_remove(pos);
    }
    let mut canvas = free_pool.pop().unwrap_or_default();
    canvas.reset_for_reuse(entity_id);
    canvas
}

pub(super) fn read_canvas_bg_for_entity(scene: &SceneStore, entity_id: EntityId) -> [f32; 4] {
    super::layout::first_enabled_component(scene, entity_id, ComponentKind::Canvas)
        .map(|cid| {
            read_rgba(
                scene,
                cid,
                edit_field_id::UI_CANVAS_BG_COLOR,
                UI_CANVAS_DEFAULT_BG_COLOR,
            )
        })
        .unwrap_or(UI_CANVAS_DEFAULT_BG_COLOR)
}

pub(super) fn update_canvas_pose_and_lod(
    canvas: &mut BakedCanvas,
    pose_source: UixPoseSource<'_>,
    camera_eye: Option<Vec3>,
) {
    match resolve_canvas_pose(pose_source, canvas.entity_id) {
        Some((mat, sx, sy)) => {
            canvas.has_valid_pose = true;
            canvas.header.world_matrix = mat.to_cols_array_2d();
            canvas.header.dimensions[2] = canvas.base_width_m * sx;
            canvas.header.dimensions[3] = canvas.base_height_m * sy;
            let next_lod = match camera_eye {
                Some(eye) if eye.is_finite() => update_panel_lod(mat, eye, canvas.lod_level),
                _ => 0,
            };
            canvas.lod_level = next_lod;
            canvas.header.lod_level = next_lod;
        }
        None => {
            canvas.has_valid_pose = false;
        }
    }
}

pub(super) fn compute_scene_sig(scene: &SceneStore) -> SceneSig {
    let first_canvas_id = scene
        .component_ids_of_kind(ComponentKind::Canvas)
        .first()
        .and_then(|&cid| scene.component(cid))
        .map(|c| c.owner)
        .unwrap_or(0);
    (
        scene.mutation_rev(),
        scene.len(),
        scene.max_lamport(),
        first_canvas_id,
    )
}

/// Resolve world transform (rotation + translation) and `(scale_x, scale_y)` for a `Canvas`
/// entity from `pose_source`. Returns `None` fail-closed when no valid pose is available.
fn resolve_canvas_pose(
    pose_source: UixPoseSource<'_>,
    entity_id: EntityId,
) -> Option<(Mat4, f32, f32)> {
    match pose_source {
        UixPoseSource::Fixed(mat) => Some((mat, 1.0, 1.0)),
        UixPoseSource::Shared { shared, display } => {
            let p = shared.canvas_display_pose(entity_id, display)?;
            sanitize_canvas_trs([p.x, p.y, p.z], [p.qx, p.qy, p.qz, p.qw], [p.sx, p.sy])
        }
        UixPoseSource::DisplayFrame(display) => {
            let d = display?;
            let row = d.pose_for_entity(entity_id)?;
            sanitize_canvas_trs(row.pos, row.rot, [row.scale[0], row.scale[1]])
        }
    }
}

fn sanitize_canvas_trs(
    pos: [f32; 3],
    rot: [f32; 4],
    scale_xy: [f32; 2],
) -> Option<(Mat4, f32, f32)> {
    let pos = Vec3::from(pos);
    if !pos.is_finite() {
        return None;
    }
    let rot = Quat::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
    let rot = if rot.length_squared() > 1e-8 && rot.is_finite() {
        rot.normalize()
    } else {
        Quat::IDENTITY
    };
    let sx = if scale_xy[0].is_finite() {
        scale_xy[0].abs().clamp(1e-3, 100.0)
    } else {
        1.0
    };
    let sy = if scale_xy[1].is_finite() {
        scale_xy[1].abs().clamp(1e-3, 100.0)
    } else {
        1.0
    };
    Some((Mat4::from_rotation_translation(rot, pos), sx, sy))
}
