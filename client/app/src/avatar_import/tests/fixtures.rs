//! Shared test fixtures and mock `assets-server` HTTP listener for `s-1153` tests.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use glam::Mat4;

use crate::api::auth::OperatorIdentity;
use crate::api::operator::PreConnectDecision;
use crate::prefs::operator::Endpoints;
use crate::scene::SharedState;

pub(super) struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    pub(super) fn new(tag: &str) -> Result<Self> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "alchemy_s1153_{tag}_{}_{}_{}",
            std::process::id(),
            nanos,
            n
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self { path: dir })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub(super) fn pack_glb_bytes(json: &str, bin: &[u8]) -> Vec<u8> {
    let mut json_bytes = json.as_bytes().to_vec();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = bin.to_vec();
    while !bin_bytes.len().is_multiple_of(4) {
        bin_bytes.push(0);
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin_bytes);
    out
}

pub(super) fn build_humanoid_avatar_json_and_bin(
    include_skin: bool,
    missing_bones: bool,
    bin_uri: Option<&str>,
    extra_image_uri: Option<&str>,
) -> (String, Vec<u8>) {
    let mut bin = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();

    let pos_off = bin.len();
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 1.7, 0.0]];
    for p in positions {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let pos_len = bin.len() - pos_off;
    buffer_views.push(format!(
        r#"{{"buffer":0,"byteOffset":{pos_off},"byteLength":{pos_len}}}"#
    ));
    accessors.push(
        r#"{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[0.5,1.7,0]}"#
            .to_string(),
    );

    let idx_off = bin.len();
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_len = bin.len() - idx_off;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    buffer_views.push(format!(
        r#"{{"buffer":0,"byteOffset":{idx_off},"byteLength":{idx_len}}}"#
    ));
    accessors
        .push(r#"{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}"#.to_string());

    let mut prim_attrs = vec![r#""POSITION":0"#.to_string()];
    let skin_joint_count = if missing_bones { 2 } else { 15 };

    let skins_json = if include_skin {
        let j_off = bin.len();
        for _ in 0..3 {
            for c in [0u16, 1, 0, 0] {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let j_len = bin.len() - j_off;
        let j_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{j_off},"byteLength":{j_len}}}"#
        ));
        let j_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{j_bv},"componentType":5123,"count":3,"type":"VEC4"}}"#
        ));
        prim_attrs.push(format!(r#""JOINTS_0":{j_acc}"#));

        let w_off = bin.len();
        for _ in 0..3 {
            for c in [0.5f32, 0.5, 0.0, 0.0] {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let w_len = bin.len() - w_off;
        let w_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{w_off},"byteLength":{w_len}}}"#
        ));
        let w_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{w_bv},"componentType":5126,"count":3,"type":"VEC4"}}"#
        ));
        prim_attrs.push(format!(r#""WEIGHTS_0":{w_acc}"#));

        let ibm_off = bin.len();
        let ident = Mat4::IDENTITY.to_cols_array();
        for _ in 0..skin_joint_count {
            for c in ident {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let ibm_len = bin.len() - ibm_off;
        let ibm_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{ibm_off},"byteLength":{ibm_len}}}"#
        ));
        let ibm_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{ibm_bv},"componentType":5126,"count":{skin_joint_count},"type":"MAT4"}}"#
        ));

        let joint_list: Vec<String> = (0..skin_joint_count).map(|i| i.to_string()).collect();
        format!(
            r#","skins":[{{"inverseBindMatrices":{ibm_acc},"joints":[{}]}}]"#,
            joint_list.join(",")
        )
    } else {
        String::new()
    };

    let nodes_json = if missing_bones {
        r#"[{"name":"Hips","children":[1]},{"name":"Spine"}]"#
    } else {
        r#"[
            {"name":"Hips","translation":[0,0.9,0],"children":[1,9,12]},
            {"name":"Spine","translation":[0,0.3,0],"children":[2,3,6]},
            {"name":"Head","translation":[0,0.35,0]},
            {"name":"LeftUpperArm","children":[4]},
            {"name":"LeftLowerArm","children":[5]},
            {"name":"LeftHand"},
            {"name":"RightUpperArm","children":[7]},
            {"name":"RightLowerArm","children":[8]},
            {"name":"RightHand"},
            {"name":"LeftUpperLeg","children":[10]},
            {"name":"LeftLowerLeg","children":[11]},
            {"name":"LeftFoot"},
            {"name":"RightUpperLeg","children":[13]},
            {"name":"RightLowerLeg","children":[14]},
            {"name":"RightFoot"}
        ]"#
    };

    let buffer_entry = match bin_uri {
        Some(uri) => format!(r#"{{"byteLength":{},"uri":"{uri}"}}"#, bin.len()),
        None => format!(r#"{{"byteLength":{}}}"#, bin.len()),
    };
    let images_clause = match extra_image_uri {
        Some(uri) => format!(r#","images":[{{"uri":"{uri}"}}]"#),
        None => String::new(),
    };

    let json = format!(
        r#"{{
            "asset":{{"version":"2.0"}},
            "buffers":[{buffer_entry}],
            "bufferViews":[{}],
            "accessors":[{}],
            "nodes":{nodes_json},
            "meshes":[{{"primitives":[{{"attributes":{{{}}},"indices":1,"material":0}}]}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[0.9,0.8,0.7,1.0]}}}}]
            {skins_json}
            {images_clause}
        }}"#,
        buffer_views.join(","),
        accessors.join(","),
        prim_attrs.join(",")
    );
    (json, bin)
}

pub(super) fn minimal_1x1_png() -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&[255, 255, 255, 255])?;
    drop(writer);
    Ok(out)
}

pub(super) fn spawn_mock_assets_server(
    expected_blake3: String,
    ticket_to_return: String,
    upload_status: u16,
    upload_error_body: Option<String>,
) -> Result<(String, Arc<AtomicUsize>, std::thread::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);

    let handle = std::thread::spawn(move || {
        let max_reqs = if upload_status == 201 || upload_status == 200 {
            2
        } else {
            1
        };
        for _ in 0..max_reqs {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if buf.len() >= end + content_len {
                        break;
                    }
                }
            }
            let first_line = String::from_utf8_lossy(&buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            let (status, body) = if first_line.starts_with("POST /api/v1/blobs ") {
                if let Some(err_body) = upload_error_body.as_ref() {
                    (upload_status, err_body.clone())
                } else {
                    (
                        upload_status,
                        format!(
                            r#"{{"blake3":"{expected_blake3}","size":{content_len},"mime":"model/gltf-binary","status":"created"}}"#
                        ),
                    )
                }
            } else if first_line.starts_with("POST /api/v1/spawn_tickets ") {
                (
                    200,
                    format!(r#"{{"spawn_ticket":"{ticket_to_return}","expires_in":120}}"#),
                )
            } else {
                (404, r#"{"error":"not_found"}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    Ok((url, hits, handle))
}

pub(super) fn test_endpoints(assets_url: &str) -> Endpoints {
    Endpoints {
        auth_url: "http://127.0.0.1:4000".to_string(),
        world_url: "http://127.0.0.1:4001".to_string(),
        assets_url: assets_url.to_string(),
        zenoh_connect: "tcp/127.0.0.1:7447".to_string(),
    }
}

pub(super) fn apply_test_endpoints_no_env(shared: &SharedState, ep: &Endpoints) {
    shared
        .assets_operator_gate
        .retarget(&ep.auth_url, &ep.world_url, &ep.assets_url);
    if let Ok(mut g) = shared.auth_url.lock() {
        *g = ep.auth_url.clone();
    }
    if let Ok(mut g) = shared.world_url.lock() {
        *g = ep.world_url.clone();
    }
    if let Ok(mut g) = shared.assets_url.lock() {
        *g = ep.assets_url.clone();
    }
    if let Ok(mut g) = shared.zenoh_connect.lock() {
        *g = ep.zenoh_connect.clone();
    }
    shared.bump_avatar_rig_clear_epoch();
}

pub(super) fn setup_verified_shared(assets_url: &str) -> Arc<SharedState> {
    let shared = Arc::new(SharedState::new_for_test());
    let ep = test_endpoints(assets_url);
    apply_test_endpoints_no_env(&shared, &ep);
    let gate_gen = shared.assets_operator_gate_gen();
    shared.record_assets_operator_decision(
        gate_gen,
        &ep.auth_url,
        &ep.world_url,
        &ep.assets_url,
        &PreConnectDecision::Verified {
            operator: OperatorIdentity {
                operator_id: "op-test".to_string(),
                display_name: "Test Lab".to_string(),
                handle_domain: "test.example".to_string(),
            },
        },
    );
    if let Ok(mut w) = shared.wire_cap.lock() {
        *w = Some(Arc::from("cap-live"));
    }
    if let Ok(mut auth) = shared.auth.lock() {
        auth.access_token = Some("eyJ.super.secret.jwt.token".to_string());
        auth.local_sub = Some("user-alice-123".to_string());
    }
    shared
}
