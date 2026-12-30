//! Remote negotiation, blob upload, and CAS push for [`Store`].

use alchemy_protocol::vcs_object::{self, hash_to_hex, ObjectKind};

use super::local::{blake3_hex_of, normalize_cas_hash};
use super::Store;
use crate::error::VcsStoreError;
use crate::remote::{NegotiateRequest, PushObject, PushRequest, PushResult, Remote};

/// Match assets-server `@max_object_hashes` (x00cc / x00cd).
const MAX_OBJECT_HASHES: usize = 512;

/// `(object_hash, bytes)` list plus child blob blake3s for negotiate/push.
type PushPayload = (Vec<(String, Vec<u8>)>, Vec<String>);

impl Store {
    /// Negotiate → upload missing blobs → push tip objects.
    ///
    /// `old_commit_hash` is the remote-tracking tip for the current branch
    /// ([`Self::remote_tip`]), not HEAD's first parent. Multi-commit local
    /// stacks therefore CAS against the last successful remote tip.
    pub fn push<R: Remote>(&self, remote: &R, token: &str) -> Result<PushResult, VcsStoreError> {
        let repo_id = self.repo_id()?.to_string();
        let branch = self.current_branch()?;
        let tip = self.head()?.ok_or(VcsStoreError::EmptyHead)?;
        let old_commit_hash = self.remote_tip(&branch)?;
        let (objects, blob_blake3s) =
            self.collect_push_payload(&tip, old_commit_hash.as_deref())?;
        let object_hashes: Vec<String> = objects.iter().map(|(h, _)| h.clone()).collect();

        let neg = remote.negotiate(
            token,
            &repo_id,
            &NegotiateRequest {
                ref_name: branch.clone(),
                old_commit_hash: old_commit_hash.clone(),
                new_commit_hash: tip.clone(),
                object_hashes: object_hashes.clone(),
                blob_blake3s: blob_blake3s.clone(),
            },
        )?;

        let missing_blobs = validate_negotiate_subset(&neg.missing_blob_blake3s, &blob_blake3s)?;
        let missing_objects =
            validate_negotiate_subset(&neg.missing_object_hashes, &object_hashes)?;

        for blake3 in &missing_blobs {
            let bytes = self.get_blob(blake3)?;
            let actual = blake3_hex_of(&bytes);
            if actual != *blake3 {
                return Err(VcsStoreError::HashMismatch {
                    expected: blake3.clone(),
                    actual,
                });
            }
            let returned = remote.upload_blob(token, &bytes)?;
            if !returned.eq_ignore_ascii_case(blake3) {
                return Err(VcsStoreError::HashMismatch {
                    expected: blake3.clone(),
                    actual: returned,
                });
            }
        }

        let missing: std::collections::HashSet<String> = missing_objects.into_iter().collect();

        let mut push_objects = Vec::new();
        for (hash_hex, bytes) in objects {
            if !missing.contains(&hash_hex) {
                continue;
            }
            let actual = hash_to_hex(&vcs_object::object_id(&bytes));
            if actual != hash_hex {
                return Err(VcsStoreError::HashMismatch {
                    expected: hash_hex,
                    actual,
                });
            }
            push_objects.push(PushObject {
                hash_hex,
                bytes_b64: {
                    use base64::{engine::general_purpose::STANDARD, Engine};
                    STANDARD.encode(&bytes)
                },
            });
        }

        let result = remote.push(
            token,
            &repo_id,
            &PushRequest {
                ref_name: branch.clone(),
                old_commit_hash,
                new_commit_hash: tip.clone(),
                objects: push_objects,
            },
        )?;

        let server_tip = result.vref.commit_hash.to_ascii_lowercase();
        if server_tip != tip {
            return Err(VcsStoreError::RemoteTipMismatch {
                expected: tip,
                actual: server_tip,
            });
        }

        // Server already advanced; tracking IO failure is a distinct error so
        // callers can repair via `set_remote_tip` instead of silent cas_mismatch.
        if let Err(err) = self.set_remote_tip(&branch, Some(&server_tip)) {
            return Err(VcsStoreError::TrackingUpdateFailed {
                tip: server_tip,
                detail: err.to_string(),
            });
        }

        Ok(result)
    }

    /// Objects from `tip` down to (but excluding) `remote_tip`. Missing local
    /// objects fail closed. Caps at [`MAX_OBJECT_HASHES`].
    fn collect_push_payload(
        &self,
        tip: &str,
        remote_tip: Option<&str>,
    ) -> Result<PushPayload, VcsStoreError> {
        let stop = remote_tip.map(|h| h.to_ascii_lowercase());
        let mut objects = Vec::new();
        let mut blobs = Vec::new();
        let mut queue = vec![tip.to_ascii_lowercase()];
        let mut seen = std::collections::HashSet::new();

        while let Some(hash) = queue.pop() {
            if stop.as_ref() == Some(&hash) {
                continue;
            }
            if !seen.insert(hash.clone()) {
                continue;
            }
            let bytes = self.get_object(&hash)?;
            let actual = hash_to_hex(&vcs_object::object_id(&bytes));
            if actual != hash {
                return Err(VcsStoreError::HashMismatch {
                    expected: hash,
                    actual,
                });
            }
            let summary = vcs_object::verify(&bytes)?;
            objects.push((actual, bytes));
            if objects.len() > MAX_OBJECT_HASHES {
                return Err(VcsStoreError::TooManyHashes {
                    count: objects.len(),
                });
            }

            match summary.kind {
                ObjectKind::Commit => {
                    if let Some(tree) = summary.tree {
                        queue.push(hash_to_hex(&tree));
                    }
                    for parent in summary.parents {
                        let ph = hash_to_hex(&parent);
                        if stop.as_ref() != Some(&ph) {
                            queue.push(ph);
                        }
                    }
                }
                ObjectKind::Tree => {
                    for child in summary.child_blake3s {
                        blobs.push(hash_to_hex(&child));
                    }
                }
            }
        }

        blobs.sort();
        blobs.dedup();
        if blobs.len() > MAX_OBJECT_HASHES {
            return Err(VcsStoreError::TooManyHashes { count: blobs.len() });
        }
        Ok((objects, blobs))
    }
}

/// Reject negotiate hashes that are not 64-hex or not in the requested set.
fn validate_negotiate_subset(
    reported: &[String],
    requested: &[String],
) -> Result<Vec<String>, VcsStoreError> {
    let requested: std::collections::HashSet<String> =
        requested.iter().map(|h| h.to_ascii_lowercase()).collect();
    let mut accepted = Vec::with_capacity(reported.len());
    for hash in reported {
        let lower = normalize_cas_hash(hash)?;
        if !requested.contains(&lower) {
            return Err(VcsStoreError::UnexpectedNegotiateHash { hash: lower });
        }
        accepted.push(lower);
    }
    Ok(accepted)
}
