use super::cbor::{CborReader, CborWriter, UintKeyMap};
use super::model::{
    object_id, pack_trs, unpack_trs, validate_commit, validate_tree, Commit, DecodedObject,
    ObjectKind, ObjectSummary, Tree, TreeChild, VcsObjectError, KIND_COMMIT, KIND_TREE,
    MAX_CHILDREN, MAX_OBJECT_BYTES,
};

// ---------------------------------------------------------------------------
// Encode
// ---------------------------------------------------------------------------

pub fn encode_tree(tree: &Tree) -> Result<Vec<u8>, VcsObjectError> {
    validate_tree(tree)?;
    let mut w = CborWriter::new();
    let mut pairs: Vec<(u64, Vec<u8>)> = Vec::with_capacity(4);

    pairs.push((0, {
        let mut tmp = CborWriter::new();
        tmp.write_uint(KIND_TREE);
        tmp.into_bytes()
    }));

    pairs.push((1, {
        let mut tmp = CborWriter::new();
        tmp.write_array_header(tree.children.len())?;
        for child in &tree.children {
            encode_child(&mut tmp, child)?;
        }
        tmp.into_bytes()
    }));

    if let Some(license) = &tree.license {
        pairs.push((2, {
            let mut tmp = CborWriter::new();
            tmp.write_tstr(license)?;
            tmp.into_bytes()
        }));
    }
    if let Some(lt) = &tree.license_text {
        pairs.push((3, {
            let mut tmp = CborWriter::new();
            tmp.write_bstr(lt);
            tmp.into_bytes()
        }));
    }

    w.write_map_pairs(&pairs)?;
    let out = w.into_bytes();
    if out.len() > MAX_OBJECT_BYTES {
        return Err(VcsObjectError::Oversize { len: out.len() });
    }
    Ok(out)
}

pub fn encode_commit(commit: &Commit) -> Result<Vec<u8>, VcsObjectError> {
    validate_commit(commit)?;
    let mut w = CborWriter::new();
    let mut pairs: Vec<(u64, Vec<u8>)> = Vec::with_capacity(7);

    pairs.push((0, {
        let mut tmp = CborWriter::new();
        tmp.write_uint(KIND_COMMIT);
        tmp.into_bytes()
    }));
    pairs.push((1, {
        let mut tmp = CborWriter::new();
        tmp.write_bstr(&commit.tree);
        tmp.into_bytes()
    }));
    pairs.push((2, {
        let mut tmp = CborWriter::new();
        tmp.write_array_header(commit.parents.len())?;
        for p in &commit.parents {
            tmp.write_bstr(p);
        }
        tmp.into_bytes()
    }));
    pairs.push((3, {
        let mut tmp = CborWriter::new();
        tmp.write_uint(commit.generation);
        tmp.into_bytes()
    }));
    pairs.push((4, {
        let mut tmp = CborWriter::new();
        tmp.write_tstr(&commit.author_sub)?;
        tmp.into_bytes()
    }));
    pairs.push((5, {
        let mut tmp = CborWriter::new();
        tmp.write_uint(commit.created_at_ms);
        tmp.into_bytes()
    }));
    pairs.push((6, {
        let mut tmp = CborWriter::new();
        tmp.write_tstr(&commit.message)?;
        tmp.into_bytes()
    }));

    w.write_map_pairs(&pairs)?;
    let out = w.into_bytes();
    if out.len() > MAX_OBJECT_BYTES {
        return Err(VcsObjectError::Oversize { len: out.len() });
    }
    Ok(out)
}

fn encode_child(w: &mut CborWriter, child: &TreeChild) -> Result<(), VcsObjectError> {
    let mut pairs: Vec<(u64, Vec<u8>)> = Vec::with_capacity(3);
    pairs.push((0, {
        let mut tmp = CborWriter::new();
        tmp.write_tstr(&child.local_id)?;
        tmp.into_bytes()
    }));
    pairs.push((1, {
        let mut tmp = CborWriter::new();
        tmp.write_bstr(&child.blake3);
        tmp.into_bytes()
    }));
    if let Some(trs) = &child.trs {
        let packed = pack_trs(trs)?;
        pairs.push((2, {
            let mut tmp = CborWriter::new();
            tmp.write_bstr(&packed);
            tmp.into_bytes()
        }));
    }
    w.write_map_pairs(&pairs)
}

// ---------------------------------------------------------------------------
// Decode (strict)
// ---------------------------------------------------------------------------

pub fn strict_decode(bytes: &[u8]) -> Result<DecodedObject, VcsObjectError> {
    if bytes.is_empty() {
        return Err(VcsObjectError::Empty);
    }
    if bytes.len() > MAX_OBJECT_BYTES {
        return Err(VcsObjectError::Oversize { len: bytes.len() });
    }

    let mut r = CborReader::new(bytes);
    let map = r.read_uint_key_map()?;
    if !r.is_eof() {
        return Err(VcsObjectError::TrailingBytes);
    }

    let kind = match map.get(&0) {
        Some(v) => v.as_uint().ok_or(VcsObjectError::UnexpectedType {
            expected: "kind uint",
        })?,
        None => return Err(VcsObjectError::MissingRequired { field: "kind" }),
    };

    let decoded = match kind {
        KIND_TREE => DecodedObject::Tree(decode_tree_map(&map)?),
        KIND_COMMIT => DecodedObject::Commit(decode_commit_map(&map)?),
        other => return Err(VcsObjectError::InvalidKind { kind: other }),
    };

    // Canonical form: re-encode must equal input bytes.
    let reencoded = match &decoded {
        DecodedObject::Tree(t) => encode_tree(t)?,
        DecodedObject::Commit(c) => encode_commit(c)?,
    };
    if reencoded.as_slice() != bytes {
        return Err(VcsObjectError::NonCanonicalForm);
    }
    Ok(decoded)
}

pub fn verify(bytes: &[u8]) -> Result<ObjectSummary, VcsObjectError> {
    let decoded = strict_decode(bytes)?;
    let hash = object_id(bytes);
    Ok(match decoded {
        DecodedObject::Tree(t) => ObjectSummary {
            kind: ObjectKind::Tree,
            hash,
            tree: None,
            parents: Vec::new(),
            generation: None,
            author_sub: None,
            created_at_ms: None,
            message: None,
            child_blake3s: t.children.iter().map(|c| c.blake3).collect(),
            license: t.license,
        },
        DecodedObject::Commit(c) => ObjectSummary {
            kind: ObjectKind::Commit,
            hash,
            tree: Some(c.tree),
            parents: c.parents,
            generation: Some(c.generation),
            author_sub: Some(c.author_sub),
            created_at_ms: Some(c.created_at_ms),
            message: Some(c.message),
            child_blake3s: Vec::new(),
            license: None,
        },
    })
}

fn decode_tree_map(map: &UintKeyMap) -> Result<Tree, VcsObjectError> {
    for key in map.keys() {
        if *key > 3 {
            return Err(VcsObjectError::UnknownKey { key: *key });
        }
    }
    let children_val = map
        .get(&1)
        .ok_or(VcsObjectError::MissingRequired { field: "children" })?;
    let children_arr = children_val
        .as_array()
        .ok_or(VcsObjectError::UnexpectedType {
            expected: "children array",
        })?;
    if children_arr.len() > MAX_CHILDREN {
        return Err(VcsObjectError::TooManyChildren {
            count: children_arr.len(),
        });
    }
    let mut children = Vec::with_capacity(children_arr.len());
    for item in children_arr {
        let child_map = item.as_map().ok_or(VcsObjectError::UnexpectedType {
            expected: "child map",
        })?;
        children.push(decode_child_map(child_map)?);
    }
    let license = match map.get(&2) {
        Some(v) => Some(v.as_tstr()?.to_string()),
        None => None,
    };
    let license_text = match map.get(&3) {
        Some(v) => Some(v.as_hash()?),
        None => None,
    };
    let tree = Tree {
        children,
        license,
        license_text,
    };
    validate_tree(&tree)?;
    Ok(tree)
}

fn decode_child_map(map: &UintKeyMap) -> Result<TreeChild, VcsObjectError> {
    for key in map.keys() {
        if *key > 2 {
            return Err(VcsObjectError::UnknownKey { key: *key });
        }
    }
    let local_id = map
        .get(&0)
        .ok_or(VcsObjectError::MissingRequired { field: "local_id" })?
        .as_tstr()?
        .to_string();
    let blake3 = map
        .get(&1)
        .ok_or(VcsObjectError::MissingRequired { field: "blake3" })?
        .as_hash()?;
    let trs = match map.get(&2) {
        Some(v) => Some(unpack_trs(v.as_bstr()?)?),
        None => None,
    };
    Ok(TreeChild {
        local_id,
        blake3,
        trs,
    })
}

fn decode_commit_map(map: &UintKeyMap) -> Result<Commit, VcsObjectError> {
    for key in map.keys() {
        if *key > 6 {
            return Err(VcsObjectError::UnknownKey { key: *key });
        }
    }
    let tree = map
        .get(&1)
        .ok_or(VcsObjectError::MissingRequired { field: "tree" })?
        .as_hash()?;
    let parents_val = map
        .get(&2)
        .ok_or(VcsObjectError::MissingRequired { field: "parents" })?;
    let parents_arr = parents_val
        .as_array()
        .ok_or(VcsObjectError::UnexpectedType {
            expected: "parents array",
        })?;
    if parents_arr.len() > 2 {
        return Err(VcsObjectError::TooManyParents {
            count: parents_arr.len(),
        });
    }
    let mut parents = Vec::with_capacity(parents_arr.len());
    for p in parents_arr {
        parents.push(p.as_hash()?);
    }
    let generation = map
        .get(&3)
        .ok_or(VcsObjectError::MissingRequired {
            field: "generation",
        })?
        .as_uint()
        .ok_or(VcsObjectError::UnexpectedType {
            expected: "generation uint",
        })?;
    let author_sub = map
        .get(&4)
        .ok_or(VcsObjectError::MissingRequired {
            field: "author_sub",
        })?
        .as_tstr()?
        .to_string();
    let created_at_ms = map
        .get(&5)
        .ok_or(VcsObjectError::MissingRequired {
            field: "created_at_ms",
        })?
        .as_uint()
        .ok_or(VcsObjectError::UnexpectedType {
            expected: "created_at_ms uint",
        })?;
    let message = map
        .get(&6)
        .ok_or(VcsObjectError::MissingRequired { field: "message" })?
        .as_tstr()?
        .to_string();
    let commit = Commit {
        tree,
        parents,
        generation,
        author_sub,
        created_at_ms,
        message,
    };
    validate_commit(&commit)?;
    Ok(commit)
}
