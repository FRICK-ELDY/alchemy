//! Per-canvas Layout vs Visual dirty signature hashing (FNV-1a 64-bit, zero allocation).
//!
//! Guarantees:
//! - Separates layout-affecting fields (`RectTransform`, `VerticalLayout`/`HorizontalLayout`,
//!   `ArcLayout`, `OutlinedArc` geometry, `LayoutElement`, `Mask`, tree structure, canvas resolution)
//!   from visual-only fields (`Image` colors/borders, `OutlinedArc` fill/border colors/width,
//!   `Text` content/color/size/align, `Button` pulse/colors, canvas bg).
//! - Traverses the exact same ascending `EntityId` DFS order, root accounting, and ceilings
//!   ([`MAX_NODES_PER_CANVAS`], [`MAX_UI_TREE_DEPTH`]) as `layout::solver`, reusing
//!   [`LayoutScratch`] (`visited` + `child_pool`) for zero per-frame heap allocation.
//!
//! Non-guarantees:
//! - Cryptographic collision resistance (intended solely for intra-session dirty gating).

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

use super::layout::{
    first_enabled_component, is_node_active, read_modal_overlay_spec_by_cid, LayoutScratch,
    MAX_NODES_PER_CANVAS, MAX_UI_TREE_DEPTH,
};
use super::text_field::TextFieldEditState;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy)]
struct Fnv64(u64);

impl Fnv64 {
    #[inline]
    fn new() -> Self {
        Self(FNV_OFFSET)
    }

    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn write_opt_cid(&mut self, cid: Option<ComponentId>) {
        match cid {
            Some(id) => {
                self.write_u32(1);
                self.write_u64(id);
            }
            None => self.write_u32(0),
        }
    }

    #[inline]
    fn write_prop(&mut self, prop: Option<&PropValue>) {
        match prop {
            None => self.write_u32(0),
            Some(PropValue::Bool(b)) => {
                self.write_u32(1);
                self.write_u32(u32::from(*b));
            }
            Some(PropValue::U32(v)) => {
                self.write_u32(2);
                self.write_u32(*v);
            }
            Some(PropValue::F32(v)) => {
                self.write_u32(3);
                self.write_u32(v.to_bits());
            }
            Some(PropValue::F32x3(v)) => {
                self.write_u32(4);
                for x in v {
                    self.write_u32(x.to_bits());
                }
            }
            Some(PropValue::F32x4(v)) => {
                self.write_u32(5);
                for x in v {
                    self.write_u32(x.to_bits());
                }
            }
            Some(PropValue::Bytes(b)) => {
                self.write_u32(6);
                self.write_u64(b.len() as u64);
                self.write_bytes(b);
            }
            Some(PropValue::ComponentRef(id)) => {
                self.write_u32(7);
                self.write_u64(*id);
            }
            Some(PropValue::Blake3(hash)) => {
                self.write_u32(8);
                self.write_bytes(hash);
            }
            Some(PropValue::EntityRef(eid)) => {
                self.write_u32(9);
                self.write_u32(*eid);
            }
        }
    }
}

/// Separate Layout and Visual signatures for one `Canvas` subtree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CanvasSignatures {
    pub layout_sig: u64,
    pub visual_sig: u64,
}

/// Compute `(layout_sig, visual_sig)` for `canvas_entity` using reusable `scratch`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_canvas_signatures(
    store: &SceneStore,
    canvas_entity: EntityId,
    canvas_cid: ComponentId,
    res_x: f32,
    res_y: f32,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
    slider_preview: Option<(ComponentId, f32)>,
    text_field_state: Option<&TextFieldEditState>,
    scratch: &mut LayoutScratch,
) -> CanvasSignatures {
    scratch.clear_for_canvas();

    let mut lhash = Fnv64::new();
    let mut vhash = Fnv64::new();

    // Canvas root properties.
    lhash.write_u32(canvas_entity);
    lhash.write_u64(canvas_cid);
    lhash.write_u32(res_x.to_bits());
    lhash.write_u32(res_y.to_bits());

    vhash.write_u32(canvas_entity);
    vhash.write_u64(canvas_cid);
    vhash.write_prop(store.component_property(canvas_cid, edit_field_id::UI_CANVAS_BG_COLOR));
    vhash.write_prop(store.component_property(canvas_cid, edit_field_id::UI_CANVAS_INTERACTABLE));

    if !is_node_active(store, canvas_entity) || !scratch.mark_visited(canvas_entity) {
        return CanvasSignatures {
            layout_sig: lhash.0,
            visual_sig: vhash.0,
        };
    }

    let mut emitted_nodes = 0usize;
    visit_signature_node(
        store,
        canvas_entity,
        0,
        true,
        scroll_offsets,
        slider_preview,
        text_field_state,
        scratch,
        &mut emitted_nodes,
        &mut lhash,
        &mut vhash,
    );

    CanvasSignatures {
        layout_sig: lhash.0,
        visual_sig: vhash.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn visit_signature_node(
    store: &SceneStore,
    entity_id: EntityId,
    depth: usize,
    is_canvas_root: bool,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
    slider_preview: Option<(ComponentId, f32)>,
    text_field_state: Option<&TextFieldEditState>,
    scratch: &mut LayoutScratch,
    emitted_nodes: &mut usize,
    lhash: &mut Fnv64,
    vhash: &mut Fnv64,
) {
    if *emitted_nodes >= MAX_NODES_PER_CANVAS {
        return;
    }

    let modal_overlay_cid = first_enabled_component(store, entity_id, ComponentKind::ModalOverlay);
    if let Some(mcid) = modal_overlay_cid {
        let mspec = read_modal_overlay_spec_by_cid(store, mcid);
        if !mspec.active {
            lhash.write_u32(entity_id);
            lhash.write_u32(0);
            return;
        }
    }

    let image_cid = first_enabled_component(store, entity_id, ComponentKind::Image);
    let outlined_arc_cid = first_enabled_component(store, entity_id, ComponentKind::OutlinedArc);
    let text_cid = first_enabled_component(store, entity_id, ComponentKind::Text);
    let button_cid = first_enabled_component(store, entity_id, ComponentKind::Button);
    let checkbox_cid = first_enabled_component(store, entity_id, ComponentKind::Checkbox);
    let slider_cid = first_enabled_component(store, entity_id, ComponentKind::Slider);
    let scroll_rect_cid = first_enabled_component(store, entity_id, ComponentKind::ScrollRect);
    let interaction_block_cid =
        first_enabled_component(store, entity_id, ComponentKind::InteractionBlock);
    let text_field_cid = first_enabled_component(store, entity_id, ComponentKind::TextField);
    let rect_cid = first_enabled_component(store, entity_id, ComponentKind::RectTransform);
    let vlayout_cid = first_enabled_component(store, entity_id, ComponentKind::VerticalLayout);
    let hlayout_cid = first_enabled_component(store, entity_id, ComponentKind::HorizontalLayout);
    let arc_layout_cid = first_enabled_component(store, entity_id, ComponentKind::ArcLayout);
    let grid_layout_cid = first_enabled_component(store, entity_id, ComponentKind::GridLayout);
    let fitter_cid = first_enabled_component(store, entity_id, ComponentKind::ContentSizeFitter);
    let elem_cid = first_enabled_component(store, entity_id, ComponentKind::LayoutElement);
    let mask_cid = first_enabled_component(store, entity_id, ComponentKind::Mask);

    // Match `layout::solver::visit_node` emitted node accounting exactly.
    let has_emitted_component = image_cid.is_some()
        || outlined_arc_cid.is_some()
        || text_cid.is_some()
        || button_cid.is_some()
        || checkbox_cid.is_some()
        || slider_cid.is_some()
        || scroll_rect_cid.is_some()
        || interaction_block_cid.is_some()
        || text_field_cid.is_some()
        || modal_overlay_cid.is_some();
    if !is_canvas_root || has_emitted_component {
        *emitted_nodes += 1;
    }

    // Layout signature: tree structure + layout/scroll components + presence of emitted components.
    lhash.write_u32(entity_id);
    lhash.write_u32(depth as u32);
    lhash.write_opt_cid(image_cid);
    lhash.write_opt_cid(outlined_arc_cid);
    lhash.write_opt_cid(text_cid);
    lhash.write_opt_cid(button_cid);
    lhash.write_opt_cid(checkbox_cid);
    lhash.write_opt_cid(slider_cid);
    lhash.write_opt_cid(scroll_rect_cid);
    lhash.write_opt_cid(interaction_block_cid);
    lhash.write_opt_cid(text_field_cid);
    lhash.write_opt_cid(modal_overlay_cid);
    lhash.write_opt_cid(rect_cid);
    lhash.write_opt_cid(vlayout_cid);
    lhash.write_opt_cid(hlayout_cid);
    lhash.write_opt_cid(arc_layout_cid);
    lhash.write_opt_cid(grid_layout_cid);
    lhash.write_opt_cid(fitter_cid);
    lhash.write_opt_cid(elem_cid);
    lhash.write_opt_cid(mask_cid);

    if let Some(cid) = modal_overlay_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::MODAL_OVERLAY_ACTIVE));
        lhash.write_prop(store.component_property(cid, edit_field_id::MODAL_OVERLAY_Z_ORDER));
    }
    if let Some(cid) = grid_layout_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::GRID_LAYOUT_CELL_SIZE));
        lhash.write_prop(store.component_property(cid, edit_field_id::GRID_LAYOUT_PADDING));
        lhash.write_prop(store.component_property(cid, edit_field_id::GRID_LAYOUT_COLUMNS));
        lhash.write_prop(store.component_property(cid, edit_field_id::GRID_LAYOUT_ALIGN));
    }
    if let Some(cid) = fitter_cid {
        lhash.write_prop(
            store.component_property(cid, edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL),
        );
        lhash
            .write_prop(store.component_property(cid, edit_field_id::CONTENT_SIZE_FITTER_VERTICAL));
    }

    if let Some(cid) = outlined_arc_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_START_ANGLE));
        lhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_SWEEP_ANGLE));
        lhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_INNER_RADIUS));
        lhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_OUTER_RADIUS));
    }
    if let Some(cid) = arc_layout_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_START_ANGLE));
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_TOTAL_ARC));
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_SEPARATION));
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_INNER_RADIUS));
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_OUTER_RADIUS));
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_CLOCKWISE));
        lhash.write_prop(store.component_property(cid, edit_field_id::ARC_LAYOUT_LABEL_RADIUS));
    }

    if let Some(cid) = rect_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::UI_RECT_ANCHORS));
        lhash.write_prop(store.component_property(cid, edit_field_id::UI_RECT_OFFSETS));
    }
    if let Some(cid) = vlayout_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::VERTICAL_LAYOUT_SPACING));
        lhash.write_prop(store.component_property(cid, edit_field_id::VERTICAL_LAYOUT_PADDING));
        lhash.write_prop(store.component_property(cid, edit_field_id::VERTICAL_LAYOUT_ALIGN));
    }
    if let Some(cid) = hlayout_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::HORIZONTAL_LAYOUT_SPACING));
        lhash.write_prop(store.component_property(cid, edit_field_id::HORIZONTAL_LAYOUT_PADDING));
        lhash.write_prop(store.component_property(cid, edit_field_id::HORIZONTAL_LAYOUT_ALIGN));
    }
    if let Some(cid) = elem_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH));
        lhash.write_prop(store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT));
        lhash.write_prop(
            store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH),
        );
        lhash.write_prop(
            store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT),
        );
        lhash.write_prop(
            store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH),
        );
        lhash.write_prop(
            store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT),
        );
        lhash
            .write_prop(store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT));
    }
    if let Some(cid) = mask_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::MASK_SHOW_MASK_GRAPHIC));
    }
    if let Some(cid) = scroll_rect_cid {
        lhash.write_prop(store.component_property(cid, edit_field_id::SCROLL_RECT_HORIZONTAL));
        lhash.write_prop(store.component_property(cid, edit_field_id::SCROLL_RECT_VERTICAL));
        lhash.write_prop(store.component_property(cid, edit_field_id::SCROLL_RECT_CONTENT_WIDTH));
        lhash.write_prop(store.component_property(cid, edit_field_id::SCROLL_RECT_CONTENT_HEIGHT));
        lhash.write_prop(store.component_property(cid, edit_field_id::SCROLL_RECT_SENSITIVITY));
        let off = scroll_offsets.get(&cid).copied().unwrap_or([0.0, 0.0]);
        lhash.write_u32(off[0].to_bits());
        lhash.write_u32(off[1].to_bits());
    }

    // Visual signature: image, text, button, checkbox, slider (+ local preview), interaction_block.
    vhash.write_u32(entity_id);
    if let Some(cid) = image_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_IMAGE_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_IMAGE_BORDER_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_IMAGE_CORNER_RADIUS));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_IMAGE_BORDER_WIDTH));
    }
    if let Some(cid) = outlined_arc_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_FILL_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_BORDER_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::OUTLINED_ARC_BORDER_WIDTH));
    }
    if let Some(cid) = text_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_TEXT_CONTENT));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_TEXT_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_TEXT_SIZE));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_TEXT_ALIGN));
    }
    if let Some(cid) = button_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_BUTTON_PULSE));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_BUTTON_HOVER_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::UI_BUTTON_PRESS_COLOR));
    }
    if let Some(cid) = checkbox_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::CHECKBOX_CHECKED));
        vhash.write_prop(store.component_property(cid, edit_field_id::CHECKBOX_CHECK_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::CHECKBOX_HOVER_COLOR));
    }
    if let Some(cid) = slider_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_VALUE));
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_MIN));
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_MAX));
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_WHOLE_NUMBERS));
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_DIRECTION));
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_FILL_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::SLIDER_HANDLE_COLOR));
        if let Some((pcid, pval)) = slider_preview {
            if pcid == cid {
                vhash.write_u32(1);
                vhash.write_u32(pval.to_bits());
            }
        }
    }
    if let Some(cid) = interaction_block_cid {
        vhash.write_prop(
            store.component_property(cid, edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS),
        );
        vhash.write_prop(
            store.component_property(cid, edit_field_id::INTERACTION_BLOCK_CURSOR_KIND),
        );
    }
    if let Some(cid) = modal_overlay_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::MODAL_OVERLAY_DIM_COLOR));
        vhash.write_prop(
            store.component_property(cid, edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP),
        );
    }
    if let Some(cid) = text_field_cid {
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_TEXT));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_PLACEHOLDER));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_MAX_CHARS));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_IS_PASSWORD));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_READ_ONLY));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_TEXT_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_CARET_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_SELECTION_COLOR));
        vhash.write_prop(store.component_property(cid, edit_field_id::TEXT_FIELD_FONT_SIZE));
        if let Some(tf) = text_field_state {
            if tf.focused_component() == Some(cid) {
                vhash.write_u32(1);
                vhash.write_bytes(tf.text().as_bytes());
                vhash.write_bytes(tf.ime_preedit().as_bytes());
                vhash.write_u32(tf.caret() as u32);
                let (s0, s1) = tf.selection_range().unwrap_or((0, 0));
                vhash.write_u32(s0 as u32);
                vhash.write_u32(s1 as u32);
            }
        }
    }

    if depth >= MAX_UI_TREE_DEPTH || *emitted_nodes >= MAX_NODES_PER_CANVAS {
        return;
    }

    // Traverse direct active children in deterministic ascending EntityId order matching solver.
    let child_base = scratch.child_pool.len();
    for &child_id in store.children_of(Some(entity_id)) {
        if !scratch.is_visited(child_id)
            && is_node_active(store, child_id)
            && first_enabled_component(store, child_id, ComponentKind::Canvas).is_none()
        {
            scratch.child_pool.push(child_id);
        }
    }
    let child_end = scratch.child_pool.len();
    lhash.write_u32((child_end - child_base) as u32);

    for idx in child_base..child_end {
        if *emitted_nodes >= MAX_NODES_PER_CANVAS {
            break;
        }
        let child_id = scratch.child_pool[idx];
        if !scratch.mark_visited(child_id) {
            continue;
        }
        visit_signature_node(
            store,
            child_id,
            depth + 1,
            false,
            scroll_offsets,
            slider_preview,
            text_field_state,
            scratch,
            emitted_nodes,
            lhash,
            vhash,
        );
    }

    scratch.child_pool.truncate(child_base);
}
