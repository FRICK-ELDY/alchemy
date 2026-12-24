//! SoA layout output and pre-allocated reusable scratch buffers for zero-allocation UIX layout.
//!
//! Guarantees:
//! - [`LaidOutNodes`] stores per-node layout outputs in flat SoA vectors reused across frames.
//! - [`LayoutScratch`] eliminates per-frame `HashSet` / `Vec` allocations during DFS layout and
//!   dirty signature hashing.
//!
//! Non-guarantees:
//! - Unbounded node counts beyond [`MAX_NODES_PER_CANVAS`].

use alchemy_shared_sim::{ComponentId, EntityId};

use super::arc::ResolvedArcSector;

/// Maximum concurrent `Canvas` panels baked per frame (DoS ceiling).
pub const MAX_WORLD_UI_CANVASES: usize = 32;
/// Maximum descendant nodes visited per `Canvas` (DoS ceiling).
pub const MAX_NODES_PER_CANVAS: usize = 256;
/// Maximum UI hierarchy depth below a `Canvas` root (DoS ceiling).
pub const MAX_UI_TREE_DEPTH: usize = 16;

/// 2D rectangle in canvas virtual pixels (top-left origin, Y-down).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiRectPx {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl UiRectPx {
    /// True when point `(px, py)` lies inside this rectangle (inclusive bounds).
    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && px >= self.x
            && px <= self.x + self.w
            && py >= self.y
            && py <= self.y + self.h
    }
}

/// Stack axis for [`alchemy_shared_sim::ComponentKind::VerticalLayout`] / `HorizontalLayout`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutDirection {
    Vertical,
    Horizontal,
}

/// Cross-axis alignment for `VerticalLayout` / `HorizontalLayout`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutAlign {
    Start,
    Center,
    End,
    Stretch,
}

/// Orientation for [`alchemy_shared_sim::ComponentKind::Slider`] (s-868).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliderDirection {
    #[default]
    Horizontal,
    Vertical,
}

/// SoA storage of layout-resolved UI nodes for one `Canvas`.
///
/// Retained inside each cached canvas so Visual / Hover dirty updates can re-pack primitives
/// without re-running layout.
#[derive(Clone, Debug, Default)]
pub struct LaidOutNodes {
    pub entity_ids: Vec<EntityId>,
    pub rects: Vec<UiRectPx>,
    pub clips: Vec<UiRectPx>,
    pub image_cids: Vec<Option<ComponentId>>,
    pub outlined_arc_cids: Vec<Option<ComponentId>>,
    pub arc_sectors: Vec<Option<ResolvedArcSector>>,
    pub text_cids: Vec<Option<ComponentId>>,
    pub button_cids: Vec<Option<ComponentId>>,
    pub checkbox_cids: Vec<Option<ComponentId>>,
    pub slider_cids: Vec<Option<ComponentId>>,
    pub scroll_rect_cids: Vec<Option<ComponentId>>,
    /// Resolved `[content_w, content_h]` for `ScrollRect` nodes (`0.0 = auto` resolved from laid-out descendants).
    pub scroll_content_sizes: Vec<[f32; 2]>,
    pub interaction_block_cids: Vec<Option<ComponentId>>,
    /// `TextField` component ID attached to this node (s-1119).
    pub text_field_cids: Vec<Option<ComponentId>>,
    /// `ModalOverlay` component ID when this node is an active modal root (s-1119).
    pub modal_overlay_cids: Vec<Option<ComponentId>>,
    /// Active modal Z-order inherited by a `ModalOverlay` root and all its descendants (`None` = normal layer · s-1119).
    pub modal_z_orders: Vec<Option<u32>>,
    /// Nearest enclosing `ScrollRect` component ID (including self) for wheel routing (s-868).
    pub enclosing_scroll_cids: Vec<Option<ComponentId>>,
    /// True when the node has an enabled `Mask` with `ShowMaskGraphic = false`.
    pub suppress_image: Vec<bool>,
}

impl LaidOutNodes {
    /// Create empty SoA buffers with pre-reserved capacity.
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entity_ids: Vec::with_capacity(cap),
            rects: Vec::with_capacity(cap),
            clips: Vec::with_capacity(cap),
            image_cids: Vec::with_capacity(cap),
            outlined_arc_cids: Vec::with_capacity(cap),
            arc_sectors: Vec::with_capacity(cap),
            text_cids: Vec::with_capacity(cap),
            button_cids: Vec::with_capacity(cap),
            checkbox_cids: Vec::with_capacity(cap),
            slider_cids: Vec::with_capacity(cap),
            scroll_rect_cids: Vec::with_capacity(cap),
            scroll_content_sizes: Vec::with_capacity(cap),
            interaction_block_cids: Vec::with_capacity(cap),
            text_field_cids: Vec::with_capacity(cap),
            modal_overlay_cids: Vec::with_capacity(cap),
            modal_z_orders: Vec::with_capacity(cap),
            enclosing_scroll_cids: Vec::with_capacity(cap),
            suppress_image: Vec::with_capacity(cap),
        }
    }

    /// Clear all columns while preserving heap allocations.
    #[inline]
    pub fn clear(&mut self) {
        self.entity_ids.clear();
        self.rects.clear();
        self.clips.clear();
        self.image_cids.clear();
        self.outlined_arc_cids.clear();
        self.arc_sectors.clear();
        self.text_cids.clear();
        self.button_cids.clear();
        self.checkbox_cids.clear();
        self.slider_cids.clear();
        self.scroll_rect_cids.clear();
        self.scroll_content_sizes.clear();
        self.interaction_block_cids.clear();
        self.text_field_cids.clear();
        self.modal_overlay_cids.clear();
        self.modal_z_orders.clear();
        self.enclosing_scroll_cids.clear();
        self.suppress_image.clear();
    }

    /// Number of laid-out nodes.
    #[inline]
    pub fn len(&self) -> usize {
        self.entity_ids.len()
    }

    /// Push one laid-out node across all SoA columns.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(super) fn push(
        &mut self,
        entity_id: EntityId,
        rect: UiRectPx,
        clip: UiRectPx,
        image_cid: Option<ComponentId>,
        outlined_arc_cid: Option<ComponentId>,
        arc_sector: Option<ResolvedArcSector>,
        text_cid: Option<ComponentId>,
        button_cid: Option<ComponentId>,
        checkbox_cid: Option<ComponentId>,
        slider_cid: Option<ComponentId>,
        scroll_rect_cid: Option<ComponentId>,
        interaction_block_cid: Option<ComponentId>,
        text_field_cid: Option<ComponentId>,
        modal_overlay_cid: Option<ComponentId>,
        modal_z_order: Option<u32>,
        enclosing_scroll_cid: Option<ComponentId>,
        suppress_image: bool,
    ) {
        self.entity_ids.push(entity_id);
        self.rects.push(rect);
        self.clips.push(clip);
        self.image_cids.push(image_cid);
        self.outlined_arc_cids.push(outlined_arc_cid);
        self.arc_sectors.push(arc_sector);
        self.text_cids.push(text_cid);
        self.button_cids.push(button_cid);
        self.checkbox_cids.push(checkbox_cid);
        self.slider_cids.push(slider_cid);
        self.scroll_rect_cids.push(scroll_rect_cid);
        self.scroll_content_sizes.push([0.0, 0.0]);
        self.interaction_block_cids.push(interaction_block_cid);
        self.text_field_cids.push(text_field_cid);
        self.modal_overlay_cids.push(modal_overlay_cid);
        self.modal_z_orders.push(modal_z_order);
        self.enclosing_scroll_cids.push(enclosing_scroll_cid);
        self.suppress_image.push(suppress_image);
    }
}

/// Pass-1 measured constraints for one stack-participating child.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ChildAxisMeasure {
    pub entity_id: EntityId,
    pub main_min: f32,
    pub main_pref: f32,
    pub main_flex: f32,
    pub cross_min: f32,
    pub cross_pref: f32,
    pub cross_flex: f32,
    pub has_cross_constraint: bool,
}

/// Reusable pre-allocated scratch buffers shared across canvases inside `UixEngine`.
#[derive(Debug)]
pub struct LayoutScratch {
    /// Visited entities in current DFS (linear scan over `<= 257` u32s fits in L1 cache).
    pub(crate) visited: Vec<EntityId>,
    /// Flat stack-frame pool for active child lists during recursive DFS.
    pub(crate) child_pool: Vec<EntityId>,
    /// Flat stack-frame pool for `IgnoreLayout` children inside layout containers.
    pub(super) ignored_pool: Vec<EntityId>,
    /// Flat stack-frame pool for participating children inside `ArcLayout` containers.
    pub(super) arc_child_pool: Vec<EntityId>,
    /// Flat stack-frame pool for participating children inside `GridLayout` containers (s-1119).
    pub(super) grid_child_pool: Vec<EntityId>,
    /// Flat stack-frame pool for Pass-1 child axis measurements.
    pub(super) measure_pool: Vec<ChildAxisMeasure>,
    /// Flat stack-frame pool for Pass-2 resolved main-axis sizes.
    pub(super) size_pool: Vec<f32>,
}

impl Default for LayoutScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl LayoutScratch {
    /// Create pre-allocated scratch buffers sized to `MAX_NODES_PER_CANVAS`.
    pub fn new() -> Self {
        Self {
            visited: Vec::with_capacity(MAX_NODES_PER_CANVAS + 1),
            child_pool: Vec::with_capacity(MAX_NODES_PER_CANVAS),
            ignored_pool: Vec::with_capacity(32),
            arc_child_pool: Vec::with_capacity(32),
            grid_child_pool: Vec::with_capacity(64),
            measure_pool: Vec::with_capacity(MAX_NODES_PER_CANVAS),
            size_pool: Vec::with_capacity(MAX_NODES_PER_CANVAS),
        }
    }

    /// Clear all scratch buffers while retaining capacity.
    #[inline]
    pub(crate) fn clear_for_canvas(&mut self) {
        self.visited.clear();
        self.child_pool.clear();
        self.ignored_pool.clear();
        self.arc_child_pool.clear();
        self.grid_child_pool.clear();
        self.measure_pool.clear();
        self.size_pool.clear();
    }

    /// Insert `entity_id` into visited set; returns `false` if already visited or ceiling reached.
    ///
    /// Allows `MAX_NODES_PER_CANVAS + 1` entries so an unemitted `Canvas` root does not reduce
    /// the descendant node ceiling below `MAX_NODES_PER_CANVAS`.
    #[inline]
    pub(crate) fn mark_visited(&mut self, entity_id: EntityId) -> bool {
        if self.visited.len() > MAX_NODES_PER_CANVAS || self.visited.contains(&entity_id) {
            return false;
        }
        self.visited.push(entity_id);
        true
    }

    /// True if `entity_id` was already visited in the current traversal.
    #[inline]
    pub(crate) fn is_visited(&self, entity_id: EntityId) -> bool {
        self.visited.contains(&entity_id)
    }
}
