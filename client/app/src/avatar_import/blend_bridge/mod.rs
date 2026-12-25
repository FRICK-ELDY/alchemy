//! Isolated local Blender CLI `.blend` → GLB 2.0 conversion bridge (s-1157).
//!
//! # Guarantees
//! - Always launches Blender with `--background --factory-startup --disable-autoexec
//!   --python-exit-code 1` so embedded `.blend` auto-run Python scripts can never execute.
//! - Uses only the fixed bundled export script ([`FIXED_EXPORT_SCRIPT`]); never executes
//!   user-supplied scripts.
//! - Sanitizes child process environment variables (`env_clear()` + minimal OS runtime allowlist)
//!   so parent credentials, JWTs, or Alchemy secrets never leak to Blender.
//! - Enforces a hard wall-clock timeout (default 60s), killing and reaping the child on expiry.
//! - Enforces [`crate::asset_decode_budget::AssetDecodeBudget`] on the output GLB, validates the
//!   GLB 2.0 header, and removes the temporary staging directory via RAII drop on all paths.
//! - Returns a clear user-facing guidance error when Blender is not installed instead of crashing.
//! - Never leaks local filesystem full paths or secrets in returned error messages.
//!
//! # Non-guarantees
//! - Bundling Blender binaries with Alchemy.
//! - Remote/cloud `.blend` conversion or executing custom `.blend` Python scripts.

#![forbid(unsafe_code)]

mod detect;
mod runner;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use detect::BLENDER_PATH_ENV_VAR;
#[cfg(test)]
pub use detect::{build_blender_command_args, sanitized_blender_env, FIXED_EXPORT_SCRIPT};
pub use runner::blend_to_normalized_glb;

/// Default hard wall-clock timeout for local Blender CLI `.blend` conversion.
pub const DEFAULT_BLEND_TIMEOUT: Duration = Duration::from_secs(60);

/// Configuration for the local Blender CLI bridge.
#[derive(Clone, Debug)]
pub struct BlendBridgeConfig {
    /// Optional explicit path to the Blender executable (overrides auto-detection).
    pub blender_executable: Option<PathBuf>,
    /// Hard wall-clock timeout after which the child process is killed and reaped.
    pub timeout: Duration,
}

impl Default for BlendBridgeConfig {
    fn default() -> Self {
        Self {
            blender_executable: None,
            timeout: DEFAULT_BLEND_TIMEOUT,
        }
    }
}

/// Fail-closed `.blend` conversion bridge error (guaranteed free of full paths and secrets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlendBridgeError {
    BlenderNotFound,
    StagingFailed,
    SpawnFailed,
    TimedOut { timeout_secs: u64 },
    ConversionFailed { exit_code: Option<i32> },
    EmptyOutput,
    OutputTooLarge { bytes: usize, max_bytes: usize },
    InvalidGlbOutput,
}

impl fmt::Display for BlendBridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlenderNotFound => write!(
                f,
                "Blender CLI not found — install Blender or set {BLENDER_PATH_ENV_VAR} to import .blend files"
            ),
            Self::StagingFailed => {
                write!(f, "failed to prepare isolated temporary directory for .blend conversion")
            }
            Self::SpawnFailed => write!(f, "failed to launch local Blender CLI process"),
            Self::TimedOut { timeout_secs } => write!(
                f,
                ".blend conversion timed out after {timeout_secs}s and was terminated"
            ),
            Self::ConversionFailed { exit_code: Some(c) } => {
                write!(f, "Blender CLI failed to export .blend to GLB (exit code {c})")
            }
            Self::ConversionFailed { exit_code: None } => {
                write!(f, "Blender CLI terminated abnormally while exporting .blend")
            }
            Self::EmptyOutput => write!(f, "Blender CLI produced an empty GLB output"),
            Self::OutputTooLarge { bytes, max_bytes } => write!(
                f,
                "converted .blend GLB ({:.1} MiB) exceeds limit ({:.1} MiB)",
                *bytes as f64 / (1024.0 * 1024.0),
                *max_bytes as f64 / (1024.0 * 1024.0),
            ),
            Self::InvalidGlbOutput => {
                write!(f, "Blender CLI output is not a valid GLB 2.0 binary")
            }
        }
    }
}

impl std::error::Error for BlendBridgeError {}
