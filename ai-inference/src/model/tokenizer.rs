//! GGUF 内蔵語彙のみから構築する Pure Rust の GPT-2 ByteLevel BPE トークナイザー。

use std::collections::HashMap;

use candle_core::quantized::gguf_file::Value;

/// トークナイザー構築・エンコードエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum TokenizerError {
    MissingTokens,
    InvalidTokenEntry,
    InputTokenLimitExceeded { actual: usize, max: usize },
    UnknownByteSymbol(String),
}

impl std::fmt::Display for TokenizerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingTokens => write!(f, "GGUF missing tokenizer.ggml.tokens"),
            Self::InvalidTokenEntry => write!(f, "GGUF token table contains non-string entry"),
            Self::InputTokenLimitExceeded { actual, max } => {
                write!(f, "input token count {actual} exceeds limit {max}")
            }
            Self::UnknownByteSymbol(sym) => write!(f, "unmapped BPE symbol: {sym}"),
        }
    }
}

impl std::error::Error for TokenizerError {}

/// GGUF メタデータから構築された ByteLevel BPE トークナイザー。
#[derive(Debug)]
pub struct GgufBpeTokenizer {
    vocab: HashMap<String, u32>,
    /// `"left\0right"` 形式のキーで BPE マージ順位を引く（ホットパスでの毎ペア clone を排除）。
    merges: HashMap<String, usize>,
    byte_encoder: [char; 256],
    special_tokens: Vec<(String, u32)>,
    eos_token_id: Option<u32>,
}

impl GgufBpeTokenizer {
    /// GGUF メタデータマップからトークナイザーを構築する。
    pub fn from_gguf(metadata: &HashMap<String, Value>) -> Result<Self, TokenizerError> {
        let raw_tokens = metadata
            .get("tokenizer.ggml.tokens")
            .and_then(|v| v.to_vec().ok())
            .ok_or(TokenizerError::MissingTokens)?;

        let mut vocab = HashMap::with_capacity(raw_tokens.len());
        let mut special_tokens = Vec::new();

        for (idx, val) in raw_tokens.iter().enumerate() {
            let s = val
                .to_string()
                .map_err(|_| TokenizerError::InvalidTokenEntry)?
                .clone();
            let id = u32::try_from(idx).map_err(|_| TokenizerError::InvalidTokenEntry)?;
            if s.starts_with("<|") && s.ends_with("|>") {
                special_tokens.push((s.clone(), id));
            }
            vocab.insert(s, id);
        }

        // 長い特殊トークンを優先一致させる。
        special_tokens.sort_by_key(|a| std::cmp::Reverse(a.0.len()));

        let mut merges = HashMap::new();
        if let Some(raw_merges) = metadata
            .get("tokenizer.ggml.merges")
            .and_then(|v| v.to_vec().ok())
        {
            merges.reserve(raw_merges.len());
            for (rank, val) in raw_merges.iter().enumerate() {
                if let Ok(line) = val.to_string()
                    && let Some((left, right)) = line.split_once(' ')
                {
                    let mut key = String::with_capacity(left.len() + 1 + right.len());
                    key.push_str(left);
                    key.push('\0');
                    key.push_str(right);
                    merges.insert(key, rank);
                }
            }
        }

        let eos_token_id = metadata
            .get("tokenizer.ggml.eos_token_id")
            .and_then(|v| v.to_u32().ok());

        Ok(Self {
            vocab,
            merges,
            byte_encoder: build_gpt2_byte_encoder(),
            special_tokens,
            eos_token_id,
        })
    }

    /// 語彙内の完全一致トークン ID を返す。
    pub fn token_id(&self, token: &str) -> Option<u32> {
        self.vocab.get(token).copied()
    }

    /// EOS トークン ID（存在する場合）。
    pub fn eos_token_id(&self) -> Option<u32> {
        self.eos_token_id
    }

    /// テキストをトークン ID 列へエンコードする。`max_tokens` を超えた時点で即拒否する。
    pub fn encode(&self, text: &str, max_tokens: usize) -> Result<Vec<u32>, TokenizerError> {
        let mut out = Vec::new();
        let mut rest = text;

        while !rest.is_empty() {
            if let Some((tok_str, tok_id)) = self
                .special_tokens
                .iter()
                .find(|(s, _)| rest.starts_with(s.as_str()))
            {
                out.push(*tok_id);
                if out.len() > max_tokens {
                    return Err(TokenizerError::InputTokenLimitExceeded {
                        actual: out.len(),
                        max: max_tokens,
                    });
                }
                rest = &rest[tok_str.len()..];
                continue;
            }

            let next_special = self
                .special_tokens
                .iter()
                .filter_map(|(s, _)| rest.find(s.as_str()))
                .min()
                .unwrap_or(rest.len());

            let plain = &rest[..next_special];
            self.encode_plain_segment(plain, max_tokens, &mut out)?;
            rest = &rest[next_special..];
        }

        Ok(out)
    }

    fn encode_plain_segment(
        &self,
        segment: &str,
        max_tokens: usize,
        out: &mut Vec<u32>,
    ) -> Result<(), TokenizerError> {
        let mut pair_buf = String::with_capacity(32);
        for chunk in pretokenize_chunks(segment) {
            let mut symbols: Vec<String> = chunk
                .as_bytes()
                .iter()
                .map(|&b| self.byte_encoder[usize::from(b)].to_string())
                .collect();

            if !self.merges.is_empty() && symbols.len() > 1 {
                loop {
                    let mut best_rank = usize::MAX;
                    let mut best_idx = None;

                    for i in 0..symbols.len().saturating_sub(1) {
                        pair_buf.clear();
                        pair_buf.push_str(&symbols[i]);
                        pair_buf.push('\0');
                        pair_buf.push_str(&symbols[i + 1]);
                        if let Some(&rank) = self.merges.get(pair_buf.as_str())
                            && rank < best_rank
                        {
                            best_rank = rank;
                            best_idx = Some(i);
                        }
                    }

                    let Some(idx) = best_idx else {
                        break;
                    };

                    let right = symbols.remove(idx + 1);
                    symbols[idx].push_str(&right);
                    if symbols.len() < 2 {
                        break;
                    }
                }
            }

            for sym in symbols {
                let id = self
                    .vocab
                    .get(&sym)
                    .copied()
                    .ok_or(TokenizerError::UnknownByteSymbol(sym))?;
                out.push(id);
                if out.len() > max_tokens {
                    return Err(TokenizerError::InputTokenLimitExceeded {
                        actual: out.len(),
                        max: max_tokens,
                    });
                }
            }
        }
        Ok(())
    }
}

/// 空白・改行・単語境界で素直にチャンク分割する（GPT-2 / SmolLM 互換の軽量分割）。
fn pretokenize_chunks(s: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let start = i;
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            i += 1;
            chunks.push(&s[start..i]);
            continue;
        }
        if bytes[i] == b' ' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            chunks.push(&s[start..i]);
            continue;
        }
        if bytes[i].is_ascii_alphanumeric() {
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            chunks.push(&s[start..i]);
            continue;
        }
        // 記号・非 ASCII は 1 文字単位で進める。
        let ch_len = s[start..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        chunks.push(&s[start..i]);
    }

    chunks
}

/// GPT-2 標準の 256 バイト→Unicode 文字テーブルを構築する。
fn build_gpt2_byte_encoder() -> [char; 256] {
    let mut table = ['\0'; 256];
    let mut assigned = [false; 256];

    for b in (b'!'..=b'~').chain(0xA1u8..=0xACu8).chain(0xAEu8..=0xFFu8) {
        table[usize::from(b)] = char::from(b);
        assigned[usize::from(b)] = true;
    }

    let mut extra: u32 = 0;
    for b in 0u8..=255u8 {
        if !assigned[usize::from(b)] {
            let code = 256 + extra;
            table[usize::from(b)] = char::from_u32(code).unwrap_or('?');
            extra += 1;
        }
    }

    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_input_token_limit() -> Result<(), TokenizerError> {
        let mut meta = HashMap::new();
        meta.insert(
            "tokenizer.ggml.tokens".to_string(),
            Value::Array(vec![
                Value::String("a".to_string()),
                Value::String("b".to_string()),
                Value::String("ab".to_string()),
                Value::String("<|im_start|>".to_string()),
            ]),
        );
        meta.insert(
            "tokenizer.ggml.merges".to_string(),
            Value::Array(vec![Value::String("a b".to_string())]),
        );

        let tok = GgufBpeTokenizer::from_gguf(&meta)?;
        let ids = tok.encode("<|im_start|>ab", 4)?;
        assert_eq!(ids, vec![3, 2]);

        let err = tok.encode("<|im_start|>ab", 1);
        assert!(matches!(
            err,
            Err(TokenizerError::InputTokenLimitExceeded { .. })
        ));
        Ok(())
    }
}
