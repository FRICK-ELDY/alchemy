//! サンドボックス設定・エラー型とターゲット別ディスパッチ。

use std::path::Path;

/// サンドボックス適用時のエラー。
#[derive(Debug)]
pub struct SandboxError(pub String);

impl std::fmt::Display for SandboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sandbox enforcement failed: {}", self.0)
    }
}

impl std::error::Error for SandboxError {}

/// サンドボックス設定。
#[derive(Debug, Clone, Copy)]
pub struct SandboxConfig {
    /// 仮想アドレス空間上限（バイト）。現行ハードリミット以下にクランプして適用する。
    pub max_address_space_bytes: u64,
    /// オープン可能なファイル記述子数の上限。現行ハードリミット以下にクランプして適用する。
    pub max_open_files: u64,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            max_address_space_bytes: 4 * 1024 * 1024 * 1024, // 4 GiB
            max_open_files: 64,
        }
    }
}

/// 許可したモデルファイル 1 件の読取のみを残し、FS・ネットワーク・exec をカーネルで遮断する。
pub fn apply_sandbox(allowed_model_path: &Path, config: SandboxConfig) -> Result<(), SandboxError> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        super::linux::apply_linux_sandbox(allowed_model_path, config)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        super::unsupported::apply_unsupported(allowed_model_path, config)
    }
}
