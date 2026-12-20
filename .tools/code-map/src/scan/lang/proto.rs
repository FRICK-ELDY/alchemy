//! `.proto` の `import` を同一リポジトリ内の proto ファイルへ解決する。
//!
//! 保証: `import "x.proto";`（`import public` 含む）を、呼び出し元の相対位置、次いで末尾一致で探して辺にする。
//! 非保証: `protoc -I` の探索パスの完全な再現、重複した末尾一致（先頭を採る）。

use crate::model::{Lang, SourceFile};
use crate::scan::paths;
use std::collections::HashMap;

/// proto ファイルのパスからファイル ID を引くインデックス。
pub(super) struct Index {
    by_path: HashMap<String, usize>,
    /// 末尾一致検索用に、パスと ID を昇順で保持する。
    ordered: Vec<(String, usize)>,
}

impl Index {
    pub(super) fn new(files: &[SourceFile]) -> Self {
        let mut ordered: Vec<(String, usize)> = files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.lang == Lang::Proto)
            .map(|(id, f)| (f.path.clone(), id))
            .collect();
        ordered.sort();
        let by_path = ordered.iter().cloned().collect();
        Self { by_path, ordered }
    }

    /// `own_path` のファイル内の import の解決先を返す。
    pub(super) fn resolve(&self, own_path: &str, text: &str) -> Vec<usize> {
        import_targets(text)
            .into_iter()
            .filter_map(|import| {
                let relative = paths::join_rel(paths::dir_of(own_path), import);
                if let Some(&id) = self.by_path.get(&relative) {
                    return Some(id);
                }
                self.ordered
                    .iter()
                    .find(|(path, _)| path == import || path.ends_with(&format!("/{import}")))
                    .map(|(_, id)| *id)
            })
            .collect()
    }
}

/// `import [public] "path";` の `path` を取り出す。
fn import_targets(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix("import")?.trim_start();
            let rest = rest
                .strip_prefix("public")
                .map_or(rest, |after| after.trim_start());
            rest.strip_prefix('"')?.split('"').next()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_forms_are_read() {
        let text = "import \"a.proto\";\nimport public \"dir/b.proto\";\n// import \"c.proto\";\n";
        assert_eq!(import_targets(text), vec!["a.proto", "dir/b.proto"]);
    }
}
