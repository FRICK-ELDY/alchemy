//! `petgraph` を使った有向グラフの階層配置（レイヤー + 行）と循環検出。
//!
//! 向き: 辺 `a -> b`（a が b に依存）では a を左のレイヤー、b を右のレイヤーに置く。
//!
//! 保証: 入力（ノード数と辺）だけで結果が決まる（決定的）。
//! 保証: `tarjan_scc` で強連結成分（サイズ 2 以上）を検出し、循環に含まれるノードを `cycle_nodes` で返す。
//! 非保証: 交差数の最小化は行わない（往復バリセンタ法を固定回数だけ適用する近似）。

use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use std::collections::{BTreeSet, VecDeque};

/// ノードの配置先。`layer` は左からの列番号、`row` はその列内の上からの行番号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub layer: usize,
    pub row: usize,
}

/// 配置結果と循環情報。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutResult {
    pub slots: Vec<Slot>,
    /// 各ノードが循環依存（サイズ 2 以上の強連結成分）に含まれるか。
    pub cycle_nodes: Vec<bool>,
}

/// バリセンタ法の往復回数。
const SWEEPS: usize = 4;

/// `count` 個のノードと辺（添字の組）から配置先と循環ノードを計算する。
pub fn layered(count: usize, edges: &[(usize, usize)]) -> LayoutResult {
    if count == 0 {
        return LayoutResult {
            slots: Vec::new(),
            cycle_nodes: Vec::new(),
        };
    }

    let mut graph = DiGraph::<usize, ()>::with_capacity(count, edges.len());
    let indices: Vec<NodeIndex> = (0..count).map(|i| graph.add_node(i)).collect();
    let mut unique_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for &(a, b) in edges {
        if a != b && a < count && b < count && unique_edges.insert((a, b)) {
            graph.add_edge(indices[a], indices[b], ());
        }
    }

    // Tarjan の強連結成分分解で循環を検出し、縮約 DAG 上でレイヤーを決める。
    let sccs = tarjan_scc(&graph);
    let mut comp_of = vec![0usize; count];
    let mut cycle_nodes = vec![false; count];
    for (comp_id, members) in sccs.iter().enumerate() {
        let is_cycle = members.len() > 1;
        for &node in members {
            let v = node.index();
            comp_of[v] = comp_id;
            cycle_nodes[v] = is_cycle;
        }
    }

    let comp_count = sccs.len();
    let mut comp_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for &(a, b) in &unique_edges {
        let ca = comp_of[a];
        let cb = comp_of[b];
        if ca != cb {
            comp_edges.insert((ca, cb));
        }
    }
    let comp_layer = longest_path_layers(comp_count, &comp_edges);
    let layer: Vec<usize> = (0..count).map(|v| comp_layer[comp_of[v]]).collect();
    let layer_count = layer.iter().max().map_or(0, |m| m + 1);

    let mut by_layer: Vec<Vec<usize>> = vec![Vec::new(); layer_count];
    for (v, &l) in layer.iter().enumerate() {
        by_layer[l].push(v);
    }
    let mut row = vec![0usize; count];
    for members in &by_layer {
        for (r, &v) in members.iter().enumerate() {
            row[v] = r;
        }
    }

    // 隣接リスト（順方向・逆方向）を作り、往復バリセンタ法で交差を減らす。
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(a, b) in &unique_edges {
        if layer[a] < layer[b] {
            preds[b].push(a);
            succs[a].push(b);
        }
    }

    for _ in 0..SWEEPS {
        // 左→右スイープ
        for members in by_layer.iter_mut().skip(1) {
            reorder_layer(members, &preds, &mut row);
        }
        // 右→左スイープ
        for members in by_layer.iter_mut().rev().skip(1) {
            reorder_layer(members, &succs, &mut row);
        }
    }

    let slots = (0..count)
        .map(|v| Slot {
            layer: layer[v],
            row: row[v],
        })
        .collect();

    LayoutResult { slots, cycle_nodes }
}

fn reorder_layer(members: &mut Vec<usize>, neighbors: &[Vec<usize>], row: &mut [usize]) {
    let mut keyed: Vec<(f32, usize)> = members
        .iter()
        .map(|&v| (barycenter(&neighbors[v], row, row[v]), v))
        .collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    *members = keyed.into_iter().map(|(_, v)| v).collect();
    for (r, &v) in members.iter().enumerate() {
        row[v] = r;
    }
}

fn barycenter(neighbors: &[usize], row: &[usize], fallback: usize) -> f32 {
    if neighbors.is_empty() {
        return fallback as f32;
    }
    let sum: f32 = neighbors.iter().map(|&u| row[u] as f32).sum();
    sum / neighbors.len() as f32
}

/// 縮約 DAG 上での最長経路レイヤー割り当て（入次数 0 の成分が層 0）。
fn longest_path_layers(count: usize, dag: &BTreeSet<(usize, usize)>) -> Vec<usize> {
    let mut indegree = vec![0usize; count];
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(a, b) in dag {
        indegree[b] += 1;
        out[a].push(b);
    }
    let mut layer = vec![0usize; count];
    let mut queue: VecDeque<usize> = (0..count).filter(|&v| indegree[v] == 0).collect();
    while let Some(v) = queue.pop_front() {
        for &w in &out[v] {
            layer[w] = layer[w].max(layer[v] + 1);
            indegree[w] -= 1;
            if indegree[w] == 0 {
                queue.push_back(w);
            }
        }
    }
    layer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_goes_left_to_right() {
        let res = layered(3, &[(0, 1), (1, 2)]);
        assert_eq!(res.slots[0].layer, 0);
        assert_eq!(res.slots[1].layer, 1);
        assert_eq!(res.slots[2].layer, 2);
        assert!(res.cycle_nodes.iter().all(|&c| !c));
    }

    #[test]
    fn diamond_puts_shared_dependency_last() {
        let res = layered(4, &[(0, 1), (0, 2), (1, 3), (2, 3)]);
        assert_eq!(res.slots[3].layer, 2);
        assert_eq!(res.slots[1].layer, 1);
        assert_eq!(res.slots[2].layer, 1);
        assert_ne!(res.slots[1].row, res.slots[2].row);
    }

    #[test]
    fn cycle_is_detected_and_terminates() {
        let res = layered(3, &[(0, 1), (1, 0), (1, 2)]);
        assert_eq!(res.slots.len(), 3);
        assert_eq!(res.cycle_nodes, vec![true, true, false]);
        assert!(res.slots[2].layer > res.slots[0].layer);
    }

    #[test]
    fn isolated_nodes_stay_in_first_layer() {
        let res = layered(3, &[]);
        assert!(res.slots.iter().all(|s| s.layer == 0));
        assert_eq!(res.slots.iter().map(|s| s.row).max(), Some(2));
    }
}
