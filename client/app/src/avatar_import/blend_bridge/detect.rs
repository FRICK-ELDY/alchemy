//! Blender CLI executable detection, hardened argument construction, and env sanitization (s-1157).
//!
//! # Guarantees
//! - Always includes `--background`, `--factory-startup`, `--disable-autoexec`, and
//!   `--python-exit-code 1` before `--python <script>`.
//! - Strips all non-allowlisted environment variables so parent secrets never reach Blender.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Environment variable allowing users to configure an explicit Blender CLI executable path.
pub const BLENDER_PATH_ENV_VAR: &str = "ALCHEMY_BLENDER_PATH";

/// Fixed bundled Python export script executed by Blender under `--disable-autoexec`.
pub const FIXED_EXPORT_SCRIPT: &str = r#"import sys
import bpy

argv = sys.argv
if "--" not in argv:
    sys.exit(2)
args = argv[argv.index("--") + 1:]
if len(args) != 2:
    sys.exit(2)
in_blend, out_glb = args[0], args[1]

bpy.ops.wm.open_mainfile(filepath=in_blend, load_ui=False, use_scripts=False)
bpy.ops.export_scene.gltf(
    filepath=out_glb,
    export_format="GLB",
    export_skins=True,
    export_morph=True,
    export_apply=False,
)
"#;

/// Build hardened Blender CLI arguments that unconditionally disable auto-run scripts.
pub fn build_blender_command_args(
    script_path: &Path,
    input_blend: &Path,
    output_glb: &Path,
) -> Vec<OsString> {
    vec![
        OsString::from("--background"),
        OsString::from("--factory-startup"),
        OsString::from("--disable-autoexec"),
        OsString::from("--python-exit-code"),
        OsString::from("1"),
        OsString::from("--python"),
        script_path.as_os_str().to_os_string(),
        OsString::from("--"),
        input_blend.as_os_str().to_os_string(),
        output_glb.as_os_str().to_os_string(),
    ]
}

/// Collect only minimal OS runtime environment variables required for Blender to start,
/// excluding all Alchemy credentials, tokens, or unrelated parent environment variables.
pub fn sanitized_blender_env(temp_dir: &Path) -> Vec<(OsString, OsString)> {
    const ALLOWLIST: &[&str] = &[
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "HOME",
        "USERPROFILE",
        "LANG",
        "LC_ALL",
        "XDG_RUNTIME_DIR",
    ];
    let mut env = Vec::new();
    for key in ALLOWLIST {
        if let Some(val) = std::env::var_os(key) {
            env.push((OsString::from(key), val));
        }
    }
    let tmp = temp_dir.as_os_str().to_os_string();
    env.push((OsString::from("TMP"), tmp.clone()));
    env.push((OsString::from("TEMP"), tmp.clone()));
    env.push((OsString::from("TMPDIR"), tmp));
    env
}

/// Locate a usable local Blender executable from explicit override, `ALCHEMY_BLENDER_PATH`,
/// `PATH`, or standard OS installation directories.
pub fn detect_blender_executable(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(explicit) = configured {
        return is_usable_executable(explicit).then(|| explicit.to_path_buf());
    }
    if let Some(env_path) = std::env::var_os(BLENDER_PATH_ENV_VAR) {
        let p = PathBuf::from(env_path);
        if is_usable_executable(&p) {
            return Some(p);
        }
    }
    if let Some(found) = search_path_for_blender() {
        return Some(found);
    }
    standard_install_candidates()
        .into_iter()
        .find(|p| is_usable_executable(p))
}

fn is_usable_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn search_path_for_blender() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let bin_name = "blender.exe";
    #[cfg(not(windows))]
    let bin_name = "blender";

    for dir in std::env::split_paths(&path_var) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(bin_name);
        if is_usable_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn standard_install_candidates() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = Vec::new();
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            let base = PathBuf::from(pf).join("Blender Foundation");
            if let Ok(entries) = std::fs::read_dir(&base) {
                let mut dirs: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|de| de.path()))
                    .filter(|p| p.is_dir())
                    .collect();
                dirs.sort();
                dirs.reverse();
                for dir in dirs {
                    candidates.push(dir.join("blender.exe"));
                }
            }
        }
        candidates
    }
    #[cfg(target_os = "macos")]
    {
        vec![PathBuf::from(
            "/Applications/Blender.app/Contents/MacOS/Blender",
        )]
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        vec![
            PathBuf::from("/usr/bin/blender"),
            PathBuf::from("/usr/local/bin/blender"),
            PathBuf::from("/snap/bin/blender"),
        ]
    }
}
