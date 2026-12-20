use std::fmt;

/// Maximum encoded object size (draft §5.4).
pub const MAX_OBJECT_BYTES: usize = 1 << 20;
/// Maximum children in a Tree (SceneBudget order).
pub const MAX_CHILDREN: usize = 4096;
/// Maximum UTF-8 commit message length.
pub const MAX_MESSAGE_BYTES: usize = 4096;
/// Blake3 digest length.
pub const HASH_LEN: usize = 32;
/// TRS v1 packed size: translation[3] + rotation[4] + scale[3] as f32 LE.
pub const TRS_BYTES: usize = 40;

pub const KIND_TREE: u64 = 1;
pub const KIND_COMMIT: u64 = 2;

/// 32-byte content hash (blake3 of canonical object bytes, or a child blob id).
pub type ObjectHash = [u8; HASH_LEN];

#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub children: Vec<TreeChild>,
    pub license: Option<String>,
    pub license_text: Option<ObjectHash>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeChild {
    pub local_id: String,
    pub blake3: ObjectHash,
    pub trs: Option<[f32; 10]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Commit {
    pub tree: ObjectHash,
    pub parents: Vec<ObjectHash>,
    pub generation: u64,
    pub author_sub: String,
    /// Non-negative Unix epoch ms (CBOR unsigned; major 1 forbidden by profile).
    pub created_at_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectKind {
    Tree,
    Commit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DecodedObject {
    Tree(Tree),
    Commit(Commit),
}

/// Summary for Port / future DB index columns.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectSummary {
    pub kind: ObjectKind,
    pub hash: ObjectHash,
    pub tree: Option<ObjectHash>,
    pub parents: Vec<ObjectHash>,
    pub generation: Option<u64>,
    pub author_sub: Option<String>,
    /// Commit only (x00cc push: copy into `vcs_commits`).
    pub created_at_ms: Option<u64>,
    /// Commit only (x00cc push: copy into `vcs_commits`).
    pub message: Option<String>,
    pub child_blake3s: Vec<ObjectHash>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcsObjectError {
    Empty,
    Oversize { len: usize },
    TrailingBytes,
    UnexpectedEof,
    UnsupportedMajor { major: u8 },
    NonCanonicalHead,
    UnexpectedType { expected: &'static str },
    UnknownKey { key: u64 },
    DuplicateKey { key: u64 },
    MapKeysOutOfOrder,
    InvalidKind { kind: u64 },
    InvalidUtf8,
    LocalIdEmpty,
    LocalIdTooLong,
    LocalIdUnsortedOrDuplicate,
    TooManyChildren { count: usize },
    BadHashLen { len: usize },
    BadHex,
    BadTrsLen { len: usize },
    BadTrsFloat,
    TooManyParents { count: usize },
    DuplicateParent,
    AuthorSubEmpty,
    AuthorSubTooLong,
    AuthorSubForbiddenChar,
    MessageTooLong { len: usize },
    LicenseEmpty,
    LicenseTooLong { len: usize },
    MissingRequired { field: &'static str },
    InvalidGeneration { generation: u64 },
    LengthArgTooLarge { arg: u64 },
    NonCanonicalForm,
    EncodeFailed(&'static str),
}

impl fmt::Display for VcsObjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "empty object"),
            Self::Oversize { len } => write!(f, "oversize len={len}"),
            Self::TrailingBytes => write!(f, "trailing bytes"),
            Self::UnexpectedEof => write!(f, "unexpected eof"),
            Self::UnsupportedMajor { major } => write!(f, "unsupported major={major}"),
            Self::NonCanonicalHead => write!(f, "non-canonical cbor head"),
            Self::UnexpectedType { expected } => write!(f, "unexpected type (expected {expected})"),
            Self::UnknownKey { key } => write!(f, "unknown key={key}"),
            Self::DuplicateKey { key } => write!(f, "duplicate key={key}"),
            Self::MapKeysOutOfOrder => write!(f, "map keys out of order"),
            Self::InvalidKind { kind } => write!(f, "invalid kind={kind}"),
            Self::InvalidUtf8 => write!(f, "invalid utf-8"),
            Self::LocalIdEmpty => write!(f, "empty local_id"),
            Self::LocalIdTooLong => write!(f, "local_id too long"),
            Self::LocalIdUnsortedOrDuplicate => write!(f, "local_id unsorted or duplicate"),
            Self::TooManyChildren { count } => write!(f, "too many children count={count}"),
            Self::BadHashLen { len } => write!(f, "bad hash len={len}"),
            Self::BadHex => write!(f, "bad hex"),
            Self::BadTrsLen { len } => write!(f, "bad trs len={len}"),
            Self::BadTrsFloat => write!(f, "bad trs float"),
            Self::TooManyParents { count } => write!(f, "too many parents count={count}"),
            Self::DuplicateParent => write!(f, "duplicate parent"),
            Self::AuthorSubEmpty => write!(f, "empty author_sub"),
            Self::AuthorSubTooLong => write!(f, "author_sub too long"),
            Self::AuthorSubForbiddenChar => write!(f, "author_sub contains '|'"),
            Self::MessageTooLong { len } => write!(f, "message too long len={len}"),
            Self::LicenseEmpty => write!(f, "empty license (omit key instead)"),
            Self::LicenseTooLong { len } => write!(f, "license too long len={len}"),
            Self::MissingRequired { field } => write!(f, "missing required {field}"),
            Self::InvalidGeneration { generation } => {
                write!(f, "invalid generation={generation}")
            }
            Self::LengthArgTooLarge { arg } => write!(f, "length arg too large arg={arg}"),
            Self::NonCanonicalForm => write!(f, "non-canonical object form"),
            Self::EncodeFailed(msg) => write!(f, "encode failed: {msg}"),
        }
    }
}

impl std::error::Error for VcsObjectError {}

/// Blake3 of canonical object bytes.
pub fn object_id(bytes: &[u8]) -> ObjectHash {
    *blake3::hash(bytes).as_bytes()
}

pub fn object_id_hex(bytes: &[u8]) -> String {
    hex::encode(object_id(bytes))
}

pub fn hash_to_hex(hash: &ObjectHash) -> String {
    hex::encode(hash)
}

pub fn hash_from_hex(s: &str) -> Result<ObjectHash, VcsObjectError> {
    let down = s.trim().to_ascii_lowercase();
    if down.len() != HASH_LEN * 2 {
        return Err(VcsObjectError::BadHashLen {
            len: down.len() / 2,
        });
    }
    let mut out = [0u8; HASH_LEN];
    hex::decode_to_slice(&down, &mut out).map_err(|_| VcsObjectError::BadHex)?;
    Ok(out)
}

pub(super) fn validate_tree(tree: &Tree) -> Result<(), VcsObjectError> {
    if tree.children.len() > MAX_CHILDREN {
        return Err(VcsObjectError::TooManyChildren {
            count: tree.children.len(),
        });
    }
    let mut prev: Option<&str> = None;
    for child in &tree.children {
        if child.local_id.is_empty() {
            return Err(VcsObjectError::LocalIdEmpty);
        }
        if child.local_id.len() > 255 {
            return Err(VcsObjectError::LocalIdTooLong);
        }
        if let Some(p) = prev {
            if child.local_id.as_bytes() <= p.as_bytes() {
                return Err(VcsObjectError::LocalIdUnsortedOrDuplicate);
            }
        }
        prev = Some(&child.local_id);
        if let Some(trs) = &child.trs {
            let _ = pack_trs(trs)?;
        }
    }
    if let Some(lic) = &tree.license {
        // Optional fields: absent ⇒ omit key. Empty string would dual-encode with omission (§6.5).
        if lic.is_empty() {
            return Err(VcsObjectError::LicenseEmpty);
        }
        if lic.len() > 255 {
            return Err(VcsObjectError::LicenseTooLong { len: lic.len() });
        }
    }
    Ok(())
}

pub(super) fn validate_commit(commit: &Commit) -> Result<(), VcsObjectError> {
    if commit.parents.len() > 2 {
        return Err(VcsObjectError::TooManyParents {
            count: commit.parents.len(),
        });
    }
    if commit.parents.len() == 2 && commit.parents[0] == commit.parents[1] {
        return Err(VcsObjectError::DuplicateParent);
    }
    // draft §5.3: root generation = 1; generation 0 is never valid.
    if commit.generation == 0 {
        return Err(VcsObjectError::InvalidGeneration {
            generation: commit.generation,
        });
    }
    if commit.parents.is_empty() && commit.generation != 1 {
        return Err(VcsObjectError::InvalidGeneration {
            generation: commit.generation,
        });
    }
    if commit.author_sub.is_empty() {
        return Err(VcsObjectError::AuthorSubEmpty);
    }
    if commit.author_sub.len() > 255 {
        return Err(VcsObjectError::AuthorSubTooLong);
    }
    if commit.author_sub.contains('|') {
        return Err(VcsObjectError::AuthorSubForbiddenChar);
    }
    if commit.message.len() > MAX_MESSAGE_BYTES {
        return Err(VcsObjectError::MessageTooLong {
            len: commit.message.len(),
        });
    }
    Ok(())
}

pub(super) fn pack_trs(trs: &[f32; 10]) -> Result<[u8; TRS_BYTES], VcsObjectError> {
    let mut out = [0u8; TRS_BYTES];
    for (i, &f) in trs.iter().enumerate() {
        let n = normalize_f32(f)?;
        out[i * 4..(i + 1) * 4].copy_from_slice(&n.to_le_bytes());
    }
    Ok(out)
}

pub(super) fn unpack_trs(bytes: &[u8]) -> Result<[f32; 10], VcsObjectError> {
    if bytes.len() != TRS_BYTES {
        return Err(VcsObjectError::BadTrsLen { len: bytes.len() });
    }
    let mut out = [0f32; 10];
    for i in 0..10 {
        let mut buf = [0u8; 4];
        buf.copy_from_slice(&bytes[i * 4..(i + 1) * 4]);
        let f = f32::from_le_bytes(buf);
        // Reject non-canonical bits (including -0.0) on decode.
        if !f.is_finite() || f.to_bits() == (-0.0f32).to_bits() {
            return Err(VcsObjectError::BadTrsFloat);
        }
        out[i] = f;
    }
    Ok(out)
}

fn normalize_f32(f: f32) -> Result<f32, VcsObjectError> {
    if !f.is_finite() {
        return Err(VcsObjectError::BadTrsFloat);
    }
    if f.to_bits() == (-0.0f32).to_bits() {
        return Ok(0.0);
    }
    Ok(f)
}
