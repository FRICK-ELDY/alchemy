//! Isolated temporary staging and timeout-enforced Blender CLI runner (s-1157).
//!
//! # Guarantees
//! - Creates a unique per-job temporary directory and removes it unconditionally on drop.
//! - Spawns Blender with `env_clear()` + [`sanitized_blender_env`], `stdin(null)`, and
//!   `stdout/stderr(null)` so child output cannot deadlock pipes or leak paths.
//! - Enforces [`BlendBridgeConfig::timeout`], killing and reaping the child process on expiry.
//! - Validates output size against [`AssetDecodeBudget::max_input_bytes`] and GLB 2.0 header
//!   fail-closed.

#![forbid(unsafe_code)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::avatar_import::quarantine::validate_glb_header;

use super::detect::{
    build_blender_command_args, detect_blender_executable, sanitized_blender_env,
    FIXED_EXPORT_SCRIPT,
};
use super::{BlendBridgeConfig, BlendBridgeError};

static JOB_COUNTER: AtomicU64 = AtomicU64::new(1);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// RAII temporary directory guard that removes the staging directory on drop.
pub(super) struct TempStageDir {
    path: PathBuf,
}

impl TempStageDir {
    pub(super) fn create() -> Result<Self, BlendBridgeError> {
        let base = std::env::temp_dir();
        for attempt in 0..8u64 {
            let seq = JOB_COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mut hasher = blake3::Hasher::new();
            hasher.update(&pid.to_le_bytes());
            hasher.update(&seq.to_le_bytes());
            hasher.update(&nanos.to_le_bytes());
            hasher.update(&attempt.to_le_bytes());
            let hex = hasher.finalize().to_hex();
            let dir = base.join(format!("alchemy_blend_{}", &hex[..16]));
            match std::fs::create_dir(&dir) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let perms = std::fs::Permissions::from_mode(0o700);
                        if std::fs::set_permissions(&dir, perms).is_err() {
                            let _ = std::fs::remove_dir_all(&dir);
                            return Err(BlendBridgeError::StagingFailed);
                        }
                    }
                    return Ok(Self { path: dir });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(BlendBridgeError::StagingFailed),
            }
        }
        Err(BlendBridgeError::StagingFailed)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempStageDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Convert quarantined `.blend` bytes to a validated GLB 2.0 byte buffer via isolated Blender CLI.
///
/// Writes `blend_bytes` into the per-job isolated staging directory as `input.blend` so Blender
/// never re-reads the original dropped path (eliminating TOCTOU between quarantine and execution).
pub fn blend_to_normalized_glb(
    blend_bytes: &[u8],
    budget: &AssetDecodeBudget,
    config: &BlendBridgeConfig,
) -> Result<Vec<u8>, BlendBridgeError> {
    let blender_exe = detect_blender_executable(config.blender_executable.as_deref())
        .ok_or(BlendBridgeError::BlenderNotFound)?;

    let stage = TempStageDir::create()?;
    let input_blend = stage.path().join("input.blend");
    let script_path = stage.path().join("export_glb.py");
    let output_glb = stage.path().join("output.glb");
    std::fs::write(&input_blend, blend_bytes).map_err(|_| BlendBridgeError::StagingFailed)?;
    std::fs::write(&script_path, FIXED_EXPORT_SCRIPT)
        .map_err(|_| BlendBridgeError::StagingFailed)?;

    let args = build_blender_command_args(&script_path, &input_blend, &output_glb);
    let env = sanitized_blender_env(stage.path());

    let mut cmd = Command::new(&blender_exe);
    cmd.args(&args)
        .env_clear()
        .envs(env)
        .current_dir(stage.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    run_child_with_timeout(&mut cmd, config.timeout)?;
    read_and_validate_glb_output(&output_glb, budget.max_input_bytes)
}

pub(super) fn run_child_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<(), BlendBridgeError> {
    let mut child = cmd.spawn().map_err(|_| BlendBridgeError::SpawnFailed)?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(BlendBridgeError::ConversionFailed {
                    exit_code: status.code(),
                });
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(BlendBridgeError::TimedOut {
                        timeout_secs: timeout.as_secs().max(1),
                    });
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(BlendBridgeError::ConversionFailed { exit_code: None });
            }
        }
    }
}

pub(super) fn read_and_validate_glb_output(
    output_glb: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BlendBridgeError> {
    let meta = std::fs::symlink_metadata(output_glb).map_err(|_| BlendBridgeError::EmptyOutput)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(BlendBridgeError::InvalidGlbOutput);
    }
    let declared_len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    if declared_len == 0 {
        return Err(BlendBridgeError::EmptyOutput);
    }
    if declared_len > max_bytes {
        return Err(BlendBridgeError::OutputTooLarge {
            bytes: declared_len,
            max_bytes,
        });
    }

    let file = std::fs::File::open(output_glb).map_err(|_| BlendBridgeError::EmptyOutput)?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut buf = Vec::new();
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|_| BlendBridgeError::EmptyOutput)?;
    if buf.is_empty() {
        return Err(BlendBridgeError::EmptyOutput);
    }
    if buf.len() > max_bytes {
        return Err(BlendBridgeError::OutputTooLarge {
            bytes: buf.len(),
            max_bytes,
        });
    }
    validate_glb_header(&buf).map_err(|_| BlendBridgeError::InvalidGlbOutput)?;
    Ok(buf)
}
