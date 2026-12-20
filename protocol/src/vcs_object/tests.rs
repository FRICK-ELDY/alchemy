use super::model::pack_trs;
use super::*;

fn sample_hash(seed: u8) -> ObjectHash {
    [seed; HASH_LEN]
}

fn sample_tree() -> Tree {
    Tree {
        children: vec![
            TreeChild {
                local_id: "hat".into(),
                blake3: sample_hash(0x11),
                trs: Some([1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]),
            },
            TreeChild {
                local_id: "pin".into(),
                blake3: sample_hash(0x22),
                trs: None,
            },
        ],
        license: Some("CC-BY-4.0".into()),
        license_text: None,
    }
}

fn sample_commit(tree_hash: ObjectHash) -> Commit {
    Commit {
        tree: tree_hash,
        parents: vec![],
        generation: 1,
        author_sub: "user-123".into(),
        created_at_ms: 1_763_172_000_000,
        message: "帽子の色を変更".into(),
    }
}

#[test]
fn tree_round_trip_stable_hash() {
    let tree = sample_tree();
    let bytes = encode_tree(&tree).expect("encode");
    let hash1 = object_id_hex(&bytes);
    let decoded = strict_decode(&bytes).expect("decode");
    match decoded {
        DecodedObject::Tree(t) => {
            assert_eq!(t, tree);
            let bytes2 = encode_tree(&t).unwrap();
            assert_eq!(bytes, bytes2);
            assert_eq!(hash1, object_id_hex(&bytes2));
        }
        _ => panic!("expected tree"),
    }
}

#[test]
fn commit_round_trip() {
    let tree_bytes = encode_tree(&sample_tree()).unwrap();
    let tree_hash = object_id(&tree_bytes);
    let commit = sample_commit(tree_hash);
    let bytes = encode_commit(&commit).unwrap();
    match strict_decode(&bytes).unwrap() {
        DecodedObject::Commit(c) => assert_eq!(c, commit),
        _ => panic!("expected commit"),
    }
}

#[test]
fn rejects_unsorted_children() {
    let mut tree = sample_tree();
    tree.children.swap(0, 1);
    assert!(matches!(
        encode_tree(&tree),
        Err(VcsObjectError::LocalIdUnsortedOrDuplicate)
    ));
}

#[test]
fn rejects_non_canonical_map_head() {
    let bytes = encode_tree(&sample_tree()).unwrap();
    assert_eq!(bytes[0], 0xa3, "sample tree is a 3-key map");
    let mut bad = bytes.clone();
    // Non-shortest length: 0xb8 0x03 instead of 0xa3.
    bad[0] = 0xb8;
    bad.insert(1, 0x03);
    assert!(matches!(
        strict_decode(&bad),
        Err(VcsObjectError::NonCanonicalHead)
    ));
}

#[test]
fn rejects_unknown_tree_key() {
    // map(3): kind=1, children=[], key 99 = 0
    let bytes = hex::decode("a300010180186300").unwrap();
    assert!(matches!(
        strict_decode(&bytes),
        Err(VcsObjectError::UnknownKey { key: 99 })
    ));
}

#[test]
fn rejects_negative_int_major() {
    // map(1): key 0 = negative int -1 (major 1, arg 0) — profile forbidden
    let bytes = hex::decode("a10020").unwrap();
    assert!(matches!(
        strict_decode(&bytes),
        Err(VcsObjectError::UnsupportedMajor { major: 1 })
    ));
}

#[test]
fn rejects_huge_array_length_without_oom() {
    // kind=1, children = array claiming 0xffffffff items (no payload)
    let bytes = hex::decode("a20001019affffffff").unwrap();
    assert!(matches!(
        strict_decode(&bytes),
        Err(VcsObjectError::LengthArgTooLarge { .. })
    ));
}

#[test]
fn rejects_trailing_bytes() {
    let mut bytes = encode_tree(&sample_tree()).unwrap();
    bytes.push(0x00);
    assert!(matches!(
        strict_decode(&bytes),
        Err(VcsObjectError::TrailingBytes)
    ));
}

#[test]
fn rejects_root_generation_not_one() {
    let mut c = sample_commit(sample_hash(1));
    c.generation = 2;
    assert!(matches!(
        encode_commit(&c),
        Err(VcsObjectError::InvalidGeneration { generation: 2 })
    ));
}

#[test]
fn rejects_generation_zero() {
    let mut c = sample_commit(sample_hash(1));
    c.parents = vec![sample_hash(2)];
    c.generation = 0;
    assert!(matches!(
        encode_commit(&c),
        Err(VcsObjectError::InvalidGeneration { generation: 0 })
    ));
}

#[test]
fn rejects_nan_trs_on_encode() {
    let mut tree = sample_tree();
    tree.children[0].trs = Some([f32::NAN; 10]);
    assert!(matches!(
        encode_tree(&tree),
        Err(VcsObjectError::BadTrsFloat)
    ));
}

#[test]
fn encode_normalizes_neg_zero() {
    let mut tree = sample_tree();
    let mut trs = [0.0f32; 10];
    trs[0] = -0.0;
    trs[6] = 1.0;
    trs[7] = 1.0;
    trs[8] = 1.0;
    trs[9] = 1.0;
    tree.children[0].trs = Some(trs);
    let bytes = encode_tree(&tree).unwrap();
    match strict_decode(&bytes).unwrap() {
        DecodedObject::Tree(t) => {
            let packed = pack_trs(t.children[0].trs.as_ref().unwrap()).unwrap();
            assert_eq!(&packed[0..4], &0.0f32.to_le_bytes());
        }
        _ => panic!("tree"),
    }
}

#[test]
fn rejects_author_pipe() {
    let mut c = sample_commit(sample_hash(1));
    c.author_sub = "a|b".into();
    assert!(matches!(
        encode_commit(&c),
        Err(VcsObjectError::AuthorSubForbiddenChar)
    ));
}

#[test]
fn verify_summary_tree() {
    let bytes = encode_tree(&sample_tree()).unwrap();
    let summary = verify(&bytes).unwrap();
    assert_eq!(summary.kind, ObjectKind::Tree);
    assert_eq!(summary.child_blake3s.len(), 2);
    assert_eq!(summary.license.as_deref(), Some("CC-BY-4.0"));
    assert_eq!(summary.hash, object_id(&bytes));
}

fn load_golden(name: &str) -> (Vec<u8>, String) {
    let dir = format!("{}/testdata/vcs_object", env!("CARGO_MANIFEST_DIR"));
    let hex = std::fs::read_to_string(format!("{dir}/{name}.cbor.hex"))
        .unwrap()
        .trim()
        .to_string();
    let hash = std::fs::read_to_string(format!("{dir}/{name}.blake3"))
        .unwrap()
        .trim()
        .to_string();
    let bytes = hex::decode(&hex).expect("golden hex");
    (bytes, hash)
}

#[test]
fn golden_tree_minimal() {
    let (bytes, expect_hash) = load_golden("tree_minimal");
    assert_eq!(object_id_hex(&bytes), expect_hash);
    match strict_decode(&bytes).unwrap() {
        DecodedObject::Tree(t) => {
            assert_eq!(t.children.len(), 1);
            assert_eq!(t.children[0].local_id, "a");
            assert_eq!(encode_tree(&t).unwrap(), bytes);
        }
        _ => panic!("expected tree"),
    }
}

#[test]
fn golden_tree_licensed() {
    let (bytes, expect_hash) = load_golden("tree_licensed");
    assert_eq!(object_id_hex(&bytes), expect_hash);
    match strict_decode(&bytes).unwrap() {
        DecodedObject::Tree(t) => {
            assert_eq!(t.license.as_deref(), Some("CC-BY-4.0"));
            assert_eq!(t.children.len(), 2);
            assert_eq!(encode_tree(&t).unwrap(), bytes);
        }
        _ => panic!("expected tree"),
    }
}

#[test]
fn golden_commit_root() {
    let (bytes, expect_hash) = load_golden("commit_root");
    assert_eq!(object_id_hex(&bytes), expect_hash);
    match strict_decode(&bytes).unwrap() {
        DecodedObject::Commit(c) => {
            assert_eq!(c.generation, 1);
            assert_eq!(c.author_sub, "user-123");
            assert_eq!(c.message, "init");
            assert!(c.parents.is_empty());
            assert_eq!(encode_commit(&c).unwrap(), bytes);
        }
        _ => panic!("expected commit"),
    }
}

#[test]
fn rejects_duplicate_parent() {
    let mut c = sample_commit(sample_hash(1));
    let p = sample_hash(9);
    c.parents = vec![p, p];
    assert!(matches!(
        encode_commit(&c),
        Err(VcsObjectError::DuplicateParent)
    ));
}

#[test]
fn rejects_empty_object() {
    assert!(matches!(strict_decode(&[]), Err(VcsObjectError::Empty)));
}

#[test]
fn rejects_empty_license() {
    let mut tree = sample_tree();
    tree.license = Some(String::new());
    assert!(matches!(
        encode_tree(&tree),
        Err(VcsObjectError::LicenseEmpty)
    ));
}

#[test]
fn rejects_huge_map_length_with_two_byte_floor() {
    // Canonical map head for 64 pairs (0xb8 0x40) + only 10 payload bytes.
    // 1-byte floor would allow n=64; 2-byte floor requires ≥128 → LengthArgTooLarge.
    let mut bytes = vec![0xb8, 0x40];
    bytes.extend_from_slice(&[0u8; 10]);
    assert!(matches!(
        strict_decode(&bytes),
        Err(VcsObjectError::LengthArgTooLarge { arg: 64 })
    ));
}
