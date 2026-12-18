//! 3D ray → `UiCanvas` OBB → 2D `UiButton` hit resolution.
//!
//! Guarantees:
//! - Uses the same `ray_dash_canvas_uv` OBB math as Dash / Spatial Lens so visual boards and
//!   clickable regions match exactly.
//! - Respects `UiCanvas.interactable` and `UiRectPx` clip bounds; top-most button in DFS draw
//!   order wins on overlap, and nearest canvas along the ray wins across canvases.
//!
//! Non-guarantees:
//! - Occlusion by opaque world geometry (callers compare `hit.t` against world hit distance).

use alchemy_protocol::{edit_field_id, hash_flags, UNSET_FIELD_HASH};
use alchemy_shared_sim::{ComponentId, EntityId, PropValue, SceneStore};
use anyhow::Result;

use crate::scene::SharedState;
use crate::spatial_lens::inspector_edit::publish_set_component_field;
use crate::spatial_lens::ray_dash_canvas_uv;
use crate::world_hit::Ray;

use super::bake::BakedWorldCanvas;

/// Result of hitting a world-space `UiButton` with a 3D laser / pointer ray.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldUiButtonHit {
    pub canvas_entity_id: EntityId,
    pub button_entity_id: EntityId,
    pub button_component_id: ComponentId,
    pub current_pulse: u32,
    pub t: f32,
    pub canvas_uv: [f32; 2],
}

/// Find the nearest interactable `UiButton` hit by `ray` across `canvases`.
pub fn pick_world_ui_button(ray: Ray, canvases: &[BakedWorldCanvas]) -> Option<WorldUiButtonHit> {
    let mut best: Option<WorldUiButtonHit> = None;

    for canvas in canvases {
        if !canvas.has_valid_pose || !canvas.interactable || canvas.buttons.is_empty() {
            continue;
        }
        let Some((t, u, v)) = ray_dash_canvas_uv(ray, &canvas.header) else {
            continue;
        };
        if let Some(prev) = &best {
            if t >= prev.t {
                continue;
            }
        }
        // Top-most button in draw order (last wins).
        let mut matched = None;
        for btn in &canvas.buttons {
            if btn.clip.contains(u, v) && btn.rect.contains(u, v) {
                matched = Some(*btn);
            }
        }
        if let Some(btn) = matched {
            best = Some(WorldUiButtonHit {
                canvas_entity_id: canvas.entity_id,
                button_entity_id: btn.entity_id,
                button_component_id: btn.component_id,
                current_pulse: btn.current_pulse,
                t,
                canvas_uv: [u, v],
            });
        }
    }

    best
}

/// Publish a signed `EditSetField(UI_BUTTON_PULSE)` increment for a clicked world UI button.
pub fn publish_world_ui_button_click(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    scene: &SceneStore,
    hit: WorldUiButtonHit,
) -> Result<u64> {
    let (cur, expected_hash) =
        match scene.component_property(hit.button_component_id, edit_field_id::UI_BUTTON_PULSE) {
            Some(PropValue::U32(v)) => (*v, hash_flags(*v).to_vec()),
            _ => (0, UNSET_FIELD_HASH.to_vec()),
        };
    let next = cur.wrapping_add(1);
    publish_set_component_field(
        shared,
        zenoh,
        hit.button_entity_id,
        hit.button_component_id,
        edit_field_id::UI_BUTTON_PULSE,
        PropValue::U32(next),
        expected_hash,
    )
}
