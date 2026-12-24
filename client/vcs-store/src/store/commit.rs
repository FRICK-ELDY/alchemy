//! Commit creation for [`Store`].

use std::time::{SystemTime, UNIX_EPOCH};

use alchemy_protocol::vcs_object::{self, hash_from_hex, hash_to_hex, Commit, Tree, TreeChild};

use super::Store;
use crate::error::VcsStoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeChildSpec {
    pub local_id: String,
    pub blake3_hex: String,
}

#[derive(Debug, Clone)]
pub struct CommitRequest {
    pub children: Vec<TreeChildSpec>,
    pub message: String,
    pub author_sub: String,
    pub created_at_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct CommitResult {
    pub commit_hash: String,
    pub tree_hash: String,
    pub generation: u64,
}

impl Store {
    pub fn commit(&self, req: CommitRequest) -> Result<CommitResult, VcsStoreError> {
        let mut children: Vec<TreeChild> = Vec::with_capacity(req.children.len());
        for child in &req.children {
            let blake3 = hash_from_hex(&child.blake3_hex)?;
            children.push(TreeChild {
                local_id: child.local_id.clone(),
                blake3,
                trs: None,
            });
        }
        children.sort_by(|a, b| a.local_id.cmp(&b.local_id));

        let tree_bytes = vcs_object::encode_tree(&Tree {
            children,
            license: None,
            license_text: None,
        })?;
        let tree_hash = hash_to_hex(&vcs_object::object_id(&tree_bytes));
        self.put_object(&tree_hash, &tree_bytes)?;

        let (parents, generation) = match self.head()? {
            Some(parent_hash) => {
                let parent_bytes = self.get_object(&parent_hash)?;
                let summary = vcs_object::verify(&parent_bytes)?;
                let gen = summary.generation.unwrap_or(0).saturating_add(1);
                (vec![hash_from_hex(&parent_hash)?], gen)
            }
            None => (Vec::new(), 1),
        };

        let created_at_ms = req.created_at_ms.unwrap_or_else(now_ms);
        let commit = Commit {
            tree: hash_from_hex(&tree_hash)?,
            parents,
            generation,
            author_sub: req.author_sub,
            created_at_ms,
            message: req.message,
        };
        let commit_bytes = vcs_object::encode_commit(&commit)?;
        let commit_hash = hash_to_hex(&vcs_object::object_id(&commit_bytes));
        self.put_object(&commit_hash, &commit_bytes)?;
        self.set_head(&commit_hash)?;

        Ok(CommitResult {
            commit_hash,
            tree_hash,
            generation,
        })
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
