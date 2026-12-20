//! 言語別の参照抽出と解決。ソースごとの参照を、同一リポジトリ内のファイルへの辺に変換する。
//!
//! 保証: 解決できた参照だけを辺にする。自己参照は含めない。
//! 非保証: 同名のモジュール・ファイルが複数ある場合は最初に見つかったものを採る。

mod elixir;
mod proto;
mod rust;

use crate::model::{Edge, EdgeKind, Lang, SourceFile, Unit};
use std::collections::BTreeSet;

/// 全ソースファイルの依存をファイル間の辺として返す（重複なし・昇順）。
pub fn source_edges(units: &[Unit], files: &[SourceFile], texts: &[String]) -> Vec<Edge> {
    let rust_index = rust::Index::new(units, files);
    let elixir_index = elixir::Index::new(files, texts);
    let proto_index = proto::Index::new(files);

    let mut set: BTreeSet<Edge> = BTreeSet::new();
    for (id, file) in files.iter().enumerate() {
        let text = texts[id].as_str();
        let targets = match file.lang {
            Lang::Rust => rust_index.resolve(id, text),
            Lang::Elixir => elixir_index.resolve(text),
            Lang::Proto => proto_index.resolve(&file.path, text),
        };
        for to in targets {
            if to != id {
                set.insert(Edge {
                    from: id,
                    to,
                    kind: EdgeKind::Source,
                });
            }
        }
    }
    set.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::UnitKind;

    fn rust_unit(dir: &str, lib: &str) -> Unit {
        Unit {
            name: lib.to_string(),
            kind: UnitKind::Crate,
            dir: dir.to_string(),
            lib_name: Some(lib.to_string()),
        }
    }

    fn file(path: &str, unit: usize, lang: Lang) -> SourceFile {
        SourceFile {
            path: path.to_string(),
            unit,
            lang,
            lines: 1,
            is_test: false,
        }
    }

    fn pairs(edges: &[Edge]) -> BTreeSet<(usize, usize)> {
        edges.iter().map(|e| (e.from, e.to)).collect()
    }

    #[test]
    fn rust_mod_and_crate_paths_resolve_to_files() {
        let units = vec![rust_unit("app", "app")];
        let files = vec![
            file("app/src/lib.rs", 0, Lang::Rust),
            file("app/src/net/mod.rs", 0, Lang::Rust),
            file("app/src/net/client.rs", 0, Lang::Rust),
            file("app/src/util.rs", 0, Lang::Rust),
        ];
        let texts = vec![
            "mod net;\nuse crate::net::client::Client;".to_string(),
            "pub mod client;".to_string(),
            "use crate::util::helper;".to_string(),
            "pub fn helper() {}".to_string(),
        ];
        let edges = pairs(&source_edges(&units, &files, &texts));
        assert!(edges.contains(&(0, 1)), "lib -> net/mod.rs via `mod net;`");
        assert!(edges.contains(&(0, 2)), "lib -> client.rs via crate path");
        assert!(
            edges.contains(&(1, 2)),
            "net/mod.rs -> client.rs via `mod client;`"
        );
        assert!(
            edges.contains(&(2, 3)),
            "client.rs -> util.rs via crate path"
        );
        assert!(edges.iter().all(|(a, b)| a != b));
    }

    #[test]
    fn cross_crate_use_resolves_through_lib_name() {
        let units = vec![rust_unit("core", "shared_core"), rust_unit("host", "host")];
        let files = vec![
            file("core/src/lib.rs", 0, Lang::Rust),
            file("host/src/lib.rs", 1, Lang::Rust),
        ];
        let texts = vec![String::new(), "use shared_core::Thing;".to_string()];
        let edges = pairs(&source_edges(&units, &files, &texts));
        assert!(edges.contains(&(1, 0)));
    }

    #[test]
    fn elixir_alias_with_braces_resolves_modules() {
        let units = vec![Unit {
            name: "svc".to_string(),
            kind: UnitKind::MixApp,
            dir: "svc".to_string(),
            lib_name: None,
        }];
        let files = vec![
            file("svc/lib/auth/accounts.ex", 0, Lang::Elixir),
            file("svc/lib/auth/repo.ex", 0, Lang::Elixir),
            file("svc/lib/web.ex", 0, Lang::Elixir),
        ];
        let texts = vec![
            "defmodule Auth.Accounts do\nend".to_string(),
            "defmodule Auth.Repo do\nend".to_string(),
            "defmodule Web do\n  alias Auth.{Accounts, Repo}\n  @moduledoc \"\"\"\n  Auth.Ghost\n  \"\"\"\nend"
                .to_string(),
        ];
        let edges = pairs(&source_edges(&units, &files, &texts));
        assert!(edges.contains(&(2, 0)));
        assert!(edges.contains(&(2, 1)));
        assert_eq!(edges.len(), 2, "heredoc mentions must not create edges");
    }

    #[test]
    fn proto_import_resolves_relative_and_by_suffix() {
        let units = vec![Unit {
            name: "protocol".to_string(),
            kind: UnitKind::Crate,
            dir: "protocol".to_string(),
            lib_name: Some("protocol".to_string()),
        }];
        let files = vec![
            file("protocol/proto/common/ids.proto", 0, Lang::Proto),
            file("protocol/proto/audio.proto", 0, Lang::Proto),
        ];
        let texts = vec![String::new(), "import \"common/ids.proto\";".to_string()];
        let edges = pairs(&source_edges(&units, &files, &texts));
        assert!(edges.contains(&(1, 0)));
    }
}
