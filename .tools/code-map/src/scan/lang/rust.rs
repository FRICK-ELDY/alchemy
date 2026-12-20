//! `tree-sitter-rust` による Rust ソースの `mod` 宣言と `use` / パス参照の抽出・解決。
//!
//! 保証: `mod x;`、ネストした `use crate::a::{b::C, d::{e, self}};`、式や型内の `a::b::c` を AST から正確に抽出する。
//! 保証: コメント・文字列リテラル内の記述は AST 上で除外されるため誤検出しない。
//! 非保証: `#[path]`、マクロ展開、`src/bin/*.rs` 内の `crate::` / `self::` / `super::`。

use crate::model::{Lang, SourceFile, Unit};
use crate::scan::paths;
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

/// 1 ファイルから取り出した参照。
#[derive(Debug, Default, PartialEq, Eq)]
struct Refs {
    /// `mod name;`（本文なし）の名前。
    mods: Vec<String>,
    /// `a::b::c` 形式のパス（セグメント列）。2 セグメント以上のみ。
    paths: Vec<Vec<String>>,
}

/// 解決に使う、ファイル単位の事前計算値。
#[derive(Clone, Debug)]
struct Meta {
    unit: usize,
    /// クレートのモジュール木上の位置。`src/bin/*.rs` など木に属さないファイルは `None`。
    key: Option<Vec<String>>,
    /// このファイルの `mod x;` が探索されるディレクトリ（リポジトリ相対）。
    child_dir: String,
}

/// Rust ファイルの解決用インデックス。
pub(super) struct Index {
    by_path: HashMap<String, usize>,
    modules: HashMap<(usize, Vec<String>), usize>,
    lib_units: HashMap<String, usize>,
    meta: Vec<Option<Meta>>,
}

impl Index {
    /// ユニットとファイル一覧からインデックスを作る。
    pub(super) fn new(units: &[Unit], files: &[SourceFile]) -> Self {
        let mut index = Self {
            by_path: HashMap::new(),
            modules: HashMap::new(),
            lib_units: HashMap::new(),
            meta: vec![None; files.len()],
        };
        for (unit_id, unit) in units.iter().enumerate() {
            if let Some(lib) = &unit.lib_name {
                index.lib_units.entry(lib.clone()).or_insert(unit_id);
            }
        }
        for (id, file) in files.iter().enumerate() {
            if file.lang != Lang::Rust {
                continue;
            }
            index.by_path.insert(file.path.clone(), id);
            let Some(rel) = paths::strip_dir(&file.path, &units[file.unit].dir) else {
                continue;
            };
            let key = module_key(rel);
            if let Some(key) = &key {
                index.modules.entry((file.unit, key.clone())).or_insert(id);
            }
            let dir = paths::dir_of(&file.path);
            let child_dir = if is_mod_like(rel) {
                dir.to_string()
            } else {
                paths::join_rel(dir, paths::stem(paths::file_name(&file.path)))
            };
            index.meta[id] = Some(Meta {
                unit: file.unit,
                key,
                child_dir,
            });
        }
        index
    }

    /// ファイル `id` のテキストに含まれる参照の解決先を返す。
    pub(super) fn resolve(&self, id: usize, text: &str) -> Vec<usize> {
        let Some(meta) = self.meta.get(id).and_then(Option::as_ref) else {
            return Vec::new();
        };
        let refs = extract(text);
        let mut out = Vec::new();
        for name in &refs.mods {
            let candidates = [format!("{name}.rs"), format!("{name}/mod.rs")];
            let found = candidates.iter().find_map(|c| {
                self.by_path
                    .get(&paths::join_rel(&meta.child_dir, c))
                    .copied()
            });
            out.extend(found);
        }
        out.extend(
            refs.paths
                .iter()
                .filter_map(|segs| self.resolve_path(meta, segs)),
        );
        out
    }

    fn resolve_path(&self, meta: &Meta, segs: &[String]) -> Option<usize> {
        let (unit, full) = self.absolute(meta, segs)?;
        (0..=full.len())
            .rev()
            .find_map(|k| self.modules.get(&(unit, full[..k].to_vec())).copied())
    }

    /// パスを「ユニット + モジュール木上の絶対位置」に直す。
    fn absolute(&self, meta: &Meta, segs: &[String]) -> Option<(usize, Vec<String>)> {
        let (head, tail) = segs.split_first()?;
        match head.as_str() {
            "crate" | "self" | "super" => {
                let own = meta.key.clone()?;
                match head.as_str() {
                    "crate" => Some((meta.unit, tail.to_vec())),
                    "self" => Some((
                        meta.unit,
                        own.into_iter().chain(tail.iter().cloned()).collect(),
                    )),
                    _ => Some((meta.unit, super_path(own, segs)?)),
                }
            }
            name => {
                let unit = *self.lib_units.get(name)?;
                Some((unit, tail.to_vec()))
            }
        }
    }
}

/// `super::` の連鎖を親方向へ辿る。`segs` は先頭が `super` であること。
fn super_path(mut base: Vec<String>, segs: &[String]) -> Option<Vec<String>> {
    let mut rest = segs;
    while let Some((head, tail)) = rest.split_first() {
        if head != "super" {
            break;
        }
        base.pop()?;
        rest = tail;
    }
    base.extend(rest.iter().cloned());
    Some(base)
}

/// クレートのモジュール木上の位置。`src/lib.rs` と `src/main.rs` はルート（空）。
/// `src/bin/` 配下など木に属さないファイルは `None`。
fn module_key(rel: &str) -> Option<Vec<String>> {
    let sub = rel.strip_prefix("src/")?;
    if sub.starts_with("bin/") {
        return None;
    }
    let sub = sub.strip_suffix(".rs")?;
    let mut segs: Vec<String> = sub.split('/').map(str::to_string).collect();
    if segs.last().is_some_and(|s| s == "mod") {
        segs.pop();
    }
    if segs == ["lib"] || segs == ["main"] {
        segs.clear();
    }
    Some(segs)
}

/// `mod x;` の探索ディレクトリが「ファイルのあるディレクトリ」になるファイルか。
fn is_mod_like(rel: &str) -> bool {
    paths::file_name(rel) == "mod.rs"
        || matches!(rel, "src/lib.rs" | "src/main.rs")
        || paths::dir_of(rel) == "src/bin"
}

/// `tree-sitter-rust` で AST を解析し、`mod` 宣言とパス参照を取り出す。
fn extract(text: &str) -> Refs {
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .is_err()
    {
        return Refs::default();
    }
    let Some(tree) = parser.parse(text, None) else {
        return Refs::default();
    };
    let mut refs = Refs::default();
    walk_node(tree.root_node(), text.as_bytes(), &mut refs);
    refs
}

fn walk_node(node: Node<'_>, src: &[u8], refs: &mut Refs) {
    match node.kind() {
        "mod_item" => {
            if node.child_by_field_name("body").is_none()
                && let Some(name_node) = node.child_by_field_name("name")
                && let Ok(name) = name_node.utf8_text(src)
            {
                refs.mods.push(name.to_string());
                return;
            }
        }
        "use_declaration" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                expand_use(arg, src, &[], &mut refs.paths);
            }
            return;
        }
        "scoped_identifier" | "scoped_type_identifier" => {
            let mut segs = Vec::new();
            collect_scoped(node, src, &mut segs);
            if segs.len() >= 2 {
                refs.paths.push(segs);
            }
            walk_scoped_children(node, src, refs);
            return;
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, src, refs);
    }
}

/// 修飾パス `a::b::c` の子を辿る。途中の接頭辞（`a::b`）は完全パスの一部なので積み直さず、
/// 型引数など接頭辞以外の中身（`a::<crate::x::Y>::z` の `crate::x::Y`）だけを拾う。
fn walk_scoped_children(node: Node<'_>, src: &[u8], refs: &mut Refs) {
    let path_id = node.child_by_field_name("path").map(|p| p.id());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let is_chain = Some(child.id()) == path_id
            && matches!(child.kind(), "scoped_identifier" | "scoped_type_identifier");
        if is_chain {
            walk_scoped_children(child, src, refs);
        } else {
            walk_node(child, src, refs);
        }
    }
}

/// `use` ツリーを再帰展開し、各リーフのフルパスを `out` に追加する。
fn expand_use(node: Node<'_>, src: &[u8], prefix: &[String], out: &mut Vec<Vec<String>>) {
    match node.kind() {
        "scoped_use_list" => {
            let mut next = prefix.to_vec();
            if let Some(path) = node.child_by_field_name("path") {
                collect_scoped(path, src, &mut next);
            }
            if let Some(list) = node.child_by_field_name("list") {
                expand_use(list, src, &next, out);
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                expand_use(child, src, prefix, out);
            }
        }
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                expand_use(path, src, prefix, out);
            }
        }
        "use_wildcard" => {
            let mut next = prefix.to_vec();
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_scoped(child, src, &mut next);
            }
            if next.len() >= 2 {
                out.push(next);
            }
        }
        "self" => {
            if prefix.len() >= 2 {
                out.push(prefix.to_vec());
            }
        }
        _ => {
            let mut next = prefix.to_vec();
            collect_scoped(node, src, &mut next);
            if next.len() >= 2 {
                out.push(next);
            }
        }
    }
}

/// `a::b::c` 形式の AST ノードからセグメント列を収集する。
fn collect_scoped(node: Node<'_>, src: &[u8], out: &mut Vec<String>) {
    match node.kind() {
        "scoped_identifier" | "scoped_type_identifier" => {
            if let Some(path) = node.child_by_field_name("path") {
                collect_scoped(path, src, out);
            }
            if let Some(name) = node.child_by_field_name("name")
                && let Ok(text) = name.utf8_text(src)
            {
                out.push(text.to_string());
            }
        }
        "identifier" | "type_identifier" | "crate" | "self" | "super" => {
            if let Ok(text) = node.utf8_text(src) {
                out.push(text.to_string());
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_nested_use_lists_and_skips_comments_and_strings() {
        let refs = extract(
            r#"
pub(crate) mod inner;
mod inline_mod { fn f() {} }
use crate::a::{b::Item, c::{d, self}};
// use crate::hidden::x;
const S: &str = "crate::quoted::y";
"#,
        );
        assert_eq!(refs.mods, vec!["inner".to_string()]);
        assert!(refs.paths.contains(&vec![
            "crate".to_string(),
            "a".to_string(),
            "b".to_string(),
            "Item".to_string()
        ]));
        assert!(refs.paths.contains(&vec![
            "crate".to_string(),
            "a".to_string(),
            "c".to_string(),
            "d".to_string()
        ]));
        assert!(
            refs.paths
                .contains(&vec!["crate".to_string(), "a".to_string(), "c".to_string()])
        );
        assert!(
            !refs
                .paths
                .iter()
                .any(|p| p.iter().any(|s| s == "hidden" || s == "quoted"))
        );
    }

    #[test]
    fn module_keys_follow_rust_layout() {
        assert_eq!(module_key("src/lib.rs"), Some(vec![]));
        assert_eq!(
            module_key("src/a/b.rs"),
            Some(vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(module_key("src/a/mod.rs"), Some(vec!["a".to_string()]));
        assert_eq!(module_key("src/bin/tool.rs"), None);
    }

    #[test]
    fn super_walks_up_one_module_per_segment() {
        let own = vec!["a".to_string(), "b".to_string()];
        let segs = vec!["super".to_string(), "super".to_string(), "c".to_string()];
        assert_eq!(super_path(own, &segs), Some(vec!["c".to_string()]));
    }

    #[test]
    fn generic_arguments_inside_paths_are_extracted() {
        let refs = extract("fn f() { let _ = crate::a::Foo::<crate::b::Bar>::new(); }");
        // 本体側の型 `crate::a::Foo` と型引数側の `crate::b::Bar` の両方を拾う。
        assert!(refs.paths.contains(&vec![
            "crate".to_string(),
            "a".to_string(),
            "Foo".to_string()
        ]));
        assert!(refs.paths.contains(&vec![
            "crate".to_string(),
            "b".to_string(),
            "Bar".to_string()
        ]));
    }

    #[test]
    fn path_prefixes_are_not_reported_as_separate_references() {
        let refs = extract("fn f() { let _ = crate::net::client::Client::new(); }");
        assert_eq!(
            refs.paths,
            vec![vec![
                "crate".to_string(),
                "net".to_string(),
                "client".to_string(),
                "Client".to_string(),
                "new".to_string()
            ]]
        );
    }

    #[test]
    fn only_top_level_src_bin_counts_as_mod_like_bin() {
        assert!(is_mod_like("src/bin/tool.rs"));
        assert!(!is_mod_like("src/foo/bin/bar.rs"));
    }
}
