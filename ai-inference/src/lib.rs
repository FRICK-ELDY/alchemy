//! Alchemy `ai-inference` — 独立した Pure Rust CPU ローカル推論ワーカー（Optional Profile / MPL-2.0）。
//!
//! ## 保証する
//! - Elixir BEAM VM に組み込まず、独立プロセスとして標準入出力（長さ付き UTF-8 JSON）のみで通信する。
//! - 承認済みローカル GGUF モデル（SHA-256・サイズ上限・メタデータ検査済み）のみを読み込み、
//!   実行時ダウンロード・外部通信・子プロセス実行を行わない。
//! - Linux x86_64 上で `setrlimit`・Landlock・seccomp-bpf を適用する。
//!
//! ## 保証しない
//! - Windows / macOS や GPU 推論、自由対話の品質、OS カーネル脆弱性下での絶対的隔離。

pub mod framing;
pub mod inference;
pub mod model;
pub mod protocol;
pub mod sandbox;
