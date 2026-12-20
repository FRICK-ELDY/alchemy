//! 表示単位ごとのグラフ（ユニット俯瞰 / 1 ユニット内のファイル）を組み立てる。
//!
//! 保証: ノードの並びと配置は `Snapshot`・`View`・`ViewFilter` だけで決まる（決定的）。
//! 保証: ファイル表示では、表示中ユニット内のファイルと、そこに接続する他ユニットのファイル（外部ノード）だけを含む。
//! 非保証: 外部ノードは 1 ホップ分のみ。推移的な依存は表示しない。

use crate::layout;
use crate::model::{Lang, Snapshot, UnitKind};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

/// ノード 1 つの幅（ワールド座標）。
pub const NODE_W: f32 = 240.0;
/// ノード 1 つの高さ（ワールド座標）。
pub const NODE_H: f32 = 54.0;
const GAP_X: f32 = 115.0;
const GAP_Y: f32 = 22.0;
const MARGIN: f32 = 40.0;

/// 選択・移動の対象。`Unit` はユニット、`File` はファイルの添字。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Unit(usize),
    File(usize),
}

/// 現在の表示対象。`Files` は指定ユニットの内部を表す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Units,
    Files(usize),
}

/// 表示フィルタ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewFilter {
    pub hide_tests: bool,
}

impl Default for ViewFilter {
    fn default() -> Self {
        Self { hide_tests: true }
    }
}

/// ノードの種類（色分けに使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Unit(UnitKind),
    File(Lang),
}

/// 描画対象の 1 ノード。
#[derive(Clone, Debug)]
pub struct ViewNode {
    pub target: Target,
    pub kind: NodeKind,
    pub title: String,
    pub subtitle: String,
    /// 表示中ユニットの外にあるファイル。
    pub external: bool,
}

/// ワールド座標上の点（ノードの左上）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// 配置済みのグラフ。`edges` は `(from, to)` のノード添字。
#[derive(Debug, Default)]
pub struct ViewGraph {
    pub nodes: Vec<ViewNode>,
    pub positions: Vec<Point>,
    pub edges: Vec<(usize, usize)>,
    /// 各ノードが循環依存に含まれるか。
    pub cycle_nodes: Vec<bool>,
    /// 各ノードへの入次数（依存元数）。
    pub in_degree: Vec<usize>,
    /// 各ノードからの出次数（依存先数）。
    pub out_degree: Vec<usize>,
    /// 全ノードを囲む矩形の左上（余白込み）。
    pub bounds_min: Point,
    /// 全ノードを囲む矩形の右下（余白込み）。
    pub bounds_max: Point,
}

impl ViewGraph {
    /// `target` を表すノードの添字を返す。表示されていなければ `None`。
    pub fn index_of(&self, target: Target) -> Option<usize> {
        self.nodes.iter().position(|n| n.target == target)
    }

    /// 現在のグラフを Mermaid `flowchart LR` 形式に変換する。
    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("flowchart LR\n");
        for (i, node) in self.nodes.iter().enumerate() {
            let label = node.title.replace('"', "'");
            let _ = writeln!(out, "  n{i}[\"{label}\"]");
        }
        for &(a, b) in &self.edges {
            let _ = writeln!(out, "  n{a} --> n{b}");
        }
        out
    }
}

/// `view` に対応するグラフを組み立てる。
pub fn build(snapshot: &Snapshot, view: View, filter: ViewFilter) -> ViewGraph {
    match view {
        View::Units => units_graph(snapshot),
        View::Files(unit) => files_graph(snapshot, unit, filter),
    }
}

fn units_graph(s: &Snapshot) -> ViewGraph {
    let nodes = s
        .units
        .iter()
        .enumerate()
        .map(|(i, unit)| ViewNode {
            target: Target::Unit(i),
            kind: NodeKind::Unit(unit.kind),
            title: unit.name.clone(),
            subtitle: if unit.dir.is_empty() {
                "(ルート)".to_string()
            } else {
                unit.dir.clone()
            },
            external: false,
        })
        .collect();
    let edges: BTreeSet<(usize, usize)> = s.unit_edges.iter().map(|e| (e.from, e.to)).collect();
    let edges: Vec<(usize, usize)> = edges.into_iter().collect();
    layout_nodes(nodes, &edges)
}

fn files_graph(s: &Snapshot, unit: usize, filter: ViewFilter) -> ViewGraph {
    let mut nodes: Vec<ViewNode> = Vec::new();
    let mut index: HashMap<usize, usize> = HashMap::new();
    for (f, file) in s.files.iter().enumerate() {
        if file.unit == unit && !(filter.hide_tests && file.is_test) {
            index.insert(f, nodes.len());
            nodes.push(file_node(s, f, unit));
        }
    }

    let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for e in &s.file_edges {
        if filter.hide_tests && (s.files[e.from].is_test || s.files[e.to].is_test) {
            continue;
        }
        let from_in = s.files[e.from].unit == unit;
        let to_in = s.files[e.to].unit == unit;
        if !from_in && !to_in {
            continue;
        }
        let a = node_for(s, unit, e.from, &mut index, &mut nodes);
        let b = node_for(s, unit, e.to, &mut index, &mut nodes);
        edges.insert((a, b));
    }
    let edges: Vec<(usize, usize)> = edges.into_iter().collect();
    layout_nodes(nodes, &edges)
}

/// ファイルに対応するノード添字を返す。無ければ外部ノードとして追加する。
fn node_for(
    s: &Snapshot,
    unit: usize,
    file: usize,
    index: &mut HashMap<usize, usize>,
    nodes: &mut Vec<ViewNode>,
) -> usize {
    if let Some(&i) = index.get(&file) {
        return i;
    }
    nodes.push(file_node(s, file, unit));
    let i = nodes.len() - 1;
    index.insert(file, i);
    i
}

fn file_node(s: &Snapshot, f: usize, unit: usize) -> ViewNode {
    let file = &s.files[f];
    let external = file.unit != unit;
    let path_name = file.path.rsplit('/').next().unwrap_or(&file.path);
    let subtitle = if external {
        let owner = s.units.get(file.unit).map_or("?", |u| u.name.as_str());
        format!("↗ {owner}: {}", file.path)
    } else {
        file.path.clone()
    };
    ViewNode {
        target: Target::File(f),
        kind: NodeKind::File(file.lang),
        title: path_name.to_string(),
        subtitle,
        external,
    }
}

/// 配置計算を行い、ワールド座標と次数情報を付けたグラフを返す。
fn layout_nodes(nodes: Vec<ViewNode>, edges: &[(usize, usize)]) -> ViewGraph {
    let count = nodes.len();
    let res = layout::layered(count, edges);
    let positions: Vec<Point> = res
        .slots
        .iter()
        .map(|s| Point {
            x: MARGIN + s.layer as f32 * (NODE_W + GAP_X),
            y: MARGIN + s.row as f32 * (NODE_H + GAP_Y),
        })
        .collect();

    let mut in_degree = vec![0usize; count];
    let mut out_degree = vec![0usize; count];
    for &(a, b) in edges {
        out_degree[a] += 1;
        in_degree[b] += 1;
    }

    let (bounds_min, bounds_max) = if positions.is_empty() {
        (Point::default(), Point { x: 400.0, y: 300.0 })
    } else {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in &positions {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x + NODE_W);
            max_y = max_y.max(p.y + NODE_H);
        }
        (
            Point {
                x: min_x - MARGIN,
                y: min_y - MARGIN,
            },
            Point {
                x: max_x + MARGIN,
                y: max_y + MARGIN,
            },
        )
    };

    ViewGraph {
        nodes,
        positions,
        edges: edges.to_vec(),
        cycle_nodes: res.cycle_nodes,
        in_degree,
        out_degree,
        bounds_min,
        bounds_max,
    }
}
