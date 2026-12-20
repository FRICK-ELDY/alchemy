//! 依存グラフの描画と操作（パン・ズーム・クリック・ダブルクリック・ホバー強調・凡例）。
//!
//! 保証: ワールド座標と画面座標の変換は `Camera` に閉じる。
//! 保証: 選択中（またはホバー中）のノードを基準に、依存先（青）と依存元（橙）を色分け強調する。
//! 非保証: 大規模グラフの描画最適化は可視範囲との交差判定のみ。

use super::legend::draw_legend;
use super::marks::Marks;
use crate::model::{Lang, UnitKind};
use crate::view::{NODE_H, NODE_W, NodeKind, Point, ViewGraph, ViewNode};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};

const ZOOM_MIN: f32 = 0.08;
const ZOOM_MAX: f32 = 3.0;
const LABEL_MIN_ZOOM: f32 = 0.30;
const BEZIER_STEPS: usize = 16;
const BEZIER_HANDLE: f32 = 56.0;

/// 依存先（このノードが使う → 右へ出る矢印）の色。
pub const OUTGOING_COLOR: Color32 = Color32::from_rgb(79, 195, 247);
/// 依存元（このノードを使う ← 左から入る矢印）の色。
pub const INCOMING_COLOR: Color32 = Color32::from_rgb(255, 183, 77);
const CHANGED_COLOR: Color32 = Color32::from_rgb(255, 150, 40);
const ADDED_COLOR: Color32 = Color32::from_rgb(90, 220, 120);
const OVERSIZED_COLOR: Color32 = Color32::from_rgb(255, 95, 95);
const CYCLE_COLOR: Color32 = Color32::from_rgb(225, 100, 240);

const CARD_BG: Color32 = Color32::from_rgb(34, 38, 46);
const CARD_BG_EXT: Color32 = Color32::from_rgb(44, 46, 52);

/// 表示の拡大率とずれ。
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub pan: Vec2,
    pub zoom: f32,
    pub fit_pending: bool,
    pub focus_node: Option<usize>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan: Vec2::ZERO,
            zoom: 1.0,
            fit_pending: true,
            focus_node: None,
        }
    }
}

impl Camera {
    /// 全ノードのバウンディングボックスが画面中央に収まるよう調整する。
    fn fit(&mut self, min: Point, max: Point, avail: Vec2) {
        if avail.x < 10.0 || avail.y < 10.0 {
            return;
        }
        let w = (max.x - min.x).max(1.0);
        let h = (max.y - min.y).max(1.0);
        self.zoom = (avail.x / w).min(avail.y / h).clamp(ZOOM_MIN, 1.05);
        let world_center = Vec2::new((min.x + max.x) * 0.5, (min.y + max.y) * 0.5);
        self.pan = avail * 0.5 - world_center * self.zoom;
    }

    /// 指定ノードを画面中央へ移動する。
    fn center_on(&mut self, pos: Point, avail: Vec2) {
        self.zoom = self.zoom.max(0.75);
        let world_center = Vec2::new(pos.x + NODE_W * 0.5, pos.y + NODE_H * 0.5);
        self.pan = avail * 0.5 - world_center * self.zoom;
    }

    /// `local`（描画領域の左上基準）の点を固定したままズームする。
    fn zoom_at(&mut self, local: Vec2, factor: f32) {
        let world = (local - self.pan) / self.zoom;
        let next = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        self.pan = local - world * next;
        self.zoom = next;
    }
}

/// 1 フレームの操作結果。
#[derive(Debug, Default)]
pub struct Output {
    pub clicked: Option<usize>,
    pub double_clicked: Option<usize>,
    pub background_clicked: bool,
}

/// グラフを描画し、操作結果を返す。
pub fn show(
    ui: &mut egui::Ui,
    graph: &ViewGraph,
    marks: &[Marks],
    selected: Option<usize>,
    camera: &mut Camera,
) -> Output {
    let avail = ui.available_size();
    let (response, painter) = ui.allocate_painter(avail, Sense::click_and_drag());
    let origin = response.rect.min;

    // 背景を少し落ち着いたダークトーンに塗る。
    painter.rect_filled(response.rect, 0.0, Color32::from_rgb(20, 23, 28));

    if let Some(idx) = camera.focus_node.take()
        && let Some(&pos) = graph.positions.get(idx)
    {
        camera.center_on(pos, avail);
        camera.fit_pending = false;
    } else if camera.fit_pending && avail.x > 50.0 && avail.y > 50.0 {
        camera.fit(graph.bounds_min, graph.bounds_max, avail);
        camera.fit_pending = false;
    }

    if response.dragged() {
        camera.pan += response.drag_delta();
    }
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0
            && let Some(pointer) = response.hover_pos()
        {
            camera.zoom_at(pointer - origin, (scroll * 0.0025).exp());
        }
    }

    let (pan, zoom) = (camera.pan, camera.zoom);
    let rect_of = |i: usize| -> Rect {
        let p = graph.positions[i];
        Rect::from_min_size(
            origin + pan + Vec2::new(p.x, p.y) * zoom,
            Vec2::new(NODE_W, NODE_H) * zoom,
        )
    };
    let hit = |pos: Pos2| {
        (0..graph.nodes.len())
            .rev()
            .find(|&i| rect_of(i).contains(pos))
    };

    let hovered = response.hover_pos().and_then(hit);
    let active = selected.or(hovered);
    let (is_out, is_in) = relation_flags(graph, active);
    let clip = ui.clip_rect();

    draw_edges(&painter, graph, &rect_of, active, zoom, clip);

    for (i, node) in graph.nodes.iter().enumerate() {
        let rect = rect_of(i);
        if !rect.intersects(clip) {
            continue;
        }
        let is_selected = selected == Some(i);
        let is_active = active == Some(i);
        let dimmed = active.is_some() && !is_active && !is_out[i] && !is_in[i];
        let mark = marks.get(i).copied().unwrap_or_default();
        draw_node(
            &painter,
            rect,
            node,
            mark,
            is_selected,
            is_active,
            dimmed,
            zoom,
        );
    }

    // ホバー中のノードにツールチップを表示。
    if let Some(h) = hovered {
        let node = &graph.nodes[h];
        let out_n = graph.out_degree.get(h).copied().unwrap_or(0);
        let in_n = graph.in_degree.get(h).copied().unwrap_or(0);
        let tip = format!(
            "{}\n{}\n依存先: {} / 依存元: {}",
            node.title, node.subtitle, out_n, in_n
        );
        response.clone().on_hover_text(tip);
    }

    draw_legend(&painter, response.rect);

    let mut out = Output::default();
    if let Some(pos) = response.interact_pointer_pos() {
        if response.double_clicked() {
            out.double_clicked = hit(pos);
        } else if response.clicked() {
            out.clicked = hit(pos);
            out.background_clicked = out.clicked.is_none();
        }
    }
    out
}

/// `active` ノードから出る先（依存先）と入る元（依存元）のフラグ。
fn relation_flags(graph: &ViewGraph, active: Option<usize>) -> (Vec<bool>, Vec<bool>) {
    let n = graph.nodes.len();
    let mut is_out = vec![false; n];
    let mut is_in = vec![false; n];
    if let Some(s) = active {
        for &(a, b) in &graph.edges {
            if a == s {
                is_out[b] = true;
            }
            if b == s {
                is_in[a] = true;
            }
        }
    }
    (is_out, is_in)
}

fn draw_edges(
    painter: &egui::Painter,
    graph: &ViewGraph,
    rect_of: &impl Fn(usize) -> Rect,
    active: Option<usize>,
    zoom: f32,
    clip: Rect,
) {
    // 非強調エッジを先に描き、強調エッジを上に重ねる。
    let mut hot_edges: Vec<(usize, usize, Color32)> = Vec::new();
    for &(a, b) in &graph.edges {
        if let Some(s) = active {
            if a == s {
                hot_edges.push((a, b, OUTGOING_COLOR));
                continue;
            }
            if b == s {
                hot_edges.push((a, b, INCOMING_COLOR));
                continue;
            }
        }
        let ra = rect_of(a);
        let rb = rect_of(b);
        if !ra.union(rb).intersects(clip) {
            continue;
        }
        let color = if active.is_some() {
            Color32::from_rgba_unmultiplied(110, 120, 140, 35)
        } else {
            Color32::from_rgba_unmultiplied(140, 155, 175, 95)
        };
        draw_single_edge(painter, ra, rb, Stroke::new(1.1, color), zoom, false);
    }

    for (a, b, color) in hot_edges {
        let ra = rect_of(a);
        let rb = rect_of(b);
        if !ra.union(rb).intersects(clip) {
            continue;
        }
        draw_single_edge(painter, ra, rb, Stroke::new(2.2, color), zoom, true);
    }
}

fn draw_single_edge(
    painter: &egui::Painter,
    ra: Rect,
    rb: Rect,
    stroke: Stroke,
    zoom: f32,
    arrow: bool,
) {
    let start = Pos2::new(ra.right(), ra.center().y);
    let end = Pos2::new(rb.left(), rb.center().y);
    let points = bezier(start, end, BEZIER_HANDLE * zoom);
    if arrow {
        draw_arrow_head(painter, &points, stroke);
    }
    painter.add(Shape::line(points, stroke));
}

fn bezier(p0: Pos2, p3: Pos2, handle: f32) -> Vec<Pos2> {
    let p1 = p0 + Vec2::new(handle, 0.0);
    let p2 = p3 - Vec2::new(handle, 0.0);
    (0..=BEZIER_STEPS)
        .map(|k| {
            let t = k as f32 / BEZIER_STEPS as f32;
            let u = 1.0 - t;
            let v = p0.to_vec2() * (u * u * u)
                + p1.to_vec2() * (3.0 * u * u * t)
                + p2.to_vec2() * (3.0 * u * t * t)
                + p3.to_vec2() * (t * t * t);
            v.to_pos2()
        })
        .collect()
}

fn draw_arrow_head(painter: &egui::Painter, points: &[Pos2], stroke: Stroke) {
    let (Some(&end), Some(&before)) = (points.last(), points.iter().rev().nth(1)) else {
        return;
    };
    let dir = (end - before).normalized();
    if dir == Vec2::ZERO {
        return;
    }
    let back = end - dir * 10.0;
    let side = Vec2::new(-dir.y, dir.x) * 5.0;
    painter.line_segment([end, back + side], stroke);
    painter.line_segment([end, back - side], stroke);
}

#[expect(
    clippy::too_many_arguments,
    reason = "描画状態フラグをそのまま渡す方が呼び出し側で明確なため"
)]
fn draw_node(
    painter: &egui::Painter,
    rect: Rect,
    node: &ViewNode,
    mark: Marks,
    is_selected: bool,
    is_active: bool,
    dimmed: bool,
    zoom: f32,
) {
    let mut bg = if node.external { CARD_BG_EXT } else { CARD_BG };
    let mut stripe = accent_color(node.kind, node.external);
    if dimmed {
        bg = bg.gamma_multiply(0.45);
        stripe = stripe.gamma_multiply(0.35);
    }
    let radius = CornerRadius::same(6);
    painter.rect_filled(rect, radius, bg);

    // 左端の種別カラーバー。
    let stripe_w = (6.0 * zoom).clamp(2.0, 8.0);
    let stripe_rect = Rect::from_min_max(rect.min, Pos2::new(rect.min.x + stripe_w, rect.max.y));
    painter.rect_filled(stripe_rect, CornerRadius::same(3), stripe);

    let (width, color) = ring(is_selected, is_active, mark);
    painter.rect_stroke(rect, radius, Stroke::new(width, color), StrokeKind::Inside);

    if zoom < LABEL_MIN_ZOOM {
        return;
    }
    let title_color = if dimmed {
        Color32::from_gray(115)
    } else {
        Color32::from_gray(242)
    };
    let sub_color = if dimmed {
        Color32::from_gray(85)
    } else {
        Color32::from_gray(165)
    };
    let pad_x = stripe_w + 8.0 * zoom;
    let pad_y = 7.0 * zoom;
    let title_size = (13.0 * zoom).clamp(7.0, 20.0);

    painter.text(
        rect.left_top() + Vec2::new(pad_x, pad_y),
        Align2::LEFT_TOP,
        truncate(&node.title, 26),
        FontId::proportional(title_size),
        title_color,
    );
    painter.text(
        rect.left_top() + Vec2::new(pad_x, rect.height() * 0.56),
        Align2::LEFT_TOP,
        truncate(&node.subtitle, 34),
        FontId::proportional(title_size * 0.78),
        sub_color,
    );

    // 右上バッジ（優先度の高いものを 1 つ表示）。
    let badge = if mark.cycle {
        Some(("循環", CYCLE_COLOR))
    } else if mark.oversized {
        Some(("500+", OVERSIZED_COLOR))
    } else if mark.changed {
        Some(("git", CHANGED_COLOR))
    } else if mark.added {
        Some(("NEW", ADDED_COLOR))
    } else {
        None
    };
    if let Some((text, color)) = badge {
        painter.text(
            rect.right_top() + Vec2::new(-6.0 * zoom, pad_y),
            Align2::RIGHT_TOP,
            text,
            FontId::proportional(title_size * 0.75),
            if dimmed {
                color.gamma_multiply(0.4)
            } else {
                color
            },
        );
    }
}

fn ring(is_selected: bool, is_active: bool, mark: Marks) -> (f32, Color32) {
    if is_selected {
        (2.5, Color32::WHITE)
    } else if is_active {
        (2.0, Color32::from_gray(210))
    } else if mark.search_hit {
        (2.2, Color32::YELLOW)
    } else if mark.cycle {
        (2.0, CYCLE_COLOR)
    } else if mark.changed {
        (2.0, CHANGED_COLOR)
    } else if mark.added {
        (2.0, ADDED_COLOR)
    } else {
        (1.0, Color32::from_gray(62))
    }
}

pub(super) fn accent_color(kind: NodeKind, external: bool) -> Color32 {
    if external {
        return Color32::from_rgb(130, 136, 150);
    }
    match kind {
        NodeKind::Unit(UnitKind::Crate) => Color32::from_rgb(76, 148, 230),
        NodeKind::Unit(UnitKind::MixApp) => Color32::from_rgb(72, 186, 136),
        NodeKind::File(Lang::Rust) => Color32::from_rgb(225, 128, 72),
        NodeKind::File(Lang::Elixir) => Color32::from_rgb(168, 110, 224),
        NodeKind::File(Lang::Proto) => Color32::from_rgb(64, 196, 196),
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}
