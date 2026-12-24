use std::sync::Arc;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::image_budget::{ensure_decoded_matches_header, probe_image_dimensions};
use super::*;

const FIXTURE: &[u8] = include_bytes!("../../../fixtures/Coin_PolygonalMind.glb");

#[test]
fn coin_blake3_matches() {
    assert_eq!(blake3_hex(FIXTURE), COIN_BLAKE3_HEX);
}

#[test]
fn coin_gltf_loads_vertices() {
    verify_blake3(FIXTURE, COIN_BLAKE3_HEX).unwrap();
    let mesh = load_mesh_from_glb(FIXTURE).unwrap();
    assert!(!mesh.positions.is_empty());
    assert!(!mesh.indices.is_empty());
    assert!(mesh.radius > 0.0);
}

#[test]
fn coin_flatten_loads_vertices() {
    let mesh = load_flattened_mesh_from_glb(FIXTURE).unwrap();
    assert!(!mesh.positions.is_empty());
    assert!(!mesh.indices.is_empty());
}

#[test]
fn coin_textured_flatten_has_submeshes() {
    let mesh = load_flattened_textured_from_glb(FIXTURE).unwrap();
    assert!(!mesh.submeshes.is_empty());
    assert_eq!(mesh.nodes.len(), 1);
    assert!(mesh.vertex_count() > 0);
    for s in &mesh.submeshes {
        assert_eq!(s.positions.len(), s.uvs.len());
        assert!(!s.indices.is_empty());
        assert_eq!(s.node_index, 0);
    }
}

#[test]
fn coin_rigged_empty_names_matches_flatten() {
    let flat = load_flattened_textured_from_glb(FIXTURE).unwrap();
    let rigged = load_textured_rigged_from_glb(FIXTURE, &[]).unwrap();
    assert_eq!(flat.submeshes.len(), rigged.submeshes.len());
    assert_eq!(flat.vertex_count(), rigged.vertex_count());
}

#[test]
fn placeholder_error_mesh_is_not_empty_and_not_coin() {
    let mesh = placeholder_error_mesh();
    assert_eq!(mesh.positions.len(), 24);
    assert_eq!(mesh.indices.len(), 36);
    assert!(mesh.radius > 0.0);
    // Distinct from Coin fixture vertex count (smoke: not a silent Coin swap).
    let coin = load_mesh_from_glb(FIXTURE).unwrap();
    assert_ne!(mesh.positions.len(), coin.positions.len());
}

#[test]
fn empty_shell_mesh_has_no_geometry() {
    let mesh = empty_shell_mesh();
    assert!(mesh.positions.is_empty());
    assert!(mesh.indices.is_empty());
}

#[test]
fn oversized_input_rejected_before_import() {
    let mut budget = AssetDecodeBudget::for_test(16, 1024, 100, 100, 100);
    let bomb = vec![0u8; 17];
    let err = load_mesh_from_glb_with_budget(&bomb, &mut budget).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("input") && msg.contains("budget"),
        "unexpected err: {msg}"
    );
}

#[test]
fn coin_rejected_when_vertex_budget_tiny() {
    let mut budget = AssetDecodeBudget::for_test(
        AssetDecodeBudget::standard().max_input_bytes,
        AssetDecodeBudget::standard().max_expanded_bytes,
        1, // Coin has many vertices
        AssetDecodeBudget::standard().max_indices,
        AssetDecodeBudget::standard().max_image_pixels,
    );
    let err = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("vertices"), "unexpected err: {msg}");
}

#[test]
fn coin_rejected_when_index_budget_tiny() {
    let mut budget = AssetDecodeBudget::for_test(
        AssetDecodeBudget::standard().max_input_bytes,
        AssetDecodeBudget::standard().max_expanded_bytes,
        AssetDecodeBudget::standard().max_vertices,
        1,
        AssetDecodeBudget::standard().max_image_pixels,
    );
    let err = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("indices"), "unexpected err: {msg}");
}

#[test]
fn coin_rejected_when_expanded_budget_tiny() {
    let mut budget = AssetDecodeBudget::for_test(
        AssetDecodeBudget::standard().max_input_bytes,
        64, // below Coin buffer payload
        AssetDecodeBudget::standard().max_vertices,
        AssetDecodeBudget::standard().max_indices,
        AssetDecodeBudget::standard().max_image_pixels,
    );
    let err = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("expanded"), "unexpected err: {msg}");
}

/// Minimal GLB: triangle(s) + TEXCOORD_0 + embedded 1×1 PNG baseColor (bufferView image).
fn tiny_textured_glb_bytes(primitive_count: usize) -> Vec<u8> {
    assert!(primitive_count >= 1);
    // 1×1 RGBA PNG (70 bytes)
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0xFC,
        0xCF, 0xC0, 0x50, 0x0F, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xA9, 0x8C, 0x21, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let mut bin = Vec::with_capacity(36 + 24 + PNG.len());
    for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    for p in [[0f32, 0.], [1., 0.], [0., 1.]] {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let png_off = bin.len();
    bin.extend_from_slice(PNG);
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let bin_len = bin.len();
    let prim = r#"{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}"#;
    let prims = std::iter::repeat_n(prim, primitive_count)
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(
        concat!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"#,
            r#""nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{prims}]}}],"#,
            r#""materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],"#,
            r#""textures":[{{"source":0}}],"images":[{{"bufferView":2,"mimeType":"image/png"}}],"#,
            r#""accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","max":[1,1,0],"min":[0,0,0]}},"#,
            r#"{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}}],"#,
            r#""bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},"#,
            r#"{{"buffer":0,"byteOffset":36,"byteLength":24}},"#,
            r#"{{"buffer":0,"byteOffset":{png_off},"byteLength":{png_len}}}],"#,
            r#""buffers":[{{"byteLength":{bin_len}}}]}}"#
        ),
        prims = prims,
        png_off = png_off,
        png_len = PNG.len(),
        bin_len = bin_len
    );
    let mut json_bytes = json.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x46546C67u32.to_le_bytes()); // glTF
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // JSON
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes()); // BIN
    out.extend_from_slice(&bin);
    out
}

#[test]
fn textured_rejected_when_pixel_budget_zero() {
    let bytes = tiny_textured_glb_bytes(1);
    let mut budget = AssetDecodeBudget::for_test(
        AssetDecodeBudget::standard().max_input_bytes,
        AssetDecodeBudget::standard().max_expanded_bytes,
        AssetDecodeBudget::standard().max_vertices,
        AssetDecodeBudget::standard().max_indices,
        0,
    );
    let err = load_flattened_textured_from_glb_with_budget(&bytes, &mut budget).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("image pixels"), "unexpected err: {msg}");
}

/// PNG with IHDR claiming 8192×8192 but a tiny IDAT — must fail on header budget
/// **before** a full pixel decode (x00d1 / P2-3).
fn png_huge_ihdr_tiny_idat() -> Vec<u8> {
    fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_data = Vec::with_capacity(4 + data.len());
        crc_data.extend_from_slice(tag);
        crc_data.extend_from_slice(data);
        out.extend_from_slice(&crc32fast_png(&crc_data).to_be_bytes());
        out
    }
    // ISO-3309 CRC used by PNG (poly 0xEDB88320).
    fn crc32fast_png(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&8192u32.to_be_bytes());
    ihdr.extend_from_slice(&8192u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    // Minimal/invalid IDAT is fine: we must not reach inflate.
    png.extend_from_slice(&chunk(b"IDAT", &[0x78, 0x01, 0x01, 0x00, 0x00, 0xFF, 0xFF]));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

fn tiny_glb_with_png(png: &[u8]) -> Vec<u8> {
    let mut bin = Vec::with_capacity(36 + 24 + png.len());
    for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    for p in [[0f32, 0.], [1., 0.], [0., 1.]] {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let png_off = bin.len();
    bin.extend_from_slice(png);
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let bin_len = bin.len();
    let json = format!(
        concat!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"#,
            r#""nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1}},"material":0}}]}}],"#,
            r#""materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],"#,
            r#""textures":[{{"source":0}}],"images":[{{"bufferView":2,"mimeType":"image/png"}}],"#,
            r#""accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","max":[1,1,0],"min":[0,0,0]}},"#,
            r#"{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}}],"#,
            r#""bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},"#,
            r#"{{"buffer":0,"byteOffset":36,"byteLength":24}},"#,
            r#"{{"buffer":0,"byteOffset":{png_off},"byteLength":{png_len}}}],"#,
            r#""buffers":[{{"byteLength":{bin_len}}}]}}"#
        ),
        png_off = png_off,
        png_len = png.len(),
        bin_len = bin_len
    );
    let mut json_bytes = json.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x46546C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

#[test]
fn huge_ihdr_rejected_before_full_decode() {
    let png = png_huge_ihdr_tiny_idat();
    // Header-only probe must see 8192² without needing a valid IDAT inflate.
    let (w, h) = probe_image_dimensions(&png).expect("IHDR probe");
    assert_eq!((w, h), (8192, 8192));
    let bytes = tiny_glb_with_png(&png);
    let mut budget = AssetDecodeBudget::standard(); // max_image_pixels = 16_777_216
    let err = load_flattened_textured_from_glb_with_budget(&bytes, &mut budget).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("image pixels"),
        "must reject on pixel budget before decode; got: {msg}"
    );
}

#[test]
fn decoded_dims_must_match_header_probe() {
    let data = gltf::image::Data {
        pixels: vec![0, 0, 0, 255],
        format: gltf::image::Format::R8G8B8A8,
        width: 2,
        height: 2,
    };
    let err = ensure_decoded_matches_header(1, 1, &data).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("dimensions mismatch") && msg.contains("1x1") && msg.contains("2x2"),
        "unexpected err: {msg}"
    );
    ensure_decoded_matches_header(2, 2, &data).expect("matching dims ok");
}

#[test]
fn shared_base_color_is_one_arc_across_primitives() {
    let bytes = tiny_textured_glb_bytes(2);
    let mut budget = AssetDecodeBudget::standard();
    let mesh = load_flattened_textured_from_glb_with_budget(&bytes, &mut budget).unwrap();
    assert_eq!(mesh.submeshes.len(), 2);
    let a = mesh.submeshes[0].base_color.as_ref().expect("baseColor");
    let b = mesh.submeshes[1].base_color.as_ref().expect("baseColor");
    assert!(Arc::ptr_eq(a, b), "baseColor must be shared by Arc");
}

#[test]
fn coin_passes_standard_budget() {
    let mut budget = AssetDecodeBudget::standard();
    let mesh = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap();
    assert!(!mesh.positions.is_empty());
    assert_eq!(mesh.normals.len(), mesh.positions.len());
    assert_eq!(mesh.tangents.len(), mesh.positions.len());
    assert_eq!(mesh.uv0.len(), mesh.positions.len());
}

#[test]
fn compute_vertex_normals_computes_unit_normal_and_handles_degenerate() {
    // CCW triangle in XZ plane facing +Y: (0,0,0), (0,0,1), (1,0,0)
    let positions = [
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        // Isolated vertex → fallback DEFAULT_NORMAL
        [5.0, 5.0, 5.0],
    ];
    let indices = [0u32, 1, 2];
    let normals = compute_vertex_normals(&positions, &indices);
    assert_eq!(normals.len(), 4);
    for n in &normals[..3] {
        assert!((n[0]).abs() < 1e-6);
        assert!((n[1] - 1.0).abs() < 1e-6);
        assert!((n[2]).abs() < 1e-6);
    }
    assert_eq!(normals[3], DEFAULT_NORMAL);
}

#[test]
fn placeholder_error_mesh_has_24_verts_with_unit_normals_and_uv0() {
    let cube = placeholder_error_mesh();
    assert_eq!(cube.positions.len(), 24);
    assert_eq!(cube.normals.len(), 24);
    assert_eq!(cube.tangents.len(), 24);
    assert_eq!(cube.uv0.len(), 24);
    assert_eq!(cube.indices.len(), 36);
    for face in 0..6 {
        let base = face * 4;
        let p0 = glam::Vec3::from_array(cube.positions[base]);
        let p1 = glam::Vec3::from_array(cube.positions[base + 1]);
        let p2 = glam::Vec3::from_array(cube.positions[base + 2]);
        let geom_n = (p1 - p0).cross(p2 - p0).normalize();
        let stored_n = glam::Vec3::from_array(cube.normals[base]);
        assert!(
            (geom_n - stored_n).length() < 1e-5,
            "face {face} winding mismatch: geom={geom_n:?} stored={stored_n:?}"
        );
        let u_dir = (p1 - p0).normalize();
        let t = cube.tangents[base];
        let stored_t = glam::Vec3::new(t[0], t[1], t[2]);
        assert!(
            (u_dir - stored_t).length() < 1e-5,
            "face {face} tangent mismatch: u_dir={u_dir:?} stored={stored_t:?}"
        );
        // glTF 2.0 handedness: cross(N, T.xyz) * T.w == +V == (p0 - p3)
        let p3 = glam::Vec3::from_array(cube.positions[base + 3]);
        let v_dir = (p0 - p3).normalize();
        let bitangent = stored_n.cross(stored_t) * t[3];
        assert!(
            (bitangent - v_dir).length() < 1e-5,
            "face {face} bitangent mismatch: bitangent={bitangent:?} v_dir={v_dir:?}"
        );
    }
}

#[test]
fn sanitize_helpers_handle_non_finite_and_zero_inputs() {
    assert_eq!(sanitize_normal([0.0, 0.0, 0.0]), DEFAULT_NORMAL);
    assert_eq!(sanitize_normal([f32::NAN, 1.0, 0.0]), DEFAULT_NORMAL);
    assert_eq!(sanitize_normal([f32::INFINITY, 0.0, 0.0]), DEFAULT_NORMAL);
    let n = sanitize_normal([0.0, 3.0, 4.0]);
    assert!((n[1] - 0.6).abs() < 1e-6 && (n[2] - 0.8).abs() < 1e-6);

    assert_eq!(sanitize_tangent([0.0, 0.0, 0.0, 1.0]), DEFAULT_TANGENT);
    assert_eq!(sanitize_tangent([f32::NAN, 0.0, 0.0, 1.0]), DEFAULT_TANGENT);
    assert_eq!(sanitize_tangent([1.0, 0.0, 0.0, f32::NAN]), DEFAULT_TANGENT);
    assert_eq!(
        sanitize_tangent([2.0, 0.0, 0.0, -0.5]),
        [1.0, 0.0, 0.0, -1.0]
    );

    assert_eq!(sanitize_uv([f32::NAN, f32::NEG_INFINITY]), [0.0, 0.0]);
    assert_eq!(sanitize_uv([0.25, 0.75]), [0.25, 0.75]);
}

#[test]
fn glb_without_normals_falls_back_to_computed_normals_and_defaults() {
    // tiny_textured_glb_bytes emits POSITION + TEXCOORD_0 only (no NORMAL / TANGENT).
    let bytes = tiny_textured_glb_bytes(1);
    let mut budget = AssetDecodeBudget::standard();
    let mesh = load_mesh_from_glb_with_budget(&bytes, &mut budget).unwrap();
    assert_eq!(mesh.normals.len(), mesh.positions.len());
    assert_eq!(mesh.tangents.len(), mesh.positions.len());
    assert_eq!(mesh.uv0.len(), mesh.positions.len());
    for n in &mesh.normals {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-5, "fallback normal not unit: {n:?}");
    }
    assert!(mesh.tangents.iter().all(|&t| t == DEFAULT_TANGENT));
    let base_color = mesh
        .base_color
        .as_ref()
        .expect("textured GLB should decode baseColorTexture into CpuMesh");
    assert!(base_color.width >= 1 && base_color.height >= 1);
    assert_eq!(
        base_color.pixels.len(),
        (base_color.width * base_color.height * 4) as usize
    );
    assert!(placeholder_error_mesh().base_color.is_none());

    // Pixel budget enforcement also applies on the `load_mesh_from_glb_with_budget` path.
    let mut zero_px = AssetDecodeBudget::standard();
    zero_px.max_image_pixels = 0;
    assert!(load_mesh_from_glb_with_budget(&bytes, &mut zero_px).is_err());
}

#[test]
fn unit_octahedron_has_outward_ccw_winding_and_unit_normals() {
    let m = unit_octahedron_cpu_mesh();
    assert_eq!(m.positions.len(), 24);
    assert_eq!(m.indices.len(), 24);
    assert!(m.base_color.is_none());
    for &[i0, i1, i2] in m.indices.as_chunks::<3>().0 {
        let p0 = glam::Vec3::from_array(m.positions[i0 as usize]);
        let p1 = glam::Vec3::from_array(m.positions[i1 as usize]);
        let p2 = glam::Vec3::from_array(m.positions[i2 as usize]);
        let face_n = (p1 - p0).cross(p2 - p0).normalize();
        let center = (p0 + p1 + p2) / 3.0;
        assert!(
            face_n.dot(center) > 0.0,
            "octahedron face must face outward"
        );
        let stored_n = glam::Vec3::from_array(m.normals[i0 as usize]);
        assert!((stored_n - face_n).length() < 1e-5);
    }
}

fn wrap_json_as_glb(json: &str) -> Vec<u8> {
    let mut json_bytes = json.as_bytes().to_vec();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let total_len = (20 + json_bytes.len()) as u32;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out
}

#[test]
fn s1053_extract_glb_materials_parses_mtoon_liltoon_and_coin_fixture() -> anyhow::Result<()> {
    use alchemy_client_core::liltoon_import::{ImportSourceKind, TextureImportRef};
    use alchemy_shared_sim::{LilToonCullMode, LilToonRenderMode};

    let glb = wrap_json_as_glb(
        r#"{
            "asset": { "version": "2.0" },
            "materials": [
                {
                    "name": "AvatarMToon",
                    "alphaMode": "MASK",
                    "alphaCutoff": 0.4,
                    "doubleSided": true,
                    "pbrMetallicRoughness": {
                        "baseColorFactor": [1.0, 0.9, 0.8, 1.0],
                        "baseColorTexture": { "index": 0 }
                    },
                    "extensions": {
                        "VRMC_materials_mtoon": {
                            "specVersion": "1.0",
                            "shadeColorFactor": [0.7, 0.5, 0.6],
                            "shadingToonyFactor": 0.9,
                            "outlineWidthMode": "worldCoordinates",
                            "outlineWidthFactor": 0.003
                        }
                    }
                },
                {
                    "name": "AvatarLilToon",
                    "extras": {
                        "lilToon": {
                            "_Color": [0.9, 0.9, 1.0, 1.0],
                            "_TransparentMode": 2,
                            "_Cull": 0,
                            "_UseRim": 1,
                            "_RimFresnelPower": 8.0
                        }
                    }
                }
            ]
        }"#,
    );

    let mats = extract_glb_materials(&glb)?;
    assert_eq!(mats.len(), 2);
    assert_eq!(mats[0].source_kind, ImportSourceKind::VrmMToon10);
    assert_eq!(mats[0].material.render_mode, LilToonRenderMode::Cutout);
    assert_eq!(mats[0].material.cull_mode, LilToonCullMode::Off);
    assert_eq!(
        mats[0].textures.base_color,
        Some(TextureImportRef::GltfTextureIndex(0))
    );
    assert!(mats[0].material.is_valid());

    assert_eq!(mats[1].source_kind, ImportSourceKind::UnityLilToon);
    assert_eq!(mats[1].material.render_mode, LilToonRenderMode::Transparent);
    assert_eq!(mats[1].material.cull_mode, LilToonCullMode::Off);
    assert!(mats[1].material.is_valid());

    // Existing Coin GLB fixture also extracts cleanly without breaking mesh loading.
    let coin_mats = extract_glb_materials(FIXTURE)?;
    assert!(!coin_mats.is_empty());
    assert!(coin_mats.iter().all(|m| m.material.is_valid()));
    Ok(())
}

#[test]
fn s1053_extract_glb_materials_enforces_decode_budget_and_rejects_malformed() {
    let glb = wrap_json_as_glb(r#"{"asset":{"version":"2.0"},"materials":[{"name":"M"}]}"#);

    let mut tiny_input = AssetDecodeBudget::for_test(16, 1024, 100, 100, 100);
    assert!(extract_glb_materials_with_budget(&glb, &mut tiny_input).is_err());

    let mut tiny_expanded = AssetDecodeBudget::for_test(4096, 8, 100, 100, 100);
    assert!(extract_glb_materials_with_budget(&glb, &mut tiny_expanded).is_err());

    let mut std_budget = AssetDecodeBudget::standard();
    assert!(
        extract_glb_materials_with_budget(b"not-a-glb-header-at-all", &mut std_budget).is_err()
    );
}

fn build_multi_primitive_glb(prim_material_indices: &[usize]) -> Vec<u8> {
    // 3 vertices (1 triangle) = 36 bytes of f32 positions, shared per primitive via separate accessors.
    let mut bin = Vec::new();
    let tri_verts: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    for v in &tri_verts {
        for c in v {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let idx_offset = bin.len();
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

    let max_mat = prim_material_indices.iter().copied().max().unwrap_or(0);
    let materials_json: Vec<String> = (0..=max_mat)
        .map(|i| format!(r#"{{"name":"Mat{i}"}}"#))
        .collect();
    let prims_json: Vec<String> = prim_material_indices
        .iter()
        .map(|&m| format!(r#"{{"attributes":{{"POSITION":0}},"indices":1,"material":{m}}}"#))
        .collect();

    let json = format!(
        r#"{{
            "asset": {{"version": "2.0"}},
            "buffers": [{{"byteLength": {}}}],
            "bufferViews": [
                {{"buffer": 0, "byteOffset": 0, "byteLength": 36, "target": 34962}},
                {{"buffer": 0, "byteOffset": {}, "byteLength": 6, "target": 34963}}
            ],
            "accessors": [
                {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}},
                {{"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}}
            ],
            "materials": [{}],
            "meshes": [{{"primitives": [{}]}}]
        }}"#,
        bin.len(),
        idx_offset,
        materials_json.join(","),
        prims_json.join(","),
    );
    let mut json_bytes = json.into_bytes();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let total_len = (12 + 8 + json_bytes.len() + 8 + bin.len()) as u32;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

#[test]
fn s1103_multi_primitive_glb_decodes_submeshes_and_enforces_slot_limit() -> anyhow::Result<()> {
    // 3 primitives targeting material slots [0, 2, 1].
    let glb = build_multi_primitive_glb(&[0, 2, 1]);
    let mesh = load_mesh_from_glb(&glb)?;
    assert_eq!(mesh.positions.len(), 9);
    assert_eq!(mesh.indices.len(), 9);
    assert_eq!(mesh.submeshes.len(), 3);
    assert_eq!(mesh.submeshes[0].index_offset, 0);
    assert_eq!(mesh.submeshes[0].index_count, 3);
    assert_eq!(mesh.submeshes[0].material_slot_index, 0);
    assert_eq!(mesh.submeshes[1].index_offset, 3);
    assert_eq!(mesh.submeshes[1].index_count, 3);
    assert_eq!(mesh.submeshes[1].material_slot_index, 2);
    assert_eq!(mesh.submeshes[2].index_offset, 6);
    assert_eq!(mesh.submeshes[2].index_count, 3);
    assert_eq!(mesh.submeshes[2].material_slot_index, 1);
    // Combined indices offset each primitive by base_vertex (0, 3, 6).
    assert_eq!(&mesh.indices[0..3], &[0, 1, 2]);
    assert_eq!(&mesh.indices[3..6], &[3, 4, 5]);
    assert_eq!(&mesh.indices[6..9], &[6, 7, 8]);

    // Exactly MAX_MESH_MATERIAL_SLOTS (16) primitives succeeds.
    let slots_16: Vec<usize> = (0..alchemy_protocol::MAX_MESH_MATERIAL_SLOTS).collect();
    let glb_16 = build_multi_primitive_glb(&slots_16);
    let mesh_16 = load_mesh_from_glb(&glb_16)?;
    assert_eq!(
        mesh_16.submeshes.len(),
        alchemy_protocol::MAX_MESH_MATERIAL_SLOTS
    );

    // 17 primitives (> MAX_MESH_MATERIAL_SLOTS) fails closed.
    let slots_17: Vec<usize> = (0..=alchemy_protocol::MAX_MESH_MATERIAL_SLOTS).collect();
    let glb_17 = build_multi_primitive_glb(&slots_17);
    assert!(load_mesh_from_glb(&glb_17).is_err());

    // Material slot index >= MAX_MESH_MATERIAL_SLOTS (e.g., 16) fails closed even with 1 primitive.
    let glb_bad_mat_idx = build_multi_primitive_glb(&[alchemy_protocol::MAX_MESH_MATERIAL_SLOTS]);
    assert!(load_mesh_from_glb(&glb_bad_mat_idx).is_err());

    // Vertex budget is enforced cumulatively across primitives.
    let mut tight_budget = AssetDecodeBudget::for_test(1024 * 1024, 1024 * 1024, 6, 100, 100);
    assert!(load_mesh_from_glb_with_budget(&glb, &mut tight_budget).is_err());

    Ok(())
}
