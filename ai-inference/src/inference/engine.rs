//! `candle_transformers::models::quantized_llama::ModelWeights` ベースの CPU 推論実装。

use candle_core::{Device, IndexOp, Tensor};
use candle_transformers::models::quantized_llama::ModelWeights;

use crate::model::{GgufBpeTokenizer, TokenizerError, VerifiedGguf};
use crate::protocol::{
    BoxRowSpacingCandidate, CandidateId, ColliderState, ErrorCode, ExplainInput, ExplainResult,
    ProposeBoxRowInput, ProposeBoxRowResult, RigidBodyState,
};

/// 既定の入力トークン上限。
pub const DEFAULT_MAX_INPUT_TOKENS: usize = 256;
/// 既定の出力トークン上限。
pub const DEFAULT_MAX_OUTPUT_TOKENS: usize = 8;

/// 推論時の入出力トークン上限。
#[derive(Debug, Clone, Copy)]
pub struct InferenceLimits {
    pub max_input_tokens: usize,
    pub max_output_tokens: usize,
}

impl Default for InferenceLimits {
    fn default() -> Self {
        Self {
            max_input_tokens: DEFAULT_MAX_INPUT_TOKENS,
            max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
        }
    }
}

/// 推論エンジン初期化エラー。
#[derive(Debug)]
pub struct EngineInitError(pub String);

impl std::fmt::Display for EngineInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "failed to initialize inference engine: {}", self.0)
    }
}

impl std::error::Error for EngineInitError {}

/// CPU 上で量子化 Llama 系 GGUF を実行する推論エンジン。
pub struct InferenceEngine {
    model: ModelWeights,
    tokenizer: GgufBpeTokenizer,
    device: Device,
    model_id: String,
    limits: InferenceLimits,
    candidate_tokens: [(CandidateId, u32); 3],
    box_row_spacing_tokens: [(BoxRowSpacingCandidate, u32); 3],
}

impl InferenceEngine {
    /// 事前検証済み GGUF から CPU 推論エンジンを構築する。
    pub fn from_verified_gguf(
        mut verified: VerifiedGguf,
        limits: InferenceLimits,
    ) -> Result<Self, EngineInitError> {
        let tokenizer = GgufBpeTokenizer::from_gguf(&verified.content.metadata)
            .map_err(|err| EngineInitError(err.to_string()))?;

        let tok_missing = single_word_token(&tokenizer, " missing")?;
        let tok_unknown = single_word_token(&tokenizer, " unknown")?;
        let tok_active = single_word_token(&tokenizer, " active")?;
        let tok_compact = single_word_token(&tokenizer, " close")?;
        let tok_balanced = single_word_token(&tokenizer, " medium")?;
        let tok_wide = single_word_token(&tokenizer, " wide")?;

        let device = Device::Cpu;
        let model = ModelWeights::from_gguf(verified.content, &mut verified.file, &device)
            .map_err(|err| EngineInitError(err.to_string()))?;

        Ok(Self {
            model,
            tokenizer,
            device,
            model_id: verified.model_id,
            limits,
            candidate_tokens: [
                (CandidateId::MissingRigidBody, tok_missing),
                (CandidateId::RigidBodyUnknown, tok_unknown),
                (CandidateId::CheckRigidBodyConstraints, tok_active),
            ],
            box_row_spacing_tokens: [
                (BoxRowSpacingCandidate::Compact, tok_compact),
                (BoxRowSpacingCandidate::Balanced, tok_balanced),
                (BoxRowSpacingCandidate::Wide, tok_wide),
            ],
        })
    }

    /// 読み込んだモデル識別子を返す。
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    /// 正規化済み `ExplainInput` に対して実重み計算を実行し、説明候補識別子を返す。
    pub fn explain(&mut self, input: ExplainInput) -> Result<ExplainResult, ErrorCode> {
        if self.limits.max_output_tokens == 0 {
            return Err(ErrorCode::OutputTokenLimitExceeded);
        }

        let prompt = build_prompt(input);
        let tokens = match self.tokenizer.encode(&prompt, self.limits.max_input_tokens) {
            Ok(ids) => ids,
            Err(TokenizerError::InputTokenLimitExceeded { .. }) => {
                return Err(ErrorCode::InputTokenLimitExceeded);
            }
            Err(_) => return Err(ErrorCode::InferenceFailed),
        };
        if tokens.is_empty() {
            return Err(ErrorCode::InferenceFailed);
        }

        self.model.clear_kv_cache();

        let input_tensor = Tensor::new(tokens.as_slice(), &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|_| ErrorCode::InferenceFailed)?;

        let logits = self
            .model
            .forward(&input_tensor, 0)
            .map_err(|_| ErrorCode::InferenceFailed)?;

        let last_logits = extract_last_logits(&logits)?;
        let candidate_id = select_best_candidate(&last_logits, &self.candidate_tokens)?;

        Ok(ExplainResult {
            candidate_id,
            model_id: self.model_id.clone(),
            input_tokens: tokens.len(),
            output_tokens: 1,
            subject: input.subject,
        })
    }

    /// 正規化済み `ProposeBoxRowInput` に対して実重み計算を実行し、許可範囲内の間隔候補を返す。
    pub fn propose_box_row(
        &mut self,
        input: ProposeBoxRowInput,
    ) -> Result<ProposeBoxRowResult, ErrorCode> {
        if self.limits.max_output_tokens == 0 {
            return Err(ErrorCode::OutputTokenLimitExceeded);
        }

        let prompt = build_box_row_prompt(input);
        let tokens = match self.tokenizer.encode(&prompt, self.limits.max_input_tokens) {
            Ok(ids) => ids,
            Err(TokenizerError::InputTokenLimitExceeded { .. }) => {
                return Err(ErrorCode::InputTokenLimitExceeded);
            }
            Err(_) => return Err(ErrorCode::InferenceFailed),
        };
        if tokens.is_empty() {
            return Err(ErrorCode::InferenceFailed);
        }

        self.model.clear_kv_cache();

        let input_tensor = Tensor::new(tokens.as_slice(), &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|_| ErrorCode::InferenceFailed)?;

        let logits = self
            .model
            .forward(&input_tensor, 0)
            .map_err(|_| ErrorCode::InferenceFailed)?;

        let last_logits = extract_last_logits(&logits)?;
        let spacing = select_best_candidate(&last_logits, &self.box_row_spacing_tokens)?;

        Ok(ProposeBoxRowResult {
            proposal_id: input.proposal_id,
            spacing,
            model_id: self.model_id.clone(),
            input_tokens: tokens.len(),
            output_tokens: 1,
        })
    }
}

/// 赤い箱 3 個配置案の固定入力から決定論的なプロンプトを構築する。
pub fn build_box_row_prompt(input: ProposeBoxRowInput) -> String {
    format!(
        "<|im_start|>user\n\
Proposal: {}\n\
Shape: box\n\
Color: red\n\
Count: 3\n\
Choose spacing style from: close, medium, wide.\n\
Reply with the single spacing word.<|im_end|>\n\
<|im_start|>assistant\n\
The spacing is",
        input.proposal_id.as_str()
    )
}

/// 固定入力から決定論的な診断プロンプトを構築する。
pub fn build_prompt(input: ExplainInput) -> String {
    let collider_desc = match input.subject.collider {
        ColliderState::Present => "present",
        ColliderState::None => "none",
        ColliderState::Unknown => "unknown",
    };
    let rb_desc = match input.subject.rigid_body {
        RigidBodyState::SelfScope => "active (attached to self)",
        RigidBodyState::Parent => "active (attached to parent)",
        RigidBodyState::None => "missing (none attached)",
        RigidBodyState::Unknown => "unknown (unconfirmed)",
    };

    format!(
        "<|im_start|>user\n\
Question: why_box_not_falling\n\
Observation:\n\
- shape: box\n\
- collider: {collider_desc}\n\
- rigid_body: {rb_desc}\n\
Reply with the single status word.<|im_end|>\n\
<|im_start|>assistant\n\
The rigid_body is"
    )
}

fn single_word_token(tokenizer: &GgufBpeTokenizer, word: &str) -> Result<u32, EngineInitError> {
    let ids = tokenizer
        .encode(word, 4)
        .map_err(|err| EngineInitError(err.to_string()))?;
    if ids.len() != 1 {
        return Err(EngineInitError(format!(
            "candidate token '{word}' did not map to a single token"
        )));
    }
    Ok(ids[0])
}

fn extract_last_logits(logits: &Tensor) -> Result<Vec<f32>, ErrorCode> {
    let dims = logits.dims();
    let vec_tensor = match dims.len() {
        1 => logits.clone(),
        2 => logits.i(0).map_err(|_| ErrorCode::InferenceFailed)?,
        3 => {
            let seq = dims[1];
            if seq == 0 {
                return Err(ErrorCode::InferenceFailed);
            }
            logits
                .i((0, seq - 1))
                .map_err(|_| ErrorCode::InferenceFailed)?
        }
        _ => return Err(ErrorCode::InferenceFailed),
    };
    vec_tensor
        .to_vec1::<f32>()
        .map_err(|_| ErrorCode::InferenceFailed)
}

fn select_best_candidate<T: Copy>(
    logits: &[f32],
    candidate_tokens: &[(T, u32); 3],
) -> Result<T, ErrorCode> {
    let mut best: Option<(T, f32)> = None;
    for &(candidate, tok_id) in candidate_tokens {
        let idx = usize::try_from(tok_id).map_err(|_| ErrorCode::InferenceFailed)?;
        let &score = logits.get(idx).ok_or(ErrorCode::InferenceFailed)?;
        if !score.is_finite() {
            return Err(ErrorCode::InferenceFailed);
        }
        match best {
            None => best = Some((candidate, score)),
            Some((_, best_score)) if score > best_score => best = Some((candidate, score)),
            _ => {}
        }
    }
    best.map(|(c, _)| c).ok_or(ErrorCode::InferenceFailed)
}
