//! Unit tests for isolated local Blender CLI `.blend` conversion bridge (s-1157).

#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::runner::{read_and_validate_glb_output, run_child_with_timeout, TempStageDir};
use super::{
    blend_to_normalized_glb, build_blender_command_args, sanitized_blender_env, BlendBridgeConfig,
    BlendBridgeError, BLENDER_PATH_ENV_VAR, FIXED_EXPORT_SCRIPT,
};

#[test]
fn blender_command_args_enforce_autoexec_disabled_and_factory_startup() {
    let args = build_blender_command_args(
        Path::new("/tmp/export_glb.py"),
        Path::new("/tmp/in.blend"),
        Path::new("/tmp/out.glb"),
    );
    let strs: Vec<String> = args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        strs,
        vec![
            "--background",
            "--factory-startup",
            "--disable-autoexec",
            "--python-exit-code",
            "1",
            "--python",
            "/tmp/export_glb.py",
            "--",
            "/tmp/in.blend",
            "/tmp/out.glb",
        ]
    );
    assert!(FIXED_EXPORT_SCRIPT.contains("use_scripts=False"));
    assert!(FIXED_EXPORT_SCRIPT.contains("export_format=\"GLB\""));
}

#[test]
fn sanitized_env_excludes_secrets_and_pins_temp_dirs() {
    let temp_dir = Path::new("/tmp/alchemy_isolated_stage");
    let env = sanitized_blender_env(temp_dir);
    let keys: Vec<&OsStr> = env.iter().map(|(k, _)| k.as_os_str()).collect();
    assert!(keys.contains(&OsStr::new("TMP")));
    assert!(keys.contains(&OsStr::new("TEMP")));
    assert!(keys.contains(&OsStr::new("TMPDIR")));
    assert!(!keys.contains(&OsStr::new("ALCHEMY_ACCESS_TOKEN")));
    assert!(!keys.contains(&OsStr::new("AWS_SECRET_ACCESS_KEY")));
    assert!(!keys.contains(&OsStr::new("AUTHORIZATION")));
}

#[test]
fn missing_blender_returns_clear_guidance_without_crashing() {
    let cfg = BlendBridgeConfig {
        blender_executable: Some(
            Path::new("nonexistent_blender_binary_for_test_1157").to_path_buf(),
        ),
        timeout: Duration::from_secs(5),
    };
    let budget = AssetDecodeBudget::standard();
    let err = blend_to_normalized_glb(b"BLENDER-v300", &budget, &cfg);
    assert_eq!(err, Err(BlendBridgeError::BlenderNotFound));
    if let Err(e) = err {
        let msg = e.to_string();
        assert!(msg.contains("Blender CLI not found"));
        assert!(msg.contains(BLENDER_PATH_ENV_VAR));
    }
}

#[test]
fn temp_stage_dir_is_cleaned_up_on_drop() -> Result<(), Box<dyn std::error::Error>> {
    let stage_path = {
        let stage = TempStageDir::create()?;
        let p = stage.path().to_path_buf();
        std::fs::write(p.join("probe.txt"), b"temp")?;
        assert!(p.exists());
        p
    };
    assert!(!stage_path.exists());
    Ok(())
}

#[test]
fn output_validation_rejects_empty_oversized_and_invalid_glb(
) -> Result<(), Box<dyn std::error::Error>> {
    let stage = TempStageDir::create()?;

    // 1. Missing / empty file
    let empty_path = stage.path().join("empty.glb");
    std::fs::write(&empty_path, b"")?;
    assert_eq!(
        read_and_validate_glb_output(&empty_path, 1024),
        Err(BlendBridgeError::EmptyOutput)
    );

    // 2. Oversized output
    let big_path = stage.path().join("big.glb");
    std::fs::write(&big_path, vec![0u8; 2048])?;
    assert_eq!(
        read_and_validate_glb_output(&big_path, 1024),
        Err(BlendBridgeError::OutputTooLarge {
            bytes: 2048,
            max_bytes: 1024,
        })
    );

    // 3. Invalid GLB header
    let bad_path = stage.path().join("bad.glb");
    std::fs::write(&bad_path, b"NOT_A_GLB_HEADER_BYTES")?;
    assert_eq!(
        read_and_validate_glb_output(&bad_path, 1024),
        Err(BlendBridgeError::InvalidGlbOutput)
    );

    Ok(())
}

#[test]
fn child_process_timeout_kills_and_reaps_process() {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("ping");
        c.args(["-n", "10", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sleep");
        c.arg("10")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        c
    };

    let err = run_child_with_timeout(&mut cmd, Duration::from_millis(120));
    assert!(matches!(err, Err(BlendBridgeError::TimedOut { .. })));
}
