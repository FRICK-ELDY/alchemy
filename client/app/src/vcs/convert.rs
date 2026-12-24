//! Deterministic conversion from Drive Prefab / `subtree_v2` into `TreeChildSpec` (s-1105).
//!
//! Guarantees:
//! - Produces a deterministic, `local_id`-sorted `Vec<TreeChildSpec>` with lowercase 64-hex
//!   `blake3` digests and no duplicate `local_id`s.
//! - Embeds the canonical `subtree_v2` JSON payload as an inline blob (`subtree_v2.json`) so
//!   `Store::{commit, push}` uploads it via `POST /api/v1/blobs` when missing on `assets-server`.
//! - Rejects empty payloads, malformed `blake3` hashes, and invalid branch names fail-closed.

use std::collections::BTreeMap;

use alchemy_shared_sim::{PropValue, SubtreePrefabDocument};
use alchemy_vcs_store::TreeChildSpec;

use crate::inventory::{subtree_prefab_to_v2_payload_json, TakeOutResult};

/// Deterministic VCS tree children plus locally materialized inline blobs (e.g. `subtree_v2.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedPrefabPayload {
    pub children: Vec<TreeChildSpec>,
    /// `(blake3_hex, raw_bytes)` entries to seed into the local [`alchemy_vcs_store::Store`].
    pub inline_blobs: Vec<(String, Vec<u8>)>,
}

/// Validate a branch name matching `alchemy-vcs-store` and `assets-server` rules (fail-closed).
pub fn validate_branch_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    let ok = !trimmed.is_empty()
        && trimmed.len() <= 255
        && !trimmed.contains("..")
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if ok {
        Ok(trimmed.to_string())
    } else {
        Err(format!("invalid branch name: {trimmed:?}"))
    }
}

fn normalize_blake3_hex(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.len() == 64 && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(lower)
    } else {
        Err("invalid blake3 hash in prefab payload".into())
    }
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Convert a [`SubtreePrefabDocument`] into deterministic `TreeChildSpec` entries + inline v2 JSON blob.
pub fn build_tree_children_from_subtree(
    doc: &SubtreePrefabDocument,
) -> Result<ConvertedPrefabPayload, String> {
    let payload_val = subtree_prefab_to_v2_payload_json(doc)
        .map_err(|e| format!("subtree v2 serialize failed: {e}"))?;
    let payload_bytes = serde_json::to_vec(&payload_val)
        .map_err(|e| format!("subtree v2 json encode failed: {e}"))?;
    let payload_hash = blake3_hex(&payload_bytes);

    let mut by_local_id: BTreeMap<String, String> = BTreeMap::new();
    by_local_id.insert("subtree_v2.json".into(), payload_hash.clone());

    for (local_id, b3, _trs) in doc.mesh_children() {
        let norm = normalize_blake3_hex(&b3)?;
        by_local_id.insert(format!("mesh_{local_id}"), norm);
    }

    // Also include any referenced `PropValue::Blake3` hashes (e.g. Texture2D / assets) deterministically.
    for node in &doc.prefab.nodes {
        for (prop_key, val) in &node.props {
            if let PropValue::Blake3(bytes) = val {
                let mut hex = String::with_capacity(64);
                for b in bytes {
                    use std::fmt::Write as _;
                    let _ = write!(hex, "{b:02x}");
                }
                by_local_id
                    .entry(format!("node_{}_prop_{prop_key}", node.entity_id))
                    .or_insert(hex);
            }
        }
    }
    for comp in &doc.prefab.components {
        for (prop_key, val) in &comp.props {
            if let PropValue::Blake3(bytes) = val {
                let mut hex = String::with_capacity(64);
                for b in bytes {
                    use std::fmt::Write as _;
                    let _ = write!(hex, "{b:02x}");
                }
                by_local_id
                    .entry(format!("comp_{}_prop_{prop_key}", comp.component_id))
                    .or_insert(hex);
            }
        }
    }

    let children = by_local_id
        .into_iter()
        .map(|(local_id, blake3_hex)| TreeChildSpec {
            local_id,
            blake3_hex,
        })
        .collect();

    Ok(ConvertedPrefabPayload {
        children,
        inline_blobs: vec![(payload_hash, payload_bytes)],
    })
}

/// Convert a Drive [`TakeOutResult`] (v1 blob/prefab or v2 subtree prefab) into deterministic `TreeChildSpec`s.
pub fn build_tree_children_from_take_out(
    take_out: &TakeOutResult,
) -> Result<ConvertedPrefabPayload, String> {
    if let Some(doc) = take_out.subtree.as_ref() {
        let mut converted = build_tree_children_from_subtree(doc)?;
        let mut by_local_id: BTreeMap<String, String> = converted
            .children
            .into_iter()
            .map(|c| (c.local_id, c.blake3_hex))
            .collect();
        for (idx, blob) in take_out.blobs.iter().enumerate() {
            let norm = normalize_blake3_hex(&blob.blake3)?;
            let key = blob
                .local_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "subtree_v2.json")
                .map(|s| format!("blob_{s}"))
                .unwrap_or_else(|| format!("blob_{idx}"));
            by_local_id.entry(key).or_insert(norm);
        }
        converted.children = by_local_id
            .into_iter()
            .map(|(local_id, blake3_hex)| TreeChildSpec {
                local_id,
                blake3_hex,
            })
            .collect();
        return Ok(converted);
    }

    if take_out.blobs.is_empty() {
        return Err("prefab has no blobs or subtree to commit".into());
    }

    let mut by_local_id: BTreeMap<String, String> = BTreeMap::new();
    for (idx, blob) in take_out.blobs.iter().enumerate() {
        let norm = normalize_blake3_hex(&blob.blake3)?;
        let base_key = blob
            .local_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("blob_{idx}"));
        let key = if by_local_id.contains_key(&base_key) {
            format!("{base_key}_{idx}")
        } else {
            base_key
        };
        by_local_id.insert(key, norm);
    }

    let children = by_local_id
        .into_iter()
        .map(|(local_id, blake3_hex)| TreeChildSpec {
            local_id,
            blake3_hex,
        })
        .collect();

    Ok(ConvertedPrefabPayload {
        children,
        inline_blobs: Vec::new(),
    })
}
