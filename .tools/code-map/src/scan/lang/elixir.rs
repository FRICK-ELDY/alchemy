//! `tree-sitter-elixir` による Elixir の `defmodule` 定義とモジュール参照の抽出・解決。
//!
//! 保証: 同一リポジトリ内で `defmodule` されたモジュールへの参照（`alias` / `import` / `use` / `%Foo{}` / 直接呼び出し）を AST から抽出する。
//! 保証: `alias A.{B, C}` 形式を `A.B`、`A.C` に展開する。文字列・heredoc・コメントは AST 上で除外される。
//! 非保証: 動的な `Module.concat/2`、`as:` による別名の追跡。

use crate::model::{Lang, SourceFile};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

/// モジュール名から定義ファイルを引くインデックス。
pub(super) struct Index {
    by_module: HashMap<String, usize>,
}

impl Index {
    pub(super) fn new(files: &[SourceFile], texts: &[String]) -> Self {
        let mut by_module = HashMap::new();
        for (id, file) in files.iter().enumerate() {
            if file.lang != Lang::Elixir {
                continue;
            }
            for name in defined_modules(&texts[id]) {
                by_module.entry(name).or_insert(id);
            }
        }
        Self { by_module }
    }

    /// テキスト中のモジュール参照の解決先を返す。
    pub(super) fn resolve(&self, text: &str) -> Vec<usize> {
        extract_refs(text)
            .iter()
            .filter_map(|name| self.longest(name))
            .collect()
    }

    /// `A.B.C` のうち、定義されている最長の接頭辞の定義ファイルを返す。
    fn longest(&self, name: &str) -> Option<usize> {
        let parts: Vec<&str> = name.split('.').collect();
        (1..=parts.len())
            .rev()
            .find_map(|k| self.by_module.get(&parts[..k].join(".")).copied())
    }
}

/// ファイル内で定義されている全 `defmodule` の名前（ネストしたものも含む、出現順）。
fn defined_modules(text: &str) -> Vec<String> {
    let Some(tree) = parse_elixir(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_defmodules(tree.root_node(), text.as_bytes(), None, &mut out);
    out
}

/// `prefix` は外側の `defmodule` の完全名（ネストした定義は `Outer.Inner` になる）。
fn collect_defmodules(node: Node<'_>, src: &[u8], prefix: Option<&str>, out: &mut Vec<String>) {
    let mut inner_prefix: Option<String> = prefix.map(str::to_string);
    if let Some(local) = defmodule_local_name(node, src) {
        let full = match prefix {
            Some(p) => format!("{p}.{local}"),
            None => local,
        };
        out.push(full.clone());
        inner_prefix = Some(full);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_defmodules(child, src, inner_prefix.as_deref(), out);
    }
}

/// `defmodule Name do ... end` のノードなら、書かれた名前（外側の接頭辞は付けない）を返す。
fn defmodule_local_name(node: Node<'_>, src: &[u8]) -> Option<String> {
    if node.kind() != "call" {
        return None;
    }
    let target = node.child_by_field_name("target")?;
    if target.utf8_text(src).ok() != Some("defmodule") {
        return None;
    }
    let mut cursor = node.walk();
    let args = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "arguments")?;
    let mut arg_cur = args.walk();
    let alias = args
        .named_children(&mut arg_cur)
        .find(|arg| arg.kind() == "alias")?;
    alias.utf8_text(src).ok().map(str::to_string)
}

/// AST からモジュール参照を取り出す。
fn extract_refs(text: &str) -> Vec<String> {
    let Some(tree) = parse_elixir(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk_refs(tree.root_node(), text.as_bytes(), &mut out);
    out
}

fn walk_refs(node: Node<'_>, src: &[u8], out: &mut Vec<String>) {
    // `Auth.{Accounts, Repo}` は `dot` ノード（left: alias, right: tuple）になる。
    if node.kind() == "dot"
        && let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        )
        && left.kind() == "alias"
        && right.kind() == "tuple"
        && let Ok(base) = left.utf8_text(src)
    {
        let mut cursor = right.walk();
        for item in right.named_children(&mut cursor) {
            if item.kind() == "alias"
                && let Ok(sub) = item.utf8_text(src)
            {
                out.push(format!("{base}.{sub}"));
            }
        }
        return;
    }

    if node.kind() == "alias" {
        if let Ok(name) = node.utf8_text(src) {
            out.push(name.to_string());
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_refs(child, src, out);
    }
}

fn parse_elixir(text: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_elixir::LANGUAGE.into())
        .ok()?;
    parser.parse(text, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defmodule_names_are_read_for_every_module_in_file() {
        assert_eq!(
            defined_modules(
                "defmodule Auth.Accounts.User do\nend\ndefmodule Auth.Repo.Other do\nend\n"
            ),
            vec![
                "Auth.Accounts.User".to_string(),
                "Auth.Repo.Other".to_string()
            ]
        );
    }

    #[test]
    fn nested_defmodule_is_qualified_by_its_parent() {
        assert_eq!(
            defined_modules("defmodule Auth do\n  defmodule Repo do\n  end\nend\n"),
            vec!["Auth".to_string(), "Auth.Repo".to_string()]
        );
    }

    #[test]
    fn braces_expand_under_base_module() {
        let refs = extract_refs("alias Auth.{Accounts, Repo}\n");
        assert_eq!(
            refs,
            vec!["Auth.Accounts".to_string(), "Auth.Repo".to_string()]
        );
    }

    #[test]
    fn heredoc_and_comment_are_ignored() {
        let refs = extract_refs(
            "@moduledoc \"\"\"\nAuth.Ghost\n\"\"\"\n# Auth.Comment\nx = Auth.Real.call()\n",
        );
        assert_eq!(refs, vec!["Auth.Real".to_string()]);
    }
}
