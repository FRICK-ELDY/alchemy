//! GGUF モデルの事前検証（サイズ上限・SHA-256・メタデータ安全検査）。

use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::PathBuf;

use candle_core::quantized::gguf_file;
use sha2::{Digest, Sha256};

/// 既定のモデルファイル上限（128 MiB）。
pub const DEFAULT_MAX_MODEL_BYTES: u64 = 128 * 1024 * 1024;

/// 実行コード要求・外部スクリプト混入を示す禁止メタデータキー断片（小文字照合）。
const FORBIDDEN_METADATA_KEY_FRAGMENTS: &[&str] = &[
    "auto_map",
    "custom_code",
    "trust_remote_code",
    "python",
    "script",
];

/// 承認済みモデルの検証仕様。
#[derive(Debug, Clone)]
pub struct ModelSpec {
    pub path: PathBuf,
    pub expected_sha256: String,
    pub max_bytes: u64,
}

/// モデル検証・読み込みエラー。
#[derive(Debug)]
pub enum ModelVerifyError {
    InvalidExpectedDigest,
    MissingOrUnreadable(String),
    NotRegularFile,
    EmptyFile,
    SizeLimitExceeded { actual: u64, max: u64 },
    DigestMismatch { expected: String, actual: String },
    InvalidGgufFormat(String),
    UnsupportedArchitecture(String),
    ForbiddenMetadataKey(String),
    MissingVocabulary,
}

impl std::fmt::Display for ModelVerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidExpectedDigest => {
                write!(f, "expected SHA-256 must be 64 lowercase hex characters")
            }
            Self::MissingOrUnreadable(msg) => write!(f, "model file unreadable: {msg}"),
            Self::NotRegularFile => {
                write!(f, "model path must be a regular file (not symlink/dir)")
            }
            Self::EmptyFile => write!(f, "model file is empty"),
            Self::SizeLimitExceeded { actual, max } => {
                write!(f, "model size {actual} bytes exceeds limit {max} bytes")
            }
            Self::DigestMismatch { expected, actual } => {
                write!(
                    f,
                    "model SHA-256 mismatch (expected {expected}, got {actual})"
                )
            }
            Self::InvalidGgufFormat(msg) => write!(f, "invalid GGUF format: {msg}"),
            Self::UnsupportedArchitecture(arch) => {
                write!(f, "unsupported model architecture: {arch}")
            }
            Self::ForbiddenMetadataKey(key) => {
                write!(
                    f,
                    "model contains forbidden executable/code metadata key: {key}"
                )
            }
            Self::MissingVocabulary => write!(f, "GGUF model is missing tokenizer.ggml.tokens"),
        }
    }
}

impl std::error::Error for ModelVerifyError {}

/// 事前検証を通過した GGUF ファイルとメタデータ。
pub struct VerifiedGguf {
    pub file: File,
    pub content: gguf_file::Content,
    pub model_id: String,
    pub file_size: u64,
    pub sha256_hex: String,
}

/// モデルファイルを厳格検証し、GGUF ヘッダを読み込んだ状態で返す。
pub fn verify_and_open_gguf(spec: &ModelSpec) -> Result<VerifiedGguf, ModelVerifyError> {
    if !is_valid_sha256_hex(&spec.expected_sha256) {
        return Err(ModelVerifyError::InvalidExpectedDigest);
    }

    let meta = fs::symlink_metadata(&spec.path)
        .map_err(|err| ModelVerifyError::MissingOrUnreadable(err.to_string()))?;

    if !meta.file_type().is_file() {
        return Err(ModelVerifyError::NotRegularFile);
    }

    let file_size = meta.len();
    if file_size == 0 {
        return Err(ModelVerifyError::EmptyFile);
    }
    if file_size > spec.max_bytes {
        return Err(ModelVerifyError::SizeLimitExceeded {
            actual: file_size,
            max: spec.max_bytes,
        });
    }

    let mut file = File::open(&spec.path)
        .map_err(|err| ModelVerifyError::MissingOrUnreadable(err.to_string()))?;

    // オープン後の実ファイル記述子でもサイズ上限・空ファイルを再確認し、TOCTOU による巨大読込を防ぐ。
    let open_meta = file
        .metadata()
        .map_err(|err| ModelVerifyError::MissingOrUnreadable(err.to_string()))?;
    if !open_meta.is_file() {
        return Err(ModelVerifyError::NotRegularFile);
    }
    let open_size = open_meta.len();
    if open_size == 0 {
        return Err(ModelVerifyError::EmptyFile);
    }
    if open_size > spec.max_bytes {
        return Err(ModelVerifyError::SizeLimitExceeded {
            actual: open_size,
            max: spec.max_bytes,
        });
    }

    let actual_hex = compute_sha256_bounded(&mut file, spec.max_bytes)?;
    if actual_hex != spec.expected_sha256 {
        return Err(ModelVerifyError::DigestMismatch {
            expected: spec.expected_sha256.clone(),
            actual: actual_hex,
        });
    }

    file.seek(SeekFrom::Start(0))
        .map_err(|err| ModelVerifyError::MissingOrUnreadable(err.to_string()))?;

    let mut reader = BufReader::new(&mut file);
    let content = gguf_file::Content::read(&mut reader)
        .map_err(|err| ModelVerifyError::InvalidGgufFormat(err.to_string()))?;

    validate_gguf_metadata(&content)?;

    let model_id = content
        .metadata
        .get("general.name")
        .and_then(|v| v.to_string().ok())
        .cloned()
        .unwrap_or_else(|| "approved-llama-gguf".to_string());

    Ok(VerifiedGguf {
        file,
        content,
        model_id,
        file_size: open_size,
        sha256_hex: actual_hex,
    })
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn compute_sha256_bounded(file: &mut File, max_bytes: u64) -> Result<String, ModelVerifyError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;

    loop {
        let n = file
            .read(&mut buf)
            .map_err(|err| ModelVerifyError::MissingOrUnreadable(err.to_string()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(ModelVerifyError::SizeLimitExceeded {
                actual: total,
                max: max_bytes,
            });
        }
        hasher.update(&buf[..n]);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

fn validate_gguf_metadata(content: &gguf_file::Content) -> Result<(), ModelVerifyError> {
    for key in content.metadata.keys() {
        let lower = key.to_ascii_lowercase();
        for forbidden in FORBIDDEN_METADATA_KEY_FRAGMENTS {
            if lower.contains(forbidden) {
                return Err(ModelVerifyError::ForbiddenMetadataKey(key.clone()));
            }
        }
    }

    let arch = content
        .metadata
        .get("general.architecture")
        .and_then(|v| v.to_string().ok())
        .map(String::as_str)
        .unwrap_or("");
    if arch != "llama" {
        return Err(ModelVerifyError::UnsupportedArchitecture(arch.to_string()));
    }

    let has_tokens = content
        .metadata
        .get("tokenizer.ggml.tokens")
        .and_then(|v| v.to_vec().ok())
        .is_some_and(|v| !v.is_empty());
    if !has_tokens {
        return Err(ModelVerifyError::MissingVocabulary);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("ai_inference_test_{name}_{nanos}.gguf"))
    }

    fn sha256_bytes(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    fn build_minimal_gguf(arch: &str, extra_kv: Option<(&str, &str)>) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes()); // version 3
        out.extend_from_slice(&0u64.to_le_bytes()); // tensor_count = 0
        let kv_count: u64 = if extra_kv.is_some() { 3 } else { 2 };
        out.extend_from_slice(&kv_count.to_le_bytes());

        let write_str = |buf: &mut Vec<u8>, s: &str| {
            buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        };

        // 1. general.architecture (type 8 = string)
        write_str(&mut out, "general.architecture");
        out.extend_from_slice(&8u32.to_le_bytes());
        write_str(&mut out, arch);

        // 2. tokenizer.ggml.tokens (type 9 = array of type 8 string, len 1)
        write_str(&mut out, "tokenizer.ggml.tokens");
        out.extend_from_slice(&9u32.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&1u64.to_le_bytes());
        write_str(&mut out, "hello");

        if let Some((k, v)) = extra_kv {
            write_str(&mut out, k);
            out.extend_from_slice(&8u32.to_le_bytes());
            write_str(&mut out, v);
        }

        out
    }

    #[test]
    fn rejects_missing_empty_oversize_and_digest_mismatch() -> Result<(), std::io::Error> {
        let missing = temp_path("missing");
        let err = verify_and_open_gguf(&ModelSpec {
            path: missing,
            expected_sha256: "0".repeat(64),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        assert!(matches!(err, Err(ModelVerifyError::MissingOrUnreadable(_))));

        let empty_path = temp_path("empty");
        File::create(&empty_path)?;
        let err = verify_and_open_gguf(&ModelSpec {
            path: empty_path.clone(),
            expected_sha256: sha256_bytes(b""),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        let _ = fs::remove_file(&empty_path);
        assert!(matches!(err, Err(ModelVerifyError::EmptyFile)));

        let data = b"not a gguf file";
        let path = temp_path("bad_digest");
        {
            let mut f = File::create(&path)?;
            f.write_all(data)?;
        }

        let err_size = verify_and_open_gguf(&ModelSpec {
            path: path.clone(),
            expected_sha256: sha256_bytes(data),
            max_bytes: 4,
        });
        assert!(matches!(
            err_size,
            Err(ModelVerifyError::SizeLimitExceeded { .. })
        ));

        let err_digest = verify_and_open_gguf(&ModelSpec {
            path: path.clone(),
            expected_sha256: "a".repeat(64),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        assert!(matches!(
            err_digest,
            Err(ModelVerifyError::DigestMismatch { .. })
        ));

        let err_format = verify_and_open_gguf(&ModelSpec {
            path: path.clone(),
            expected_sha256: sha256_bytes(data),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        let _ = fs::remove_file(&path);
        assert!(matches!(
            err_format,
            Err(ModelVerifyError::InvalidGgufFormat(_))
        ));
        Ok(())
    }

    #[test]
    fn rejects_unsupported_arch_and_forbidden_code_metadata() -> Result<(), std::io::Error> {
        let bad_arch_bytes = build_minimal_gguf("unknown_arch", None);
        let p1 = temp_path("bad_arch");
        fs::write(&p1, &bad_arch_bytes)?;
        let res1 = verify_and_open_gguf(&ModelSpec {
            path: p1.clone(),
            expected_sha256: sha256_bytes(&bad_arch_bytes),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        let _ = fs::remove_file(&p1);
        assert!(matches!(
            res1,
            Err(ModelVerifyError::UnsupportedArchitecture(_))
        ));

        let code_meta_bytes = build_minimal_gguf("llama", Some(("general.auto_map", "evil.py")));
        let p2 = temp_path("forbidden_meta");
        fs::write(&p2, &code_meta_bytes)?;
        let res2 = verify_and_open_gguf(&ModelSpec {
            path: p2.clone(),
            expected_sha256: sha256_bytes(&code_meta_bytes),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        let _ = fs::remove_file(&p2);
        assert!(matches!(
            res2,
            Err(ModelVerifyError::ForbiddenMetadataKey(_))
        ));

        let ok_bytes = build_minimal_gguf("llama", None);
        let p3 = temp_path("valid_minimal");
        fs::write(&p3, &ok_bytes)?;
        let res3 = verify_and_open_gguf(&ModelSpec {
            path: p3.clone(),
            expected_sha256: sha256_bytes(&ok_bytes),
            max_bytes: DEFAULT_MAX_MODEL_BYTES,
        });
        let _ = fs::remove_file(&p3);
        assert!(res3.is_ok());
        Ok(())
    }
}
