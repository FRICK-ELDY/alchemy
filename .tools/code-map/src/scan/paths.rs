//! リポジトリ相対パス（`/` 区切り、先頭に `/` を持たない）の操作。
//!
//! 保証: 出力は正規化済み（`.` を除き、`..` は直前の要素を消す）。リポジトリ外へ出る `..` は捨てる。
//! 非保証: シンボリックリンクは解決しない。

use crate::model::Lang;

/// `base` ディレクトリを基準に `rel` を正規化して連結する。`base` はリポジトリ相対（ルートは空）。
pub fn join_rel(base: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// パスの親ディレクトリ。ルート直下のファイルなら空文字列。
pub fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// パスの末尾（ファイル名）。
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// ファイル名から拡張子を除いた部分。
pub fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// `dir` 配下なら、その相対部分を返す。`dir` が空ならルートなので全体を返す。
pub fn strip_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}

/// 対象とする拡張子から言語を決める。
pub fn lang_of(path: &str) -> Option<Lang> {
    let (_, ext) = path.rsplit_once('.')?;
    match ext {
        "rs" => Some(Lang::Rust),
        "ex" | "exs" => Some(Lang::Elixir),
        "proto" => Some(Lang::Proto),
        _ => None,
    }
}

/// テストファイルかどうかの判定（UI の「テストを隠す」フィルタに使う）。
pub fn is_test_path(path: &str) -> bool {
    let name = file_name(path);
    if name == "tests.rs"
        || name.ends_with("_test.rs")
        || name.ends_with("_tests.rs")
        || name.ends_with("_test.exs")
        || name == "test_support.rs"
    {
        return true;
    }
    path.split('/')
        .any(|seg| matches!(seg, "test" | "tests" | "benches" | "fuzz"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_normalizes_dot_segments() {
        assert_eq!(
            join_rel("protocol/proto", "../src/x.proto"),
            "protocol/src/x.proto"
        );
        assert_eq!(join_rel("", "a/./b"), "a/b");
        assert_eq!(join_rel("a", "../../../b"), "b");
    }

    #[test]
    fn strip_dir_respects_segment_boundary() {
        assert_eq!(
            strip_dir("client/app/src/x.rs", "client/app"),
            Some("src/x.rs")
        );
        assert_eq!(strip_dir("client/application/x.rs", "client/app"), None);
        assert_eq!(strip_dir("any/where.rs", ""), Some("any/where.rs"));
    }

    #[test]
    fn lang_by_extension() {
        assert_eq!(lang_of("a/b.rs"), Some(Lang::Rust));
        assert_eq!(lang_of("a/b.exs"), Some(Lang::Elixir));
        assert_eq!(lang_of("a/b.proto"), Some(Lang::Proto));
        assert_eq!(lang_of("a/b.md"), None);
    }
}
