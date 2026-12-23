//! 2D panel layout, `AdaptedViewBuilder` painting, and hit-testing for `NodeBrowser` (s-1059).
//!
//! Guarantees:
//! - Renders domain tabs (`Formula` / `Shader`), breadcrumb trail, search bar, category rows,
//!   node cards with [`port_type_badge_color`] indicators, and an explicit empty state for
//!   unpopulated domains (`Shader` until s-1063) using the shared [`AdaptedViewBuilder`] pipeline.
//! - Returns deterministic [`NodeBrowserHitRegion`] rectangles aligned 1:1 with painted controls.
//!
//! Non-guarantees:
//! - 3D ray-plane intersection math (handled by the caller via `SpatialLens` / `Canvas` hit plane).

use alchemy_shared_sim::{NodeCatalogEntry, NodeDomain};

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

use super::state::{port_type_badge_color, NodeBrowserListing, NodeBrowserState};

/// Logical panel resolution in pixels (matches `NODE_BROWSER_DEFAULT_RES_X` / `RES_Y`).
pub const PANEL_W: f32 = 720.0;
pub const PANEL_H: f32 = 540.0;

const BG_COLOR: Color = Color::rgba(0.08, 0.10, 0.14, 0.94);
const HEADER_BG: Color = Color::rgba(0.12, 0.15, 0.21, 1.0);
const TAB_ACTIVE: Color = Color::rgba(0.22, 0.44, 0.78, 1.0);
const TAB_INACTIVE: Color = Color::rgba(0.16, 0.19, 0.26, 1.0);
const ROW_BG: Color = Color::rgba(0.13, 0.16, 0.22, 1.0);
const ROW_SELECTED: Color = Color::rgba(0.20, 0.36, 0.62, 1.0);
const CATEGORY_BG: Color = Color::rgba(0.15, 0.20, 0.28, 1.0);
const SEARCH_BG: Color = Color::rgba(0.10, 0.12, 0.17, 1.0);
const TEXT_PRIMARY: Color = Color::rgba(0.94, 0.96, 0.99, 1.0);
const TEXT_MUTED: Color = Color::rgba(0.68, 0.73, 0.82, 1.0);

fn color_from_rgba(rgba: [f32; 4]) -> Color {
    Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3])
}

/// Interactive action triggered by clicking a region inside the `NodeBrowser` panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeBrowserHitAction {
    /// Switch active catalog domain tab.
    SelectDomain(NodeDomain),
    /// Jump to breadcrumb depth (`0` = root).
    Breadcrumb(usize),
    /// Drill down into a child category.
    EnterCategory(&'static str),
    /// Select a catalog node card for `FluxTool` spatial spawning.
    SelectNode(&'static str),
    /// Clear the current search query.
    ClearSearch,
    /// Close the panel.
    Close,
}

/// One clickable rectangle emitted alongside [`AdaptedLayout`].
#[derive(Clone, Debug)]
pub struct NodeBrowserHitRegion {
    pub rect: Rect,
    pub action: NodeBrowserHitAction,
}

/// Resolve the topmost [`NodeBrowserHitAction`] containing `(px, py)` in panel pixel space.
#[must_use]
pub fn hit_test_node_browser(
    regions: &[NodeBrowserHitRegion],
    px: f32,
    py: f32,
) -> Option<&NodeBrowserHitAction> {
    if !px.is_finite() || !py.is_finite() {
        return None;
    }
    regions
        .iter()
        .rev()
        .find(|r| {
            px >= r.rect.x
                && px <= r.rect.x + r.rect.w
                && py >= r.rect.y
                && py <= r.rect.y + r.rect.h
        })
        .map(|r| &r.action)
}

/// Paint `state` into `out` via [`AdaptedViewBuilder`] and return matching clickable regions.
pub fn build_node_browser_view(
    state: &NodeBrowserState,
    out: &mut AdaptedLayout,
) -> Vec<NodeBrowserHitRegion> {
    let mut b = AdaptedViewBuilder::new(out);
    let mut hits = Vec::new();

    // Panel backdrop & header bar.
    b.push_rect(Rect::new(0.0, 0.0, PANEL_W, PANEL_H), BG_COLOR);
    b.push_rect(Rect::new(0.0, 0.0, PANEL_W, 44.0), HEADER_BG);
    b.push_label(
        Rect::new(14.0, 10.0, 200.0, 24.0),
        "Node Browser",
        TEXT_PRIMARY,
        1.1,
    );

    // Domain tabs: Formula / Shader.
    let domains = [NodeDomain::Formula, NodeDomain::Shader];
    for (idx, domain) in domains.iter().copied().enumerate() {
        let rect = Rect::new(220.0 + (idx as f32) * 116.0, 8.0, 108.0, 28.0);
        let bg = if state.domain() == domain {
            TAB_ACTIVE
        } else {
            TAB_INACTIVE
        };
        b.push_rect(rect, bg);
        b.push_label(rect, domain.as_str(), TEXT_PRIMARY, 0.95);
        hits.push(NodeBrowserHitRegion {
            rect,
            action: NodeBrowserHitAction::SelectDomain(domain),
        });
    }

    // Close button.
    let close_rect = Rect::new(PANEL_W - 38.0, 8.0, 28.0, 28.0);
    b.push_rect(close_rect, TAB_INACTIVE);
    b.push_label(close_rect, "X", TEXT_PRIMARY, 0.95);
    hits.push(NodeBrowserHitRegion {
        rect: close_rect,
        action: NodeBrowserHitAction::Close,
    });

    // Search bar row.
    let search_rect = Rect::new(14.0, 52.0, PANEL_W - 96.0, 30.0);
    b.push_rect(search_rect, SEARCH_BG);
    let search_text = if state.search_query().is_empty() {
        "Search nodes...".to_string()
    } else {
        format!("Search: {}", state.search_query())
    };
    let search_color = if state.search_query().is_empty() {
        TEXT_MUTED
    } else {
        TEXT_PRIMARY
    };
    b.push_label(
        Rect::new(
            search_rect.x + 8.0,
            search_rect.y + 4.0,
            search_rect.w - 16.0,
            22.0,
        ),
        search_text,
        search_color,
        0.9,
    );
    let clear_rect = Rect::new(PANEL_W - 74.0, 52.0, 60.0, 30.0);
    b.push_rect(clear_rect, TAB_INACTIVE);
    b.push_label(clear_rect, "Clear", TEXT_PRIMARY, 0.85);
    hits.push(NodeBrowserHitRegion {
        rect: clear_rect,
        action: NodeBrowserHitAction::ClearSearch,
    });

    // Breadcrumb row.
    let mut bx = 14.0;
    let by = 90.0;
    let root_rect = Rect::new(bx, by, 64.0, 24.0);
    b.push_rect(root_rect, CATEGORY_BG);
    b.push_label(root_rect, "Root", TEXT_PRIMARY, 0.85);
    hits.push(NodeBrowserHitRegion {
        rect: root_rect,
        action: NodeBrowserHitAction::Breadcrumb(0),
    });
    bx += 70.0;
    for (depth_idx, &seg) in state.category_path().iter().enumerate() {
        let seg_w = ((seg.chars().count() as f32) * 9.0 + 20.0).clamp(56.0, 160.0);
        if bx + seg_w > PANEL_W - 14.0 {
            break;
        }
        let seg_rect = Rect::new(bx, by, seg_w, 24.0);
        b.push_rect(seg_rect, CATEGORY_BG);
        b.push_label(seg_rect, seg, TEXT_PRIMARY, 0.85);
        hits.push(NodeBrowserHitRegion {
            rect: seg_rect,
            action: NodeBrowserHitAction::Breadcrumb(depth_idx + 1),
        });
        bx += seg_w + 6.0;
    }

    // Content list (categories + node cards, or empty state).
    let mut y = 124.0;
    let row_h = 34.0;
    let max_y = PANEL_H - 16.0;
    match state.visible_listing() {
        NodeBrowserListing::Browse {
            subcategories,
            entries,
        } => {
            if subcategories.is_empty() && entries.is_empty() {
                let empty_msg = match state.domain() {
                    NodeDomain::Shader => "No Shader nodes registered yet (s-1063)",
                    NodeDomain::Formula => "No nodes in this category",
                };
                b.push_label(
                    Rect::new(24.0, y + 20.0, PANEL_W - 48.0, 28.0),
                    empty_msg,
                    TEXT_MUTED,
                    0.95,
                );
            } else {
                for cat in subcategories {
                    if y + row_h > max_y {
                        break;
                    }
                    let rect = Rect::new(14.0, y, PANEL_W - 28.0, row_h - 4.0);
                    b.push_rect(rect, CATEGORY_BG);
                    b.push_label(
                        Rect::new(rect.x + 10.0, rect.y + 4.0, rect.w - 20.0, 22.0),
                        format!("[Category] {cat}"),
                        TEXT_PRIMARY,
                        0.92,
                    );
                    hits.push(NodeBrowserHitRegion {
                        rect,
                        action: NodeBrowserHitAction::EnterCategory(cat),
                    });
                    y += row_h;
                }
                for entry in entries {
                    if y + row_h > max_y {
                        break;
                    }
                    paint_node_card(&mut b, &mut hits, entry, state.selected_key(), y, row_h);
                    y += row_h;
                }
            }
        }
        NodeBrowserListing::Search { entries } => {
            if entries.is_empty() {
                b.push_label(
                    Rect::new(24.0, y + 20.0, PANEL_W - 48.0, 28.0),
                    "No matching nodes",
                    TEXT_MUTED,
                    0.95,
                );
            } else {
                for entry in entries {
                    if y + row_h > max_y {
                        break;
                    }
                    paint_node_card(&mut b, &mut hits, entry, state.selected_key(), y, row_h);
                    y += row_h;
                }
            }
        }
    }

    hits
}

fn paint_node_card(
    b: &mut AdaptedViewBuilder<'_>,
    hits: &mut Vec<NodeBrowserHitRegion>,
    entry: &'static NodeCatalogEntry,
    selected_key: Option<&'static str>,
    y: f32,
    row_h: f32,
) {
    let rect = Rect::new(14.0, y, PANEL_W - 28.0, row_h - 4.0);
    let bg = if selected_key == Some(entry.key) {
        ROW_SELECTED
    } else {
        ROW_BG
    };
    b.push_rect(rect, bg);
    b.push_label(
        Rect::new(rect.x + 10.0, rect.y + 4.0, 260.0, 22.0),
        entry.display_name,
        TEXT_PRIMARY,
        0.92,
    );

    // Port type color badges (inputs on left, outputs on right).
    let mut badge_x = rect.x + 280.0;
    for port in entry.inputs {
        if badge_x + 12.0 > rect.x + rect.w - 80.0 {
            break;
        }
        b.push_rect(
            Rect::new(badge_x, rect.y + 9.0, 10.0, 12.0),
            color_from_rgba(port_type_badge_color(port.value_type)),
        );
        badge_x += 14.0;
    }
    let mut out_x = rect.x + rect.w - 22.0;
    for port in entry.outputs.iter().rev() {
        if out_x < badge_x + 8.0 {
            break;
        }
        b.push_rect(
            Rect::new(out_x, rect.y + 9.0, 10.0, 12.0),
            color_from_rgba(port_type_badge_color(port.value_type)),
        );
        out_x -= 14.0;
    }

    hits.push(NodeBrowserHitRegion {
        rect,
        action: NodeBrowserHitAction::SelectNode(entry.key),
    });
}
