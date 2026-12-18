//! Resolve Client preference files without altering other applications' config roots.

use std::path::PathBuf;

pub(crate) fn file(name: &str, fallback: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir).join(name);
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("Alchemy").join(name);
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config/alchemy").join(name);
    }
    PathBuf::from(fallback)
}
