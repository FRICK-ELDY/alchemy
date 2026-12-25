//! Unit tests for native FBX binary parsing, extraction, and GLB normalization (s-1157).

#![forbid(unsafe_code)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use alchemy_client_core::avatar_import::AvatarStructureClassification;

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::avatar_import::pipeline::{prepare_and_classify_avatar_drop, AvatarImportPrepareError};
use crate::mesh::load_skinned_mesh_from_glb_with_budget;

use super::zlib::{compress_zlib_stored, decompress_zlib_bounded};
use super::{fbx_to_normalized_glb, validate_fbx_header, FbxImportError};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const REQUIRED_BONES: [&str; 15] = [
    "Hips",
    "Spine",
    "Head",
    "LeftUpperArm",
    "LeftLowerArm",
    "LeftHand",
    "RightUpperArm",
    "RightLowerArm",
    "RightHand",
    "LeftUpperLeg",
    "LeftLowerLeg",
    "LeftFoot",
    "RightUpperLeg",
    "RightLowerLeg",
    "RightFoot",
];

/// Minimal FBX 7.4 binary writer for deterministic unit test fixtures.
struct FbxNodeSpec {
    name: String,
    props: Vec<FbxPropSpec>,
    children: Vec<FbxNodeSpec>,
}

enum FbxPropSpec {
    I64(i64),
    Str(String),
    Raw(Vec<u8>),
    I32Array(Vec<i32>, bool),
    F64Array(Vec<f64>, bool),
}

impl FbxNodeSpec {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            props: Vec::new(),
            children: Vec::new(),
        }
    }

    fn prop(mut self, p: FbxPropSpec) -> Self {
        self.props.push(p);
        self
    }

    fn child(mut self, c: FbxNodeSpec) -> Self {
        self.children.push(c);
        self
    }
}

fn encode_fbx74(top_nodes: &[FbxNodeSpec]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"Kaydara FBX Binary  \0\x1a\0");
    buf.extend_from_slice(&7400u32.to_le_bytes());
    for node in top_nodes {
        write_node(&mut buf, node);
    }
    buf.extend_from_slice(&[0u8; 13]); // top-level sentinel
    buf
}

fn write_node(buf: &mut Vec<u8>, node: &FbxNodeSpec) {
    let start_pos = buf.len();
    buf.extend_from_slice(&[0u8; 12]); // placeholder: end_offset, num_props, prop_len
    buf.push(node.name.len() as u8);
    buf.extend_from_slice(node.name.as_bytes());

    let props_start = buf.len();
    for p in &node.props {
        write_prop(buf, p);
    }
    let prop_len = (buf.len() - props_start) as u32;

    if !node.children.is_empty() {
        for c in &node.children {
            write_node(buf, c);
        }
        buf.extend_from_slice(&[0u8; 13]); // children sentinel
    }

    let end_offset = buf.len() as u32;
    buf[start_pos..start_pos + 4].copy_from_slice(&end_offset.to_le_bytes());
    buf[start_pos + 4..start_pos + 8].copy_from_slice(&(node.props.len() as u32).to_le_bytes());
    buf[start_pos + 8..start_pos + 12].copy_from_slice(&prop_len.to_le_bytes());
}

fn write_prop(buf: &mut Vec<u8>, prop: &FbxPropSpec) {
    match prop {
        FbxPropSpec::I64(v) => {
            buf.push(b'L');
            buf.extend_from_slice(&v.to_le_bytes());
        }
        FbxPropSpec::Str(s) => {
            buf.push(b'S');
            buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        }
        FbxPropSpec::Raw(b) => {
            buf.push(b'R');
            buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
            buf.extend_from_slice(b);
        }
        FbxPropSpec::I32Array(vals, compress) => {
            buf.push(b'i');
            let mut raw = Vec::with_capacity(vals.len() * 4);
            for v in vals {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            write_array_payload(buf, vals.len() as u32, &raw, *compress);
        }
        FbxPropSpec::F64Array(vals, compress) => {
            buf.push(b'd');
            let mut raw = Vec::with_capacity(vals.len() * 8);
            for v in vals {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            write_array_payload(buf, vals.len() as u32, &raw, *compress);
        }
    }
}

fn write_array_payload(buf: &mut Vec<u8>, count: u32, raw: &[u8], compress: bool) {
    buf.extend_from_slice(&count.to_le_bytes());
    if compress {
        let z = compress_zlib_stored(raw);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(z.len() as u32).to_le_bytes());
        buf.extend_from_slice(&z);
    } else {
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        buf.extend_from_slice(raw);
    }
}

fn minimal_png_bytes() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&[255, 255, 255, 255])?;
    }
    Ok(out)
}

fn build_humanoid_fbx(
    compress_arrays: bool,
    embed_png: bool,
    rel_texture: Option<&str>,
    inject_nan: bool,
    broken_bone_ref: bool,
) -> Vec<u8> {
    let mut objects = FbxNodeSpec::new("Objects");
    let mut conns = FbxNodeSpec::new("Connections");

    let x0 = if inject_nan { f64::NAN } else { 0.0 };
    let geom = FbxNodeSpec::new("Geometry")
        .prop(FbxPropSpec::I64(100))
        .prop(FbxPropSpec::Str("Geometry::Body".to_string()))
        .prop(FbxPropSpec::Str("Mesh".to_string()))
        .child(FbxNodeSpec::new("Vertices").prop(FbxPropSpec::F64Array(
            vec![x0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 1.5, 0.0],
            compress_arrays,
        )))
        .child(
            FbxNodeSpec::new("PolygonVertexIndex")
                .prop(FbxPropSpec::I32Array(vec![0, 1, -3], compress_arrays)),
        );
    objects = objects.child(geom);

    // BlendShape target connected via BlendShape -> BlendShapeChannel -> Shape
    let shape = FbxNodeSpec::new("Geometry")
        .prop(FbxPropSpec::I64(101))
        .prop(FbxPropSpec::Str("Geometry::Blink".to_string()))
        .prop(FbxPropSpec::Str("Shape".to_string()))
        .child(FbxNodeSpec::new("Indexes").prop(FbxPropSpec::I32Array(vec![2], false)))
        .child(
            FbxNodeSpec::new("Vertices").prop(FbxPropSpec::F64Array(vec![0.0, 0.05, 0.0], false)),
        );
    let bs_deformer = FbxNodeSpec::new("Deformer")
        .prop(FbxPropSpec::I64(102))
        .prop(FbxPropSpec::Str("Deformer::BlendShape".to_string()))
        .prop(FbxPropSpec::Str("BlendShape".to_string()));
    let bs_channel = FbxNodeSpec::new("Deformer")
        .prop(FbxPropSpec::I64(103))
        .prop(FbxPropSpec::Str("SubDeformer::Blink".to_string()))
        .prop(FbxPropSpec::Str("BlendShapeChannel".to_string()));
    objects = objects.child(shape).child(bs_deformer).child(bs_channel);
    conns = conns
        .child(
            FbxNodeSpec::new("C")
                .prop(FbxPropSpec::Str("OO".to_string()))
                .prop(FbxPropSpec::I64(102))
                .prop(FbxPropSpec::I64(100)),
        )
        .child(
            FbxNodeSpec::new("C")
                .prop(FbxPropSpec::Str("OO".to_string()))
                .prop(FbxPropSpec::I64(103))
                .prop(FbxPropSpec::I64(102)),
        )
        .child(
            FbxNodeSpec::new("C")
                .prop(FbxPropSpec::Str("OO".to_string()))
                .prop(FbxPropSpec::I64(101))
                .prop(FbxPropSpec::I64(103)),
        );

    // Mesh Model
    let mesh_model = FbxNodeSpec::new("Model")
        .prop(FbxPropSpec::I64(200))
        .prop(FbxPropSpec::Str("Model::AvatarMesh".to_string()))
        .prop(FbxPropSpec::Str("Mesh".to_string()));
    objects = objects.child(mesh_model);
    conns = conns.child(
        FbxNodeSpec::new("C")
            .prop(FbxPropSpec::Str("OO".to_string()))
            .prop(FbxPropSpec::I64(100))
            .prop(FbxPropSpec::I64(200)),
    );

    // Skin deformer
    let skin = FbxNodeSpec::new("Deformer")
        .prop(FbxPropSpec::I64(300))
        .prop(FbxPropSpec::Str("Deformer::Skin".to_string()))
        .prop(FbxPropSpec::Str("Skin".to_string()));
    objects = objects.child(skin);
    conns = conns.child(
        FbxNodeSpec::new("C")
            .prop(FbxPropSpec::Str("OO".to_string()))
            .prop(FbxPropSpec::I64(300))
            .prop(FbxPropSpec::I64(100)),
    );

    // 15 required humanoid bones + clusters
    for (idx, bone_name) in REQUIRED_BONES.iter().enumerate() {
        let model_id = 1000 + idx as i64;
        let cluster_id = 2000 + idx as i64;
        let model = FbxNodeSpec::new("Model")
            .prop(FbxPropSpec::I64(model_id))
            .prop(FbxPropSpec::Str(format!("Model::{bone_name}")))
            .prop(FbxPropSpec::Str("LimbNode".to_string()));
        objects = objects.child(model);

        if idx > 0 {
            conns = conns.child(
                FbxNodeSpec::new("C")
                    .prop(FbxPropSpec::Str("OO".to_string()))
                    .prop(FbxPropSpec::I64(model_id))
                    .prop(FbxPropSpec::I64(1000)),
            );
        }

        let cluster = FbxNodeSpec::new("Deformer")
            .prop(FbxPropSpec::I64(cluster_id))
            .prop(FbxPropSpec::Str(format!("SubDeformer::{bone_name}")))
            .prop(FbxPropSpec::Str("Cluster".to_string()))
            .child(FbxNodeSpec::new("Indexes").prop(FbxPropSpec::I32Array(vec![0, 1, 2], false)))
            .child(
                FbxNodeSpec::new("Weights").prop(FbxPropSpec::F64Array(vec![1.0, 1.0, 1.0], false)),
            );
        objects = objects.child(cluster);

        conns = conns.child(
            FbxNodeSpec::new("C")
                .prop(FbxPropSpec::Str("OO".to_string()))
                .prop(FbxPropSpec::I64(cluster_id))
                .prop(FbxPropSpec::I64(300)),
        );
        let linked_bone = if broken_bone_ref && idx == 0 {
            999_999
        } else {
            model_id
        };
        conns = conns.child(
            FbxNodeSpec::new("C")
                .prop(FbxPropSpec::Str("OO".to_string()))
                .prop(FbxPropSpec::I64(linked_bone))
                .prop(FbxPropSpec::I64(cluster_id)),
        );
    }

    if embed_png {
        let png_bytes = minimal_png_bytes().unwrap_or_default();
        let video = FbxNodeSpec::new("Video")
            .prop(FbxPropSpec::I64(4000))
            .prop(FbxPropSpec::Str("Video::Albedo".to_string()))
            .prop(FbxPropSpec::Str("Clip".to_string()))
            .child(FbxNodeSpec::new("Content").prop(FbxPropSpec::Raw(png_bytes)));
        objects = objects.child(video);
    } else if let Some(rel) = rel_texture {
        let video = FbxNodeSpec::new("Video")
            .prop(FbxPropSpec::I64(4000))
            .prop(FbxPropSpec::Str("Video::Albedo".to_string()))
            .prop(FbxPropSpec::Str("Clip".to_string()))
            .child(FbxNodeSpec::new("RelativeFilename").prop(FbxPropSpec::Str(rel.to_string())));
        objects = objects.child(video);
    }

    encode_fbx74(&[objects, conns])
}

fn make_temp_dir(label: &str) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "alchemy_fbx_test_{label}_{}_{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[test]
fn humanoid_fbx_with_zlib_blendshape_and_embedded_png_classifies_as_avatar(
) -> Result<(), Box<dyn std::error::Error>> {
    let fbx = build_humanoid_fbx(true, true, None, false, false);
    assert_eq!(validate_fbx_header(&fbx), Ok(7400));

    let dir = make_temp_dir("humanoid")?;
    let path = dir.join("hero.fbx");
    std::fs::write(&path, &fbx)?;

    let mut budget = AssetDecodeBudget::standard();
    let prepared = prepare_and_classify_avatar_drop(&path, &mut budget)?;
    assert_eq!(
        prepared.mesh.classification,
        AvatarStructureClassification::Avatar
    );
    assert_eq!(prepared.mesh.blend_shapes.len(), 1);
    assert_eq!(prepared.mesh.blend_shapes[0].name.as_deref(), Some("Blink"));

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn humanoid_fbx_with_safe_relative_texture_loads() -> Result<(), Box<dyn std::error::Error>> {
    let dir = make_temp_dir("reltex")?;
    std::fs::write(dir.join("albedo.png"), minimal_png_bytes()?)?;
    let fbx = build_humanoid_fbx(false, false, Some("albedo.png"), false, false);
    let path = dir.join("hero.fbx");
    std::fs::write(&path, &fbx)?;

    let mut budget = AssetDecodeBudget::standard();
    let glb = fbx_to_normalized_glb(&path, &fbx, &mut budget)?;
    let mesh = load_skinned_mesh_from_glb_with_budget(&glb, &mut AssetDecodeBudget::standard())?;
    assert_eq!(mesh.classification, AvatarStructureClassification::Avatar);

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn non_avatar_fbx_is_rejected_before_upload() -> Result<(), Box<dyn std::error::Error>> {
    let geom = FbxNodeSpec::new("Geometry")
        .prop(FbxPropSpec::I64(100))
        .prop(FbxPropSpec::Str("Geometry::Crate".to_string()))
        .prop(FbxPropSpec::Str("Mesh".to_string()))
        .child(FbxNodeSpec::new("Vertices").prop(FbxPropSpec::F64Array(
            vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            false,
        )))
        .child(
            FbxNodeSpec::new("PolygonVertexIndex")
                .prop(FbxPropSpec::I32Array(vec![0, 1, -3], false)),
        );
    let objects = FbxNodeSpec::new("Objects").child(geom);
    let fbx = encode_fbx74(&[objects]);

    let dir = make_temp_dir("non_avatar")?;
    let path = dir.join("crate.fbx");
    std::fs::write(&path, &fbx)?;

    let mut budget = AssetDecodeBudget::standard();
    let res = prepare_and_classify_avatar_drop(&path, &mut budget);
    assert!(matches!(res, Err(AvatarImportPrepareError::NonAvatar(_))));

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn adversarial_fbx_inputs_fail_closed() -> Result<(), Box<dyn std::error::Error>> {
    let dir = make_temp_dir("adversarial")?;
    let path = dir.join("bad.fbx");

    // 1. Corrupted header
    assert_eq!(
        validate_fbx_header(b"not an fbx file"),
        Err(FbxImportError::InvalidHeader)
    );

    // 2. Path traversal texture
    let traversal = build_humanoid_fbx(false, false, Some("../secret.png"), false, false);
    let err = fbx_to_normalized_glb(&path, &traversal, &mut AssetDecodeBudget::standard());
    assert_eq!(err, Err(FbxImportError::UnsafeTexturePath));

    // 3. NaN vertex coordinate
    let nan_fbx = build_humanoid_fbx(false, false, None, true, false);
    let err = fbx_to_normalized_glb(&path, &nan_fbx, &mut AssetDecodeBudget::standard());
    assert_eq!(err, Err(FbxImportError::NonFiniteValue));

    // 4. Invalid bone reference
    let bad_bone = build_humanoid_fbx(false, false, None, false, true);
    let err = fbx_to_normalized_glb(&path, &bad_bone, &mut AssetDecodeBudget::standard());
    assert_eq!(err, Err(FbxImportError::InvalidBoneReference));

    // 5. Budget exceeded
    let ok_fbx = build_humanoid_fbx(false, false, None, false, false);
    let mut tiny_budget = AssetDecodeBudget::standard();
    tiny_budget.max_input_bytes = 64;
    let err = fbx_to_normalized_glb(Path::new("tiny.fbx"), &ok_fbx, &mut tiny_budget);
    assert_eq!(err, Err(FbxImportError::BudgetExceeded));

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn zlib_fixed_huffman_decompresses_and_rejects_zip_bomb() -> Result<(), Box<dyn std::error::Error>>
{
    // Valid zlib stream using Fixed Huffman (btype=1) encoding 1024 zero bytes:
    // zlib header (78 9c) + deflate fixed huffman (0x00 literal + backreference dist=1 len=258 x3 + len=249 + EOB) + Adler32(1024 zeros = 0x04000001).
    let compressed_1024_zeros: &[u8] = &[
        0x78, 0x9C, 0x63, 0x60, 0x18, 0x05, 0xA3, 0x60, 0x14, 0x8C, 0x54, 0x00, 0x00, 0x04, 0x00,
        0x00, 0x01,
    ];
    let ok = decompress_zlib_bounded(compressed_1024_zeros, 1024)?;
    assert_eq!(ok.len(), 1024);
    assert!(ok.iter().all(|&b| b == 0));

    // Zip-bomb guard: fail-closed with BudgetExceeded when max_output_bytes is smaller than inflated size.
    let err = decompress_zlib_bounded(compressed_1024_zeros, 128);
    assert_eq!(err, Err(FbxImportError::BudgetExceeded));
    Ok(())
}

#[test]
fn cluster_nonfinite_det_or_inverse_falls_back_to_identity(
) -> Result<(), Box<dyn std::error::Error>> {
    use super::binary::{FbxNode, FbxProperty};
    use super::geometry::parse_cluster;

    let make_cluster = |mat: Vec<f64>| FbxNode {
        name: "Deformer".to_string(),
        properties: vec![],
        children: vec![FbxNode {
            name: "TransformLink".to_string(),
            properties: vec![FbxProperty::F64Array(mat)],
            children: vec![],
        }],
    };
    let identity = glam::Mat4::IDENTITY.to_cols_array();

    // Determinant overflows to +inf
    let det_inf = parse_cluster(&make_cluster(vec![
        1e20, 0.0, 0.0, 0.0, 0.0, 1e20, 0.0, 0.0, 0.0, 0.0, 1e20, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]))?;
    assert_eq!(det_inf.inv_bind, identity);

    // Finite determinant > 1e-8, but inverse translation overflows to -inf
    let inv_mat_vals = vec![
        1e-2, 0.0, 0.0, 0.0, 0.0, 1e-2, 0.0, 0.0, 0.0, 0.0, 1e-2, 0.0, 1e37, 0.0, 0.0, 1.0,
    ];
    let inv_mat_f32: [f32; 16] = [
        1e-2, 0.0, 0.0, 0.0, 0.0, 1e-2, 0.0, 0.0, 0.0, 0.0, 1e-2, 0.0, 1e37, 0.0, 0.0, 1.0,
    ];
    let check_m = glam::Mat4::from_cols_array(&inv_mat_f32);
    assert!(check_m.determinant().is_finite() && check_m.determinant().abs() > 1e-8);
    assert!(!check_m
        .inverse()
        .to_cols_array()
        .iter()
        .all(|v| v.is_finite()));
    let inv_nonfinite = parse_cluster(&make_cluster(inv_mat_vals))?;
    assert_eq!(inv_nonfinite.inv_bind, identity);
    Ok(())
}

#[test]
fn multi_geometry_strict_connections_and_embedded_video_priority(
) -> Result<(), Box<dyn std::error::Error>> {
    let conn = |child: i64, parent: i64| {
        FbxNodeSpec::new("C")
            .prop(FbxPropSpec::Str("OO".to_string()))
            .prop(FbxPropSpec::I64(child))
            .prop(FbxPropSpec::I64(parent))
    };
    // Geometry 100 (primary, 3 verts, NO skin, 1 shape 101)
    // Geometry 200 (secondary, 4 verts, HAS skin 300 + shape 201 with index=3 out of range for geom 100)
    // External Texture node appears BEFORE embedded Video node.
    let objects = FbxNodeSpec::new("Objects")
        .child(
            FbxNodeSpec::new("Texture")
                .prop(FbxPropSpec::I64(3999))
                .child(
                    FbxNodeSpec::new("RelativeFilename")
                        .prop(FbxPropSpec::Str("../blocked.png".to_string())),
                ),
        )
        .child(
            FbxNodeSpec::new("Video")
                .prop(FbxPropSpec::I64(4000))
                .child(FbxNodeSpec::new("Content").prop(FbxPropSpec::Raw(minimal_png_bytes()?))),
        )
        .child(
            FbxNodeSpec::new("Geometry")
                .prop(FbxPropSpec::I64(100))
                .prop(FbxPropSpec::Str("Geometry::Primary".to_string()))
                .prop(FbxPropSpec::Str("Mesh".to_string()))
                .child(FbxNodeSpec::new("Vertices").prop(FbxPropSpec::F64Array(
                    vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    false,
                )))
                .child(
                    FbxNodeSpec::new("PolygonVertexIndex")
                        .prop(FbxPropSpec::I32Array(vec![0, 1, -3], false)),
                ),
        )
        .child(
            FbxNodeSpec::new("Geometry")
                .prop(FbxPropSpec::I64(200))
                .prop(FbxPropSpec::Str("Geometry::Secondary".to_string()))
                .prop(FbxPropSpec::Str("Mesh".to_string()))
                .child(FbxNodeSpec::new("Vertices").prop(FbxPropSpec::F64Array(
                    vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0],
                    false,
                )))
                .child(
                    FbxNodeSpec::new("PolygonVertexIndex")
                        .prop(FbxPropSpec::I32Array(vec![0, 1, -3], false)),
                ),
        )
        .child(
            FbxNodeSpec::new("Geometry")
                .prop(FbxPropSpec::I64(101))
                .prop(FbxPropSpec::Str("Geometry::PrimaryBlink".to_string()))
                .prop(FbxPropSpec::Str("Shape".to_string()))
                .child(FbxNodeSpec::new("Indexes").prop(FbxPropSpec::I32Array(vec![1], false)))
                .child(
                    FbxNodeSpec::new("Vertices")
                        .prop(FbxPropSpec::F64Array(vec![0.0, 0.1, 0.0], false)),
                ),
        )
        .child(
            FbxNodeSpec::new("Geometry")
                .prop(FbxPropSpec::I64(201))
                .prop(FbxPropSpec::Str("Geometry::SecondaryShape".to_string()))
                .prop(FbxPropSpec::Str("Shape".to_string()))
                .child(FbxNodeSpec::new("Indexes").prop(FbxPropSpec::I32Array(vec![3], false)))
                .child(
                    FbxNodeSpec::new("Vertices")
                        .prop(FbxPropSpec::F64Array(vec![0.0, 0.2, 0.0], false)),
                ),
        )
        .child(
            FbxNodeSpec::new("Deformer")
                .prop(FbxPropSpec::I64(102))
                .prop(FbxPropSpec::Str("Deformer::BS1".to_string()))
                .prop(FbxPropSpec::Str("BlendShape".to_string())),
        )
        .child(
            FbxNodeSpec::new("Deformer")
                .prop(FbxPropSpec::I64(202))
                .prop(FbxPropSpec::Str("Deformer::BS2".to_string()))
                .prop(FbxPropSpec::Str("BlendShape".to_string())),
        )
        .child(
            FbxNodeSpec::new("Deformer")
                .prop(FbxPropSpec::I64(300))
                .prop(FbxPropSpec::Str("Deformer::Skin2".to_string()))
                .prop(FbxPropSpec::Str("Skin".to_string())),
        )
        .child(
            FbxNodeSpec::new("Deformer")
                .prop(FbxPropSpec::I64(301))
                .prop(FbxPropSpec::Str("SubDeformer::Bone2".to_string()))
                .prop(FbxPropSpec::Str("Cluster".to_string()))
                .child(FbxNodeSpec::new("Indexes").prop(FbxPropSpec::I32Array(vec![3], false)))
                .child(FbxNodeSpec::new("Weights").prop(FbxPropSpec::F64Array(vec![1.0], false))),
        )
        .child(
            FbxNodeSpec::new("Model")
                .prop(FbxPropSpec::I64(1000))
                .prop(FbxPropSpec::Str("Model::Hips".to_string()))
                .prop(FbxPropSpec::Str("LimbNode".to_string())),
        );
    let conns = FbxNodeSpec::new("Connections")
        .child(conn(102, 100))
        .child(conn(101, 102))
        .child(conn(202, 200))
        .child(conn(201, 202))
        .child(conn(300, 200))
        .child(conn(301, 300))
        .child(conn(1000, 301));

    let fbx = encode_fbx74(&[objects, conns]);
    let glb = fbx_to_normalized_glb(
        Path::new("multi.fbx"),
        &fbx,
        &mut AssetDecodeBudget::standard(),
    )?;
    let mesh = load_skinned_mesh_from_glb_with_budget(&glb, &mut AssetDecodeBudget::standard())?;
    assert_eq!(mesh.blend_shapes.len(), 1);
    assert_eq!(mesh.blend_shapes[0].name.as_deref(), Some("PrimaryBlink"));
    assert!(mesh.skeleton.joints.is_empty());
    assert!(mesh.base_color.is_some());
    Ok(())
}

#[test]
fn fbx75_64bit_header_rejects_out_of_bounds_u64() {
    let mut fbx = Vec::new();
    fbx.extend_from_slice(b"Kaydara FBX Binary  \0\x1a\0");
    fbx.extend_from_slice(&7500u32.to_le_bytes());
    fbx.extend_from_slice(&u64::MAX.to_le_bytes()); // end_offset
    fbx.extend_from_slice(&0u64.to_le_bytes()); // num_properties
    fbx.extend_from_slice(&0u64.to_le_bytes()); // property_list_len
    fbx.push(0u8); // name_len
    let err = fbx_to_normalized_glb(
        Path::new("v75.fbx"),
        &fbx,
        &mut AssetDecodeBudget::standard(),
    );
    assert_eq!(err, Err(FbxImportError::MalformedBinary));
}
