//! `Cargo.toml` と `mix.exs` から依存単位（ユニット）とパス依存を読む最小パーサ。
//!
//! 保証: `[package]` の `name`、`[lib]` の `name`、`path = "..."` を持つ依存を行単位で読む。
//! 保証: `mix.exs` の `app: :name` と、同一行の `{:name, path: "..."}` を読む。
//! 非保証: TOML / Elixir の完全な構文解析、`workspace` 継承、複数行にまたがるインラインテーブル。

use super::paths;
use crate::model::{Unit, UnitKind};

/// マニフェスト 1 つから得た情報。`path_deps` はパス依存先のディレクトリ（リポジトリ相対）。
#[derive(Debug)]
pub struct UnitDecl {
    pub unit: Unit,
    pub path_deps: Vec<String>,
}

/// `Cargo.toml` を読む。`[package]` が無い（ワークスペース専用など）場合は `None`。
pub fn parse_cargo(dir: &str, text: &str) -> Option<UnitDecl> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut lib_name: Option<String> = None;
    let mut path_deps: Vec<String> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            // `[name] # comment` や `[[bin]]` に備え、最初の `]` までを見出し名として取る。
            section = line
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match section.as_str() {
            "package" if key == "name" => name = unquote(value).map(str::to_string),
            "lib" if key == "name" => lib_name = unquote(value).map(str::to_string),
            _ => {
                if let Some(path) = dep_path(&section, key, value) {
                    path_deps.push(paths::join_rel(dir, path));
                }
            }
        }
    }

    let name = name?;
    let lib_name = lib_name.unwrap_or_else(|| name.replace('-', "_"));
    Some(UnitDecl {
        unit: Unit {
            name,
            kind: UnitKind::Crate,
            dir: dir.to_string(),
            lib_name: Some(lib_name),
        },
        path_deps,
    })
}

/// `mix.exs` を読む。`app:` が無ければ `None`。
pub fn parse_mix(dir: &str, text: &str) -> Option<UnitDecl> {
    let mut name: Option<String> = None;
    let mut path_deps: Vec<String> = Vec::new();
    for raw in text.lines() {
        let code = raw.split('#').next().unwrap_or(raw);
        if name.is_none() {
            name = app_name(code);
        }
        if code.contains("{:")
            && let Some(path) = quoted_after(code, "path", ':')
        {
            path_deps.push(paths::join_rel(dir, path));
        }
    }
    let name = name?;
    Some(UnitDecl {
        unit: Unit {
            name,
            kind: UnitKind::MixApp,
            dir: dir.to_string(),
            lib_name: None,
        },
        path_deps,
    })
}

/// 依存テーブルの中の `path` 値。セクション種別（フラット / テーブル形式）に応じて判定する。
fn dep_path<'a>(section: &str, key: &str, value: &'a str) -> Option<&'a str> {
    // `[workspace.dependencies]` は他クレートの既定値であり、この crate の依存ではない。
    if section == "workspace" || section.starts_with("workspace.") {
        return None;
    }
    if section.ends_with("dependencies") {
        if key.ends_with(".path") {
            return unquote(value);
        }
        return quoted_after(value, "path", '=');
    }
    if section.contains("dependencies.") && key == "path" {
        return unquote(value);
    }
    None
}

/// `app: :name` の `name` を取り出す（`my_app:` のような別キーには一致させない）。
fn app_name(line: &str) -> Option<String> {
    line.match_indices("app:").find_map(|(idx, _)| {
        let boundary_ok = line[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if !boundary_ok {
            return None;
        }
        let rest = line[idx + 4..].trim_start().strip_prefix(':')?;
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        (!ident.is_empty()).then_some(ident)
    })
}

/// `key` の直後に `sep` と引用符付き文字列が続くときの中身を返す（`key` は単語境界で一致させる）。
fn quoted_after<'a>(s: &'a str, key: &str, sep: char) -> Option<&'a str> {
    for (idx, _) in s.match_indices(key) {
        let boundary_ok = s[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if !boundary_ok {
            continue;
        }
        let after = s[idx + key.len()..].trim_start();
        if let Some(rest) = after.strip_prefix(sep)
            && let Some(value) = unquote(rest.trim_start())
        {
            return Some(value);
        }
    }
    None
}

/// 先頭の `"..."` の中身を返す。閉じ引用符が無ければ `None`。
fn unquote(value: &str) -> Option<&str> {
    let rest = value.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_reads_name_lib_and_path_deps() -> Result<(), &'static str> {
        let text = r#"
[package]
name = "host-server"
version = "0.1.0"

[dependencies]
shared-sim = { path = "../shared-sim" }
serde = "1"

[dev-dependencies.test-util]
path = "../test-util"
"#;
        let decl = parse_cargo("client/host-server", text).ok_or("package must parse")?;
        assert_eq!(decl.unit.name, "host-server");
        assert_eq!(decl.unit.lib_name.as_deref(), Some("host_server"));
        assert_eq!(
            decl.path_deps,
            vec![
                "client/shared-sim".to_string(),
                "client/test-util".to_string()
            ]
        );
        Ok(())
    }

    #[test]
    fn cargo_without_package_is_not_a_unit() {
        assert!(parse_cargo("client", "[workspace]\nmembers = []\n").is_none());
    }

    #[test]
    fn cargo_ignores_workspace_dependencies_and_section_comments() -> Result<(), &'static str> {
        let text = r#"
[package] # 本体
name = "a"

[dependencies] # 依存
b = { path = "../b" }

[workspace.dependencies]
c = { path = "../c" }
"#;
        let decl = parse_cargo("x/a", text).ok_or("package must parse")?;
        assert_eq!(decl.path_deps, vec!["x/b".to_string()]);
        Ok(())
    }

    #[test]
    fn mix_reads_app_and_path_deps() -> Result<(), &'static str> {
        let text = "defmodule Auth.MixProject do\n  def project do\n    [app: :auth_server]\n  end\n  defp deps do\n    [{:alchemy_auth_client, path: \"../shared/alchemy_auth_client\"}]\n  end\nend\n";
        let decl = parse_mix("auth-server", text).ok_or("app must parse")?;
        assert_eq!(decl.unit.name, "auth_server");
        assert_eq!(
            decl.path_deps,
            vec!["shared/alchemy_auth_client".to_string()]
        );
        Ok(())
    }

    #[test]
    fn mix_app_key_requires_word_boundary() -> Result<(), &'static str> {
        let decl = parse_mix("m", "  my_app: :wrong,\n  app: :right\n").ok_or("app must parse")?;
        assert_eq!(decl.unit.name, "right");
        Ok(())
    }
}
