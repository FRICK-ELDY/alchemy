//! ノードごとの強調情報（検索一致・git 変更・前回からの新規・行数超過・循環依存）を計算する。
//!
//! 保証: 毎フレーム、現在のグラフのノード数と同じ長さの結果を返す。
//! 非保証: ユニットの強調は、内部ファイルのいずれかが該当したときに付く（集約表示）。

use crate::model::{LINE_GUIDELINE, Snapshot};
use crate::view::{Target, ViewGraph};
use std::collections::BTreeSet;

/// ノードに付ける強調。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub search_hit: bool,
    pub changed: bool,
    pub added: bool,
    pub oversized: bool,
    pub cycle: bool,
}

/// グラフの各ノードについて強調情報を計算する。
pub fn compute(
    snapshot: &Snapshot,
    graph: &ViewGraph,
    query: &str,
    added: &BTreeSet<String>,
) -> Vec<Marks> {
    let query = query.trim().to_lowercase();
    graph
        .nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| {
            let cycle = graph.cycle_nodes.get(idx).copied().unwrap_or(false);
            match node.target {
                Target::File(f) => {
                    let file = &snapshot.files[f];
                    Marks {
                        search_hit: hit(&query, &file.path),
                        changed: snapshot.changed.contains(&file.path),
                        added: added.contains(&file.path),
                        oversized: file.lines > LINE_GUIDELINE,
                        cycle,
                    }
                }
                Target::Unit(u) => {
                    let mut marks = Marks {
                        search_hit: snapshot
                            .units
                            .get(u)
                            .is_some_and(|unit| hit(&query, &unit.name) || hit(&query, &unit.dir)),
                        cycle,
                        ..Marks::default()
                    };
                    for file in snapshot.files.iter().filter(|f| f.unit == u) {
                        marks.changed |= snapshot.changed.contains(&file.path);
                        marks.added |= added.contains(&file.path);
                    }
                    marks
                }
            }
        })
        .collect()
}

fn hit(query: &str, text: &str) -> bool {
    !query.is_empty() && text.to_lowercase().contains(query)
}
