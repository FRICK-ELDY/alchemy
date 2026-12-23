//! `ai-inference` 単体バイナリ エントリポイント。
//!
//! stdout は 4 バイト長さ付き JSON フレーム専用とし、診断ログはすべて stderr へ出力する。

use std::io::{self, BufReader, BufWriter};
use std::path::PathBuf;
use std::process::ExitCode;

use ai_inference::framing::{DEFAULT_MAX_FRAME_BYTES, FrameError, read_frame, write_frame};
use ai_inference::inference::{
    DEFAULT_MAX_INPUT_TOKENS, DEFAULT_MAX_OUTPUT_TOKENS, InferenceEngine, InferenceLimits,
};
use ai_inference::model::{DEFAULT_MAX_MODEL_BYTES, ModelSpec, verify_and_open_gguf};
use ai_inference::protocol::{
    InferenceRequest, decode_request, encode_error_response, encode_explain_response,
    encode_propose_box_row_response,
};
use ai_inference::sandbox::{SandboxConfig, apply_sandbox};

struct CliConfig {
    model_path: PathBuf,
    expected_sha256: String,
    max_model_bytes: u64,
    max_frame_bytes: usize,
    max_input_tokens: usize,
    max_output_tokens: usize,
    max_address_space_bytes: u64,
}

fn main() -> ExitCode {
    let config = match parse_args(std::env::args().skip(1)) {
        Ok(cfg) => cfg,
        Err(msg) => {
            eprintln!("ai-inference: invalid arguments: {msg}");
            return ExitCode::from(2);
        }
    };

    // モデル読み込みより前に OS サンドボックスを適用し、GGUF パーサ自体を制限下で動かす。
    let sandbox_cfg = SandboxConfig {
        max_address_space_bytes: config.max_address_space_bytes,
        ..SandboxConfig::default()
    };
    if let Err(err) = apply_sandbox(&config.model_path, sandbox_cfg) {
        eprintln!("ai-inference: {err}");
        return ExitCode::from(3);
    }

    let model_spec = ModelSpec {
        path: config.model_path,
        expected_sha256: config.expected_sha256,
        max_bytes: config.max_model_bytes,
    };

    let verified = match verify_and_open_gguf(&model_spec) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("ai-inference: model verification failed: {err}");
            return ExitCode::from(4);
        }
    };

    let limits = InferenceLimits {
        max_input_tokens: config.max_input_tokens,
        max_output_tokens: config.max_output_tokens,
    };

    let mut engine = match InferenceEngine::from_verified_gguf(verified, limits) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("ai-inference: {err}");
            return ExitCode::from(5);
        }
    };

    eprintln!("ai-inference: ready model_id={}", engine.model_id());

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    loop {
        let frame = match read_frame(&mut reader, config.max_frame_bytes) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return ExitCode::SUCCESS,
            Err(
                FrameError::EmptyFrame
                | FrameError::FrameTooLarge { .. }
                | FrameError::TruncatedFrame,
            ) => {
                eprintln!("ai-inference: unrecoverable frame boundary error");
                return ExitCode::from(1);
            }
            Err(FrameError::Io(err)) => {
                eprintln!("ai-inference: stdin I/O error: {err}");
                return ExitCode::from(1);
            }
        };

        let response_bytes = match decode_request(&frame) {
            Ok(InferenceRequest::Explain(input)) => match engine.explain(input) {
                Ok(result) => match encode_explain_response(&result) {
                    Ok(bytes) => bytes,
                    Err(code) => encode_error_response(code),
                },
                Err(code) => encode_error_response(code),
            },
            Ok(InferenceRequest::ProposeBoxRow(input)) => match engine.propose_box_row(input) {
                Ok(result) => match encode_propose_box_row_response(&result) {
                    Ok(bytes) => bytes,
                    Err(code) => encode_error_response(code),
                },
                Err(code) => encode_error_response(code),
            },
            Err(code) => encode_error_response(code),
        };

        if let Err(err) = write_frame(&mut writer, &response_bytes, config.max_frame_bytes) {
            eprintln!("ai-inference: stdout frame write failed: {err}");
            return ExitCode::from(1);
        }
    }
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<CliConfig, String> {
    let mut model_path: Option<PathBuf> = None;
    let mut expected_sha256: Option<String> = None;
    let mut max_model_bytes = DEFAULT_MAX_MODEL_BYTES;
    let mut max_frame_bytes = DEFAULT_MAX_FRAME_BYTES;
    let mut max_input_tokens = DEFAULT_MAX_INPUT_TOKENS;
    let mut max_output_tokens = DEFAULT_MAX_OUTPUT_TOKENS;
    let mut max_address_space_bytes = SandboxConfig::default().max_address_space_bytes;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model-path" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --model-path".to_string())?;
                model_path = Some(PathBuf::from(val));
            }
            "--expected-sha256" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --expected-sha256".to_string())?;
                expected_sha256 = Some(val);
            }
            "--max-model-bytes" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --max-model-bytes".to_string())?;
                max_model_bytes = val
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-model-bytes".to_string())?;
                if max_model_bytes == 0 {
                    return Err("--max-model-bytes must be > 0".to_string());
                }
            }
            "--max-frame-bytes" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --max-frame-bytes".to_string())?;
                max_frame_bytes = val
                    .parse::<usize>()
                    .map_err(|_| "invalid --max-frame-bytes".to_string())?;
                if max_frame_bytes == 0 {
                    return Err("--max-frame-bytes must be > 0".to_string());
                }
            }
            "--max-input-tokens" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --max-input-tokens".to_string())?;
                max_input_tokens = val
                    .parse::<usize>()
                    .map_err(|_| "invalid --max-input-tokens".to_string())?;
            }
            "--max-output-tokens" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --max-output-tokens".to_string())?;
                max_output_tokens = val
                    .parse::<usize>()
                    .map_err(|_| "invalid --max-output-tokens".to_string())?;
            }
            "--max-address-space-bytes" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing value for --max-address-space-bytes".to_string())?;
                max_address_space_bytes = val
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-address-space-bytes".to_string())?;
                if max_address_space_bytes == 0 {
                    return Err("--max-address-space-bytes must be > 0".to_string());
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let model_path = model_path.ok_or_else(|| "--model-path is required".to_string())?;
    let expected_sha256 =
        expected_sha256.ok_or_else(|| "--expected-sha256 is required".to_string())?;

    Ok(CliConfig {
        model_path,
        expected_sha256,
        max_model_bytes,
        max_frame_bytes,
        max_input_tokens,
        max_output_tokens,
        max_address_space_bytes,
    })
}
