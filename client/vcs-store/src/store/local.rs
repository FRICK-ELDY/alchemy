//! Local CAS storage, configuration, and ref management for [`Store`].

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use alchemy_protocol::vcs_object::{self, hash_to_hex};
use serde::{Deserialize, Serialize};

use crate::error::VcsStoreError;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    remote_base_url: Option<String>,
    #[serde(default)]
    repo_id: Option<String>,
    #[serde(default = "default_branch")]
    default_branch: String,
}

fn default_branch() -> String {
    "main".into()
}

#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    config: Config,
}

impl Store {
    pub fn init(path: impl AsRef<Path>) -> Result<Self, VcsStoreError> {
        let root = path.as_ref().to_path_buf();
        fs::create_dir_all(root.join("objects"))?;
        fs::create_dir_all(root.join("blobs"))?;
        fs::create_dir_all(root.join("refs").join("heads"))?;
        fs::create_dir_all(root.join("refs").join("remotes").join("origin"))?;
        let config = Config {
            remote_base_url: None,
            repo_id: None,
            default_branch: default_branch(),
        };
        write_json(&root.join("config.json"), &config)?;
        fs::write(root.join("HEAD"), b"ref: refs/heads/main\n")?;
        Ok(Self { root, config })
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, VcsStoreError> {
        let root = path.as_ref().to_path_buf();
        let config: Config = read_json(&root.join("config.json"))?;
        Ok(Self { root, config })
    }

    pub fn set_remote(
        &mut self,
        base_url: impl Into<String>,
        repo_id: impl Into<String>,
    ) -> Result<(), VcsStoreError> {
        self.config.remote_base_url = Some(base_url.into());
        self.config.repo_id = Some(repo_id.into());
        write_json(&self.root.join("config.json"), &self.config)
    }

    pub fn repo_id(&self) -> Result<&str, VcsStoreError> {
        self.config
            .repo_id
            .as_deref()
            .ok_or(VcsStoreError::MissingConfig("repo_id"))
    }

    pub fn remote_base_url(&self) -> Result<&str, VcsStoreError> {
        self.config
            .remote_base_url
            .as_deref()
            .ok_or(VcsStoreError::MissingConfig("remote_base_url"))
    }

    pub fn default_branch(&self) -> &str {
        &self.config.default_branch
    }

    /// Switch `HEAD` to a validated local branch name (s-1105).
    pub fn set_branch(&self, branch: &str) -> Result<(), VcsStoreError> {
        validate_branch_name(branch)?;
        fs::write(
            self.root.join("HEAD"),
            format!("ref: refs/heads/{branch}\n"),
        )?;
        Ok(())
    }

    /// Current branch name referenced by `HEAD` (validated).
    pub fn branch(&self) -> Result<String, VcsStoreError> {
        self.current_branch()
    }

    pub fn put_object(&self, hash_hex: &str, bytes: &[u8]) -> Result<(), VcsStoreError> {
        let expected = normalize_cas_hash(hash_hex)?;
        let actual = hash_to_hex(&vcs_object::object_id(bytes));
        if actual != expected {
            return Err(VcsStoreError::HashMismatch { expected, actual });
        }
        write_cas(&self.root.join("objects"), &expected, bytes)
    }

    pub fn get_object(&self, hash_hex: &str) -> Result<Vec<u8>, VcsStoreError> {
        let hash = normalize_cas_hash(hash_hex)?;
        let bytes = read_cas(&self.root.join("objects"), &hash)?
            .ok_or_else(|| VcsStoreError::MissingObject { hash: hash.clone() })?;
        let actual = hash_to_hex(&vcs_object::object_id(&bytes));
        if actual != hash {
            return Err(VcsStoreError::HashMismatch {
                expected: hash,
                actual,
            });
        }
        Ok(bytes)
    }

    pub fn put_blob(&self, blake3_hex: &str, bytes: &[u8]) -> Result<(), VcsStoreError> {
        let expected = normalize_cas_hash(blake3_hex)?;
        let actual = blake3_hex_of(bytes);
        if actual != expected {
            return Err(VcsStoreError::HashMismatch { expected, actual });
        }
        write_cas(&self.root.join("blobs"), &expected, bytes)
    }

    pub fn get_blob(&self, blake3_hex: &str) -> Result<Vec<u8>, VcsStoreError> {
        let hash = normalize_cas_hash(blake3_hex)?;
        let bytes = read_cas(&self.root.join("blobs"), &hash)?.ok_or_else(|| {
            VcsStoreError::MissingBlob {
                blake3: hash.clone(),
            }
        })?;
        let actual = blake3_hex_of(&bytes);
        if actual != hash {
            return Err(VcsStoreError::HashMismatch {
                expected: hash,
                actual,
            });
        }
        Ok(bytes)
    }

    pub fn head(&self) -> Result<Option<String>, VcsStoreError> {
        let branch = self.current_branch()?;
        let path = self.root.join("refs").join("heads").join(&branch);
        if !path.exists() {
            return Ok(None);
        }
        read_ref_hash(&path)
    }

    pub fn set_head(&self, commit_hash: &str) -> Result<(), VcsStoreError> {
        let lower = normalize_commit_hash(commit_hash)?;
        let branch = self.current_branch()?;
        let path = self.root.join("refs").join("heads").join(&branch);
        fs::create_dir_all(path.parent().expect("refs/heads"))?;
        fs::write(path, format!("{lower}\n"))?;
        Ok(())
    }

    /// Last known remote tip for `branch` (`refs/remotes/origin/<branch>`).
    ///
    /// Used as push `old_commit_hash` (server CAS). Seed after promote / clone
    /// with [`Self::set_remote_tip`]; updated automatically after successful push.
    pub fn remote_tip(&self, branch: &str) -> Result<Option<String>, VcsStoreError> {
        let path = self.remote_tip_path(branch)?;
        if !path.exists() {
            return Ok(None);
        }
        read_ref_hash(&path)
    }

    /// Record remote tip for CAS (`None` clears → create-on-push old=nil).
    pub fn set_remote_tip(
        &self,
        branch: &str,
        commit_hash: Option<&str>,
    ) -> Result<(), VcsStoreError> {
        let path = self.remote_tip_path(branch)?;
        match commit_hash {
            None => {
                if path.exists() {
                    fs::remove_file(path)?;
                }
                Ok(())
            }
            Some(hash) => {
                let lower = normalize_commit_hash(hash)?;
                fs::create_dir_all(path.parent().expect("refs/remotes/origin"))?;
                fs::write(path, format!("{lower}\n"))?;
                Ok(())
            }
        }
    }

    fn remote_tip_path(&self, branch: &str) -> Result<PathBuf, VcsStoreError> {
        validate_branch_name(branch)?;
        Ok(self
            .root
            .join("refs")
            .join("remotes")
            .join("origin")
            .join(branch))
    }

    pub(super) fn current_branch(&self) -> Result<String, VcsStoreError> {
        let head = fs::read_to_string(self.root.join("HEAD"))?;
        let line = head.trim();
        let name = if let Some(rest) = line.strip_prefix("ref: refs/heads/") {
            rest.to_string()
        } else {
            self.config.default_branch.clone()
        };
        validate_branch_name(&name)?;
        Ok(name)
    }
}

pub(super) fn validate_branch_name(name: &str) -> Result<(), VcsStoreError> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if ok {
        Ok(())
    } else {
        Err(VcsStoreError::InvalidBranch(name.to_string()))
    }
}

fn normalize_commit_hash(hash: &str) -> Result<String, VcsStoreError> {
    normalize_cas_hash(hash)
}

/// Lowercase a 64-char hex digest used as a CAS path component.
pub(super) fn normalize_cas_hash(hash: &str) -> Result<String, VcsStoreError> {
    let lower = hash.to_ascii_lowercase();
    if lower.len() == 64 && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(lower)
    } else {
        Err(VcsStoreError::InvalidHash(hash.to_string()))
    }
}

fn write_cas(root: &Path, hash_hex: &str, bytes: &[u8]) -> Result<(), VcsStoreError> {
    let (dir, file) = cas_parts(hash_hex)?;
    let dir_path = root.join(dir);
    fs::create_dir_all(&dir_path)?;
    let path = dir_path.join(file);
    if path.exists() {
        return same_cas_bytes(&path, hash_hex, bytes);
    }

    let tmp_path = create_cas_tmp(&dir_path, file, bytes)?;

    match fs::rename(&tmp_path, &path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            if path.exists() {
                same_cas_bytes(&path, hash_hex, bytes)
            } else {
                Err(err.into())
            }
        }
    }
}

fn read_ref_hash(path: &Path) -> Result<Option<String>, VcsStoreError> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)?;
    let hash = raw.trim();
    if hash.is_empty() {
        Ok(None)
    } else {
        Ok(Some(normalize_cas_hash(hash)?))
    }
}

fn create_cas_tmp(dir_path: &Path, file: &str, bytes: &[u8]) -> Result<PathBuf, VcsStoreError> {
    let mut last_err = None;
    for attempt in 0..8 {
        let tmp_name = if attempt == 0 {
            format!("{file}.tmp")
        } else {
            format!("{file}.tmp.{attempt}")
        };
        let tmp_path = dir_path.join(tmp_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(mut tmp) => {
                let written = tmp.write_all(bytes).and_then(|_| tmp.sync_all());
                if let Err(err) = written {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(err.into());
                }
                return Ok(tmp_path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(err);
            }
            Err(err) => return Err(err.into()),
        }
    }
    Err(last_err
        .unwrap_or_else(|| std::io::Error::other("cas temp create retries exhausted"))
        .into())
}

fn same_cas_bytes(path: &Path, hash_hex: &str, bytes: &[u8]) -> Result<(), VcsStoreError> {
    let existing = fs::read(path)?;
    if existing != bytes {
        return Err(VcsStoreError::HashMismatch {
            expected: hash_hex.to_string(),
            actual: "content-mismatch".into(),
        });
    }
    Ok(())
}

fn read_cas(root: &Path, hash_hex: &str) -> Result<Option<Vec<u8>>, VcsStoreError> {
    let (dir, file) = cas_parts(hash_hex)?;
    match fs::read(root.join(dir).join(file)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Split a CAS digest into directory / file components.
///
/// Accepts only 64 lowercase hex digits so the path cannot escape the CAS root.
pub(super) fn cas_parts(hash_hex: &str) -> Result<(&str, &str), VcsStoreError> {
    if hash_hex.len() != 64
        || !hash_hex
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(VcsStoreError::InvalidHash(hash_hex.to_string()));
    }
    Ok((&hash_hex[..2], &hash_hex[2..]))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), VcsStoreError> {
    let text = serde_json::to_string_pretty(value)?;
    fs::write(path, text)?;
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, VcsStoreError> {
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)?)
}

pub(super) fn blake3_hex_of(bytes: &[u8]) -> String {
    let dig = blake3::hash(bytes);
    let mut arr = [0u8; 32];
    arr.copy_from_slice(dig.as_bytes());
    hash_to_hex(&arr)
}
