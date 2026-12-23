//! `candle` CPU によるローカル量子化 GGUF 推論エンジン。
//!
//! ## 保証する
//! - CPU のみ（`Device::Cpu`）で承認済み GGUF 重みを使った実際の順伝播計算を実行する。
//! - 入力トークン上限・出力トークン上限を推論前に検査し、超過時はエラーコードで拒否する。
//! - 出力は許可された説明候補識別子（`CandidateId`）に制約し、自由実行命令を返さない。
//!
//! ## 保証しない
//! - GPU 推論や自由対話の品質。

mod engine;

pub use engine::{
    DEFAULT_MAX_INPUT_TOKENS, DEFAULT_MAX_OUTPUT_TOKENS, InferenceEngine, InferenceLimits,
    build_box_row_prompt, build_prompt,
};
