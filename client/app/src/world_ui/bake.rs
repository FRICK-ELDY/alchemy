//! Dirty-gated `UiCanvas` baker producing `GpuPanelHeader` + `GpuUiPrim` slices for `SpatialLensGpu`.
//!
//! Guarantees:
//! - Skips layout and primitive rebuild when `(scene.mutation_rev(), scene.len(), max_lamport, first_canvas_id)`
//!   and [`WorldUiHoverState`] are unchanged (and no Tier-2 atlas re-pin is required), updating only
//!   `world_matrix` and entity scale from the per-frame `DisplayFrame` poses.
//! - Re-pins Tier-2 glyphs whenever `boards_tier2_begun` advances the `Tier2Atlas` epoch and any
//!   baked canvas contains Tier-2 glyphs; omits partially-missing glyph runs fail-closed when
//!   `layout.omitted_glyphs > 0`.
//! - Omits canvases that lack a valid pose in `DisplayFrame` (fail-closed; never flashes at origin).
//! - Caps baked canvases at [`MAX_WORLD_UI_CANVASES`] and prims per canvas at
//!   [`MAX_PRIMS_PER_CANVAS`].
//! - Supports both Tier-1 ASCII MSDF (`push_ascii_glyphs`) and Tier-2 CJK dynamic atlas
//!   (`Tier2Atlas::layout_glyphs`) with Left/Center/Right alignment.
//!
//! Non-guarantees:
//! - Multi-line text wrapping or DirectNumber shader expansion (Phase 2+).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR, UI_CANVAS_DEFAULT_BG_COLOR,
    UI_CANVAS_DEFAULT_HEIGHT_M, UI_CANVAS_DEFAULT_RES_X, UI_CANVAS_DEFAULT_RES_Y,
    UI_CANVAS_DEFAULT_WIDTH_M, UI_IMAGE_DEFAULT_BORDER_COLOR, UI_IMAGE_DEFAULT_BORDER_WIDTH,
    UI_IMAGE_DEFAULT_COLOR, UI_IMAGE_DEFAULT_CORNER_RADIUS, UI_TEXT_DEFAULT_COLOR,
    UI_TEXT_DEFAULT_SIZE,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};
use alchemy_ui_text::Tier2Atlas;
use glam::{Mat4, Quat, Vec3};

use crate::spatial_lens::msdf::{
    measure_ascii_width, msdf_glyph_payload, push_ascii_glyphs, AsciiGlyphBlit, DASH_ADVANCE_SCALE,
};
use crate::spatial_lens::prim::{
    pack_panel_kind, pack_rgba8, rounded_box_payload, GpuPanelHeader, GpuUiPrim, UiPrimKind,
};
use crate::spatial_lens::Tier2GpuSlot;
use crate::sync::epoch_view::DisplayFrame;

use super::layout::{
    compute_canvas_layout, is_node_active, LaidOutNode, UiRectPx, MAX_WORLD_UI_CANVASES,
};

/// Hard ceiling on emitted [`GpuUiPrim`] items per `UiCanvas`.
pub const MAX_PRIMS_PER_CANVAS: usize = 1024;

/// Currently hovered / pressed world UI button state (for button color feedback).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldUiHoverState {
    pub hovered_button: Option<ComponentId>,
    pub pressed_button: Option<ComponentId>,
}

/// Interactive `UiButton` hit rectangle in canvas virtual pixels (top-left origin, Y-down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonHitRect {
    pub entity_id: EntityId,
    pub component_id: ComponentId,
    pub rect: UiRectPx,
    pub clip: UiRectPx,
    pub current_pulse: u32,
}

/// Cached baked output for one `UiCanvas` entity.
#[derive(Clone, Debug)]
pub struct BakedWorldCanvas {
    pub entity_id: EntityId,
    pub interactable: bool,
    pub has_valid_pose: bool,
    pub base_width_m: f32,
    pub base_height_m: f32,
    pub header: GpuPanelHeader,
    pub prims: Vec<GpuUiPrim>,
    pub buttons: Vec<ButtonHitRect>,
}

/// Scene signature used for dirty gating (includes `max_lamport` and first canvas ID to avoid
/// cross-room cache collisions on `SceneStore` replacement).
type SceneSig = (u64, usize, u64, EntityId);

/// Dirty-gated cache of all world-space `UiCanvas` boards in the current room.
#[derive(Default)]
pub struct WorldUiCache {
    last_scene_sig: Option<SceneSig>,
    last_hover: WorldUiHoverState,
    has_tier2_glyphs: bool,
    canvases: Vec<BakedWorldCanvas>,
    layout_scratch: Vec<LaidOutNode>,
    rebuild_count: u64,
}

impl WorldUiCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of full layout/prim rebuilds performed (telemetry / unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    /// Currently cached canvases (ordered deterministically by `EntityId`).
    #[inline]
    pub fn canvases(&self) -> &[BakedWorldCanvas] {
        &self.canvases
    }

    /// Returns true if [`Self::sync`] will perform a full layout/prim rebuild this frame.
    ///
    /// Callers use this before calling `begin_boards_tier2_frame()` so clean frames without
    /// Tier-2 changes do not needlessly invalidate `Tier2Atlas` pins.
    pub fn needs_rebake(
        &self,
        scene: &SceneStore,
        hover: WorldUiHoverState,
        boards_tier2_begun: bool,
    ) -> bool {
        let sig = compute_scene_sig(scene);
        self.last_scene_sig != Some(sig)
            || self.last_hover != hover
            || (boards_tier2_begun && self.has_tier2_glyphs)
    }

    /// Update the cache from `scene` + `display` poses, rebuilding layout/prims only when
    /// `scene` mutated, `hover` changed, or `boards_tier2_begun` requires Tier-2 re-pinning.
    pub fn sync(
        &mut self,
        scene: &SceneStore,
        display: Option<&DisplayFrame>,
        hover: WorldUiHoverState,
        boards_tier2_begun: bool,
        mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        let sig = compute_scene_sig(scene);
        let needs_rebuild = self.last_scene_sig != Some(sig)
            || self.last_hover != hover
            || (boards_tier2_begun && self.has_tier2_glyphs);

        if needs_rebuild {
            self.canvases.clear();
            self.has_tier2_glyphs = false;
            self.rebuild_count = self.rebuild_count.wrapping_add(1);
            self.last_scene_sig = Some(sig);
            self.last_hover = hover;

            let mut canvas_entities: Vec<(EntityId, ComponentId)> = Vec::new();
            for &cid in scene.component_ids_of_kind(ComponentKind::UiCanvas) {
                if let Some(comp) = scene.component(cid) {
                    if comp.attached && comp.enabled && is_node_active(scene, comp.owner) {
                        canvas_entities.push((comp.owner, comp.id));
                    }
                }
            }
            // Deterministic order by EntityId, keeping minimum ComponentId per entity.
            canvas_entities.sort_unstable();
            canvas_entities.dedup_by_key(|(eid, _)| *eid);
            canvas_entities.truncate(MAX_WORLD_UI_CANVASES);

            for (entity_id, canvas_cid) in canvas_entities {
                let base_width_m = read_f32_range(
                    scene,
                    canvas_cid,
                    edit_field_id::UI_CANVAS_WIDTH_M,
                    0.05,
                    20.0,
                    UI_CANVAS_DEFAULT_WIDTH_M,
                );
                let base_height_m = read_f32_range(
                    scene,
                    canvas_cid,
                    edit_field_id::UI_CANVAS_HEIGHT_M,
                    0.05,
                    20.0,
                    UI_CANVAS_DEFAULT_HEIGHT_M,
                );
                let res_x = read_f32_range(
                    scene,
                    canvas_cid,
                    edit_field_id::UI_CANVAS_RES_X,
                    64.0,
                    4096.0,
                    UI_CANVAS_DEFAULT_RES_X,
                );
                let res_y = read_f32_range(
                    scene,
                    canvas_cid,
                    edit_field_id::UI_CANVAS_RES_Y,
                    64.0,
                    4096.0,
                    UI_CANVAS_DEFAULT_RES_Y,
                );
                let bg_color = read_rgba(
                    scene,
                    canvas_cid,
                    edit_field_id::UI_CANVAS_BG_COLOR,
                    UI_CANVAS_DEFAULT_BG_COLOR,
                );
                let interactable = match scene
                    .component_property(canvas_cid, edit_field_id::UI_CANVAS_INTERACTABLE)
                {
                    Some(PropValue::Bool(b)) => *b,
                    _ => true,
                };

                compute_canvas_layout(scene, entity_id, res_x, res_y, &mut self.layout_scratch);

                let mut prims = Vec::new();
                let mut buttons = Vec::new();
                let full_clip = [0.0, 0.0, res_x, res_y];

                // Canvas background plate.
                if bg_color[3] > 0.001 && prims.len() < MAX_PRIMS_PER_CANVAS {
                    prims.push(GpuUiPrim {
                        rect: [0.0, 0.0, res_x, res_y],
                        clip_rect: full_clip,
                        payload: rounded_box_payload(12.0, 1.0, 0.0),
                        panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                        color_rgba: pack_rgba_f32(bg_color),
                        border_rgba: pack_rgba8(90, 108, 138, 180),
                        binding_id: 0,
                    });
                }

                for node in &self.layout_scratch {
                    let board_rect = canvas_to_board_rect(node.rect, res_y);
                    let board_clip = canvas_to_board_clip(node.clip, res_y);

                    // Always register interactive buttons even if prim budget is already full.
                    let button_override = node.button_cid.and_then(|bcid| {
                        let pulse =
                            match scene.component_property(bcid, edit_field_id::UI_BUTTON_PULSE) {
                                Some(PropValue::U32(p)) => *p,
                                _ => 0,
                            };
                        buttons.push(ButtonHitRect {
                            entity_id: node.entity_id,
                            component_id: bcid,
                            rect: node.rect,
                            clip: node.clip,
                            current_pulse: pulse,
                        });
                        if hover.pressed_button == Some(bcid) {
                            Some(read_rgba(
                                scene,
                                bcid,
                                edit_field_id::UI_BUTTON_PRESS_COLOR,
                                UI_BUTTON_DEFAULT_PRESS_COLOR,
                            ))
                        } else if hover.hovered_button == Some(bcid) {
                            Some(read_rgba(
                                scene,
                                bcid,
                                edit_field_id::UI_BUTTON_HOVER_COLOR,
                                UI_BUTTON_DEFAULT_HOVER_COLOR,
                            ))
                        } else {
                            None
                        }
                    });

                    if prims.len() >= MAX_PRIMS_PER_CANVAS {
                        continue;
                    }

                    // UiImage (or fallback button plate when UiButton is attached without UiImage).
                    if let Some(icid) = node.image_cid {
                        let fill = button_override.unwrap_or_else(|| {
                            read_rgba(
                                scene,
                                icid,
                                edit_field_id::UI_IMAGE_COLOR,
                                UI_IMAGE_DEFAULT_COLOR,
                            )
                        });
                        let border = read_rgba(
                            scene,
                            icid,
                            edit_field_id::UI_IMAGE_BORDER_COLOR,
                            UI_IMAGE_DEFAULT_BORDER_COLOR,
                        );
                        let radius = read_f32_range(
                            scene,
                            icid,
                            edit_field_id::UI_IMAGE_CORNER_RADIUS,
                            0.0,
                            256.0,
                            UI_IMAGE_DEFAULT_CORNER_RADIUS,
                        );
                        let border_w = read_f32_range(
                            scene,
                            icid,
                            edit_field_id::UI_IMAGE_BORDER_WIDTH,
                            0.0,
                            64.0,
                            UI_IMAGE_DEFAULT_BORDER_WIDTH,
                        );
                        if prims.len() < MAX_PRIMS_PER_CANVAS {
                            prims.push(GpuUiPrim {
                                rect: board_rect,
                                clip_rect: board_clip,
                                payload: rounded_box_payload(radius, border_w, 0.0),
                                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                                color_rgba: pack_rgba_f32(fill),
                                border_rgba: pack_rgba_f32(border),
                                binding_id: 0,
                            });
                        }
                    } else if node.button_cid.is_some() && prims.len() < MAX_PRIMS_PER_CANVAS {
                        let fill = button_override.unwrap_or(UI_IMAGE_DEFAULT_COLOR);
                        prims.push(GpuUiPrim {
                            rect: board_rect,
                            clip_rect: board_clip,
                            payload: rounded_box_payload(8.0, 1.0, 0.0),
                            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                            color_rgba: pack_rgba_f32(fill),
                            border_rgba: pack_rgba_f32(UI_IMAGE_DEFAULT_BORDER_COLOR),
                            binding_id: 0,
                        });
                    }

                    // UiText label.
                    if let Some(tcid) = node.text_cid {
                        let text = match scene
                            .component_property(tcid, edit_field_id::UI_TEXT_CONTENT)
                        {
                            Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("Label"),
                            _ => "Label",
                        };
                        if !text.is_empty() && prims.len() < MAX_PRIMS_PER_CANVAS {
                            let color = read_rgba(
                                scene,
                                tcid,
                                edit_field_id::UI_TEXT_COLOR,
                                UI_TEXT_DEFAULT_COLOR,
                            );
                            let size_px = read_f32_range(
                                scene,
                                tcid,
                                edit_field_id::UI_TEXT_SIZE,
                                8.0,
                                160.0,
                                UI_TEXT_DEFAULT_SIZE,
                            );
                            let align = match scene
                                .component_property(tcid, edit_field_id::UI_TEXT_ALIGN)
                            {
                                Some(PropValue::U32(a)) if *a <= 2 => *a,
                                _ => 0,
                            };
                            let used_tier2 = pack_ui_text(
                                text,
                                board_rect,
                                board_clip,
                                size_px,
                                align,
                                pack_rgba_f32(color),
                                &mut prims,
                                tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                            );
                            self.has_tier2_glyphs |= used_tier2;
                        }
                    }
                }

                let (has_valid_pose, world_matrix, eff_w, eff_h) =
                    match entity_world_pose(display, entity_id) {
                        Some((mat, sx, sy)) => (true, mat, base_width_m * sx, base_height_m * sy),
                        None => (false, Mat4::IDENTITY, base_width_m, base_height_m),
                    };
                let prim_count = prims.len() as u32;
                self.canvases.push(BakedWorldCanvas {
                    entity_id,
                    interactable,
                    has_valid_pose,
                    base_width_m,
                    base_height_m,
                    header: GpuPanelHeader {
                        world_matrix: world_matrix.to_cols_array_2d(),
                        dimensions: [res_x, res_y, eff_w, eff_h],
                        prim_start_index: 0,
                        prim_count,
                        lod_level: 0,
                        _pad: 0,
                    },
                    prims,
                    buttons,
                });
            }
        } else {
            // Fast path: layout and prims are clean; refresh world pose + scale only.
            for canvas in &mut self.canvases {
                match entity_world_pose(display, canvas.entity_id) {
                    Some((mat, sx, sy)) => {
                        canvas.has_valid_pose = true;
                        canvas.header.world_matrix = mat.to_cols_array_2d();
                        canvas.header.dimensions[2] = canvas.base_width_m * sx;
                        canvas.header.dimensions[3] = canvas.base_height_m * sy;
                    }
                    None => {
                        canvas.has_valid_pose = false;
                    }
                }
            }
        }
    }

    /// Append all cached world UI panels into shared `SpatialLensGpu` upload buffers in World space.
    pub fn append_to_upload(
        &self,
        out_headers: &mut Vec<GpuPanelHeader>,
        out_prims: &mut Vec<GpuUiPrim>,
    ) {
        self.append_to_upload_transformed(out_headers, out_prims, Mat4::IDENTITY);
    }

    /// Append all cached world UI panels into shared `SpatialLensGpu` upload buffers, left-multiplying
    /// each panel's `world_matrix` by `board_transform` (e.g. `floor_model` for XR Stage space).
    pub fn append_to_upload_transformed(
        &self,
        out_headers: &mut Vec<GpuPanelHeader>,
        out_prims: &mut Vec<GpuUiPrim>,
        board_transform: Mat4,
    ) {
        let apply_transform = board_transform != Mat4::IDENTITY;
        for canvas in &self.canvases {
            if !canvas.has_valid_pose || canvas.prims.is_empty() {
                continue;
            }
            let Ok(panel_index) = u16::try_from(out_headers.len()) else {
                break;
            };
            let prim_start = out_prims.len() as u32;
            let mut header = canvas.header;
            if apply_transform {
                let mat = board_transform * Mat4::from_cols_array_2d(&header.world_matrix);
                header.world_matrix = mat.to_cols_array_2d();
            }
            header.prim_start_index = prim_start;
            header.prim_count = canvas.prims.len() as u32;
            out_headers.push(header);

            for &prim in &canvas.prims {
                let mut patched = prim;
                patched.panel_and_kind =
                    (patched.panel_and_kind & 0xffff_0000) | u32::from(panel_index);
                out_prims.push(patched);
            }
        }
    }
}

fn compute_scene_sig(scene: &SceneStore) -> SceneSig {
    let first_canvas_id = scene
        .component_ids_of_kind(ComponentKind::UiCanvas)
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

#[allow(clippy::too_many_arguments)]
fn pack_ui_text(
    text: &str,
    board_rect: [f32; 4],
    board_clip: [f32; 4],
    size_px: f32,
    align: u32,
    color_rgba: u32,
    out: &mut Vec<GpuUiPrim>,
    tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
) -> bool {
    let remaining = MAX_PRIMS_PER_CANVAS.saturating_sub(out.len());
    if remaining == 0 {
        return false;
    }
    let origin_y = board_rect[1] + (board_rect[3] - size_px) * 0.5;
    if text.is_ascii() {
        let clipped = if text.len() > remaining {
            &text[..remaining]
        } else {
            text
        };
        let text_w = measure_ascii_width(clipped, size_px, DASH_ADVANCE_SCALE);
        let origin_x = match align {
            1 => board_rect[0] + (board_rect[2] - text_w) * 0.5,
            2 => board_rect[0] + (board_rect[2] - text_w - 6.0).max(0.0),
            _ => board_rect[0] + 6.0,
        };
        push_ascii_glyphs(
            out,
            AsciiGlyphBlit {
                panel: 0,
                origin_x,
                origin_y,
                size_px,
                tracking: DASH_ADVANCE_SCALE,
                clip: board_clip,
                color_rgba,
                binding_id: 0,
                text: clipped,
                flags_override: None,
            },
        );
        false
    } else if let Some((atlas, slot)) = tier2 {
        let base_origin_x = board_rect[0] + 6.0;
        let layout = atlas.layout_glyphs(text, base_origin_x, origin_y, size_px);
        // Fail-closed: do not emit partially truncated glyph runs when atlas pin pressure omits glyphs.
        if layout.omitted_glyphs {
            return false;
        }
        let text_w = layout
            .quads
            .iter()
            .map(|q| (q.rect[0] + q.rect[2]) - base_origin_x)
            .fold(0.0_f32, f32::max);
        let align_dx = match align {
            1 => (board_rect[2] - text_w) * 0.5 - 6.0,
            2 => (board_rect[2] - text_w - 12.0).max(-6.0),
            _ => 0.0,
        };
        let flags_or = slot.flags_or();
        let mut emitted = false;
        for q in layout.quads {
            if out.len() >= MAX_PRIMS_PER_CANVAS {
                break;
            }
            let mut rect = q.rect;
            rect[0] += align_dx;
            out.push(GpuUiPrim {
                rect,
                clip_rect: board_clip,
                payload: msdf_glyph_payload(q.uv),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::MsdfGlyph, q.flags | flags_or),
                color_rgba,
                border_rgba: 0,
                binding_id: 0,
            });
            emitted = true;
        }
        emitted
    } else {
        false
    }
}

/// Convert canvas-space rect (top-left origin, Y-down) to board-space rect (bottom-left, Y-up).
#[inline]
fn canvas_to_board_rect(r: UiRectPx, canvas_h: f32) -> [f32; 4] {
    [r.x, canvas_h - (r.y + r.h), r.w, r.h]
}

/// Convert canvas-space clip rect to board-space `[min_x, min_y, max_x, max_y]`.
#[inline]
fn canvas_to_board_clip(c: UiRectPx, canvas_h: f32) -> [f32; 4] {
    [c.x, canvas_h - (c.y + c.h), c.x + c.w, canvas_h - c.y]
}

/// Pack `[r, g, b, a]` in `0.0..=1.0` into premultiplied-ready RGBA8 `u32`.
#[inline]
fn pack_rgba_f32(c: [f32; 4]) -> u32 {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    pack_rgba8(to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(c[3]))
}

fn read_f32_range(
    store: &SceneStore,
    cid: ComponentId,
    field_id: u32,
    min: f32,
    max: f32,
    default: f32,
) -> f32 {
    match store.component_property(cid, field_id) {
        Some(PropValue::F32(v)) if v.is_finite() && (*v >= min && *v <= max) => *v,
        _ => default,
    }
}

fn read_rgba(store: &SceneStore, cid: ComponentId, field_id: u32, default: [f32; 4]) -> [f32; 4] {
    match store.component_property(cid, field_id) {
        Some(PropValue::F32x4(c)) if c.iter().all(|v| v.is_finite()) => *c,
        _ => default,
    }
}

/// Resolve world transform (rotation + translation) and `(scale_x, scale_y)` for a `UiCanvas`
/// entity from `DisplayFrame`. Returns `None` when no valid pose is available (fail-closed).
fn entity_world_pose(
    display: Option<&DisplayFrame>,
    entity_id: EntityId,
) -> Option<(Mat4, f32, f32)> {
    let Some(d) = display else {
        #[cfg(test)]
        return Some((Mat4::IDENTITY, 1.0, 1.0));
        #[cfg(not(test))]
        return None;
    };
    let row = d.pose_for_entity(entity_id)?;
    let pos = Vec3::from(row.pos);
    if !pos.is_finite() {
        return None;
    }
    let rot = Quat::from_xyzw(row.rot[0], row.rot[1], row.rot[2], row.rot[3]);
    let rot = if rot.length_squared() > 1e-8 && rot.is_finite() {
        rot.normalize()
    } else {
        Quat::IDENTITY
    };
    let sx = if row.scale[0].is_finite() {
        row.scale[0].abs().clamp(1e-3, 100.0)
    } else {
        1.0
    };
    let sy = if row.scale[1].is_finite() {
        row.scale[1].abs().clamp(1e-3, 100.0)
    } else {
        1.0
    };
    Some((Mat4::from_rotation_translation(rot, pos), sx, sy))
}
