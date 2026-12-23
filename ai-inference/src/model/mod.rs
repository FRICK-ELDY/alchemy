//! 承認済みローカル GGUF モデルの検証・読み込みと Pure Rust BPE 語彙処理。
//!
//! ## 保証する
//! - 実行時ダウンロードを行わず、指定された単一ローカルファイルのみを対象にする。
//! - シンボリックリンク・特殊ファイル・0 バイト・上限超過・SHA-256 不一致・
//!   想定外フォーマット/アーキテクチャ・実行コード要求メタデータをロード前に拒否する。
//! - GGUF 内蔵語彙のみから Pure Rust の GPT-2 ByteLevel BPE エンコーダを構築し、
//!   入力トークン上限超過を推論前に拒否する。
//!
//! ## 保証しない
//! - 外部ネットワークからのモデル取得や自動探索。
//! - `llama` 以外のモデルアーキテクチャや付属スクリプトの実行。

mod tokenizer;
mod verify;

pub use tokenizer::{GgufBpeTokenizer, TokenizerError};
pub use verify::{
    DEFAULT_MAX_MODEL_BYTES, ModelSpec, ModelVerifyError, VerifiedGguf, verify_and_open_gguf,
};
