//! git の変更ファイル取得。
//!
//! 保証: 作業ツリーの変更（追跡ファイルの変更と未追跡ファイル）を、スキャン対象ルートからの相対パスで返す。
//! 保証: 相対化は git が返すリポジトリ内パス（`/` 区切り）同士の文字列比較で行い、OS 固有のパス表現（Windows の verbatim 形式など）に依存しない。
//! 非保証: git が無い・リポジトリ外・git 実行に失敗した場合は `None`。引用符や改行を含むパスは正しく扱わない。

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// `root` の作業ツリーで変更のあるパス（`root` 相対・`/` 区切り）を返す。
pub fn changed_files(root: &Path) -> Option<BTreeSet<String>> {
    // `--show-prefix` は `root` がリポジトリ内のどの位置か（例: `client/`、ルートなら空）を返す。
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let prefix = prefix.trim();
    let status = git(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ],
    )?;

    let out = status
        .lines()
        .filter_map(|line| {
            // porcelain v1 は先頭 3 文字（状態 2 文字と空白）の後にパスが続く。
            let raw = line.get(3..)?;
            // リネームは `old -> new` の形式なので新しい側を採る。
            let path = raw.rsplit(" -> ").next().unwrap_or(raw).trim_matches('"');
            relative_to(prefix, path).map(str::to_string)
        })
        .collect();
    Some(out)
}

/// リポジトリ内パス `repo_path` が `prefix`（`/` 終端または空）配下なら、その相対部分を返す。
fn relative_to<'a>(prefix: &str, repo_path: &'a str) -> Option<&'a str> {
    repo_path.strip_prefix(prefix)
}

fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::relative_to;

    #[test]
    fn paths_under_prefix_are_made_relative() {
        assert_eq!(relative_to("client/", "client/a.rs"), Some("a.rs"));
        assert_eq!(relative_to("client/", "shared/b.rs"), None);
    }

    #[test]
    fn empty_prefix_keeps_repo_paths() {
        assert_eq!(relative_to("", "日本語/c.rs"), Some("日本語/c.rs"));
    }
}
