//! リポジトリ走査からスナップショットを作る入口。
//!
//! 保証: 同じ入力ツリー・同じ git 状態に対して同じ `Snapshot` を返す（ファイル順・ユニット順は安定ソート）。
//! 保証: 対象ルートの外にあるファイルは扱わない。
//! 非保証: 読めないファイルは黙って除外する。git が無い場合は変更情報だけ空になる。

mod git;
mod lang;
mod manifest;
mod paths;
mod walk;

use crate::model::{Edge, EdgeKind, Snapshot, SourceFile, Unit};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::time::SystemTime;

/// `root` を走査して依存スナップショットを作る。
pub fn scan(root: &Path) -> io::Result<Snapshot> {
    // `walk::collect` は安定順（ソート済み）で返す。
    let rels = walk::collect(root)?;

    let mut decls: Vec<manifest::UnitDecl> = Vec::new();
    for rel in &rels {
        let name = paths::file_name(rel);
        if name != "Cargo.toml" && name != "mix.exs" {
            continue;
        }
        let Some(text) = read_text(root, rel) else {
            continue;
        };
        let dir = paths::dir_of(rel);
        let parsed = if name == "Cargo.toml" {
            manifest::parse_cargo(dir, &text)
        } else {
            manifest::parse_mix(dir, &text)
        };
        decls.extend(parsed);
    }
    decls.sort_by(|a, b| {
        a.unit
            .dir
            .cmp(&b.unit.dir)
            .then(a.unit.name.cmp(&b.unit.name))
    });
    let units: Vec<Unit> = decls.iter().map(|d| d.unit.clone()).collect();

    let mut files: Vec<SourceFile> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    for rel in &rels {
        let Some(lang) = paths::lang_of(rel) else {
            continue;
        };
        let Some(unit) = unit_of(&units, rel) else {
            continue;
        };
        let Some(text) = read_text(root, rel) else {
            continue;
        };
        files.push(SourceFile {
            path: rel.clone(),
            unit,
            lang,
            lines: text.lines().count(),
            is_test: paths::is_test_path(rel),
        });
        texts.push(text);
    }

    let file_edges = lang::source_edges(&units, &files, &texts);
    let unit_edges = unit_edges(&decls, &files, &file_edges);

    let (changed, git_available) = match git::changed_files(root) {
        Some(set) => (set, true),
        None => (BTreeSet::new(), false),
    };

    Ok(Snapshot {
        scanned_at: SystemTime::now(),
        units,
        files,
        unit_edges,
        file_edges,
        changed,
        git_available,
    })
}

/// パスが属する最も深いユニットの添字。ユニットに属さないパスは `None`。
fn unit_of(units: &[Unit], rel: &str) -> Option<usize> {
    units
        .iter()
        .enumerate()
        .filter(|(_, u)| paths::strip_dir(rel, &u.dir).is_some())
        .max_by_key(|(_, u)| u.dir.len())
        .map(|(i, _)| i)
}

/// マニフェストのパス依存と、ソース参照の越境分をユニット間の辺にまとめる。
fn unit_edges(
    decls: &[manifest::UnitDecl],
    files: &[SourceFile],
    file_edges: &[Edge],
) -> Vec<Edge> {
    let mut set: BTreeSet<Edge> = BTreeSet::new();
    for (from, decl) in decls.iter().enumerate() {
        for dep_dir in &decl.path_deps {
            let target = decls.iter().position(|d| d.unit.dir == *dep_dir);
            if let Some(to) = target
                && to != from
            {
                set.insert(Edge {
                    from,
                    to,
                    kind: EdgeKind::Manifest,
                });
            }
        }
    }
    for e in file_edges {
        let a = files[e.from].unit;
        let b = files[e.to].unit;
        if a != b {
            set.insert(Edge {
                from: a,
                to: b,
                kind: EdgeKind::Source,
            });
        }
    }
    set.into_iter().collect()
}

/// `root` からの相対パスのファイルを UTF-8 として読む。失敗したら `None`。
fn read_text(root: &Path, rel: &str) -> Option<String> {
    fs::read_to_string(root.join(rel)).ok()
}
