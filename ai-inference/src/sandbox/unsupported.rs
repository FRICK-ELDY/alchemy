//! Linux x86_64 以外のターゲット向けフォールバック（fail-closed 拒否）。

use std::path::Path;

use super::config::{SandboxConfig, SandboxError};

pub fn apply_unsupported(
    _allowed_model_path: &Path,
    _config: SandboxConfig,
) -> Result<(), SandboxError> {
    Err(SandboxError(
        "s-1000 sandbox is only supported on Linux x86_64".to_string(),
    ))
}
