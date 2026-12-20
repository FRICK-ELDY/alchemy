//! リポジトリの走査。
//!
//! 保証: ビルド成果物・依存キャッシュ・隠しディレクトリを辿らない。
//! 保証: 対象拡張子とマニフェスト（`Cargo.toml` / `mix.exs`）だけを、`/` 区切りの相対パスでソートして返す。
//! 非保証: シンボリックリンクは辿らない。ルート以外で読めないディレクトリは黙って飛ばす。

use super::paths;
use std::fs;
use std::io;
use std::path::Path;

/// 走査対象から外すディレクトリ名（隠しディレクトリは別途除外する）。
const SKIPPED_DIRS: &[&str] = &["target", "_build", "deps", "node_modules", "dist", "priv"];

/// `root` 配下の対象ファイルの相対パスを返す。
pub fn collect(root: &Path) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    visit(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

fn visit(root: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
    let dir = if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel)
    };
    for entry in fs::read_dir(&dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if file_type.is_dir() {
            if is_skipped_dir(&name) {
                continue;
            }
            // 子ディレクトリの読み取り失敗は、その枝だけを飛ばして続行する。
            visit(root, &child, out).ok();
        } else if file_type.is_file() && is_interesting(&name) {
            out.push(child);
        }
    }
    Ok(())
}

fn is_skipped_dir(name: &str) -> bool {
    name.starts_with('.') || SKIPPED_DIRS.contains(&name)
}

fn is_interesting(name: &str) -> bool {
    matches!(name, "Cargo.toml" | "mix.exs") || paths::lang_of(name).is_some()
}
