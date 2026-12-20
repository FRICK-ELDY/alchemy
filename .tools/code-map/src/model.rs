//! 依存マップのデータモデル。
//!
//! 保証: 1 回の `Snapshot` 内では `units` / `files` の添字が ID として一貫する。
//! 非保証: 静的テキスト解析による近似であり、マクロ・動的呼び出し・型推論経由の依存は含まない。

use std::collections::BTreeSet;
use std::time::SystemTime;

/// Alchemy の実装ルールに基づく 1 ファイルの行数の目安。超えると警告表示する。
pub const LINE_GUIDELINE: usize = 500;

/// 依存の単位の種別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    /// Cargo パッケージ（Rust クレート）。
    Crate,
    /// Mix プロジェクト（Elixir アプリ）。
    MixApp,
}

/// ソースファイルの言語。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    Elixir,
    Proto,
}

/// 依存の由来。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    /// Cargo / mix のパス依存（マニフェストに書かれた依存）。
    Manifest,
    /// ソース中の参照から推定した依存。
    Source,
}

/// 依存の単位（Cargo クレート・Mix アプリ）。
#[derive(Clone, Debug)]
pub struct Unit {
    pub name: String,
    pub kind: UnitKind,
    /// リポジトリ相対のディレクトリ（ルートは空文字列）。
    pub dir: String,
    /// Rust のライブラリ名。`use <lib_name>::...` の解決に使う。
    pub lib_name: Option<String>,
}

/// 1 つのソースファイル。
#[derive(Clone, Debug)]
pub struct SourceFile {
    /// リポジトリ相対パス（`/` 区切り）。
    pub path: String,
    /// 所属ユニットの添字。
    pub unit: usize,
    pub lang: Lang,
    pub lines: usize,
    /// テストファイルかどうか（UI でフィルタリングに使う）。
    pub is_test: bool,
}

/// 依存の辺。`from` が `to` に依存する。
/// `units` 間の辺では ID はユニット添字、`files` 間の辺ではファイル添字を指す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
}

/// あるタイミングのリポジトリ全体の状態。
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub scanned_at: SystemTime,
    pub units: Vec<Unit>,
    pub files: Vec<SourceFile>,
    pub unit_edges: Vec<Edge>,
    pub file_edges: Vec<Edge>,
    /// git 上で変更がある（追跡ファイルの変更・未追跡）パス。ルート相対。
    pub changed: BTreeSet<String>,
    /// git の情報が取れたかどうか。`false` のとき `changed` は空。
    pub git_available: bool,
}
